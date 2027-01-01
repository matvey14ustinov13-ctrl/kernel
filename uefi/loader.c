/* ===================================================================
 *  loader.c — минимальный UEFI-загрузчик solOS (x86_64).
 *
 *  1. Находит GOP и сохраняет параметры фреймбуфера.
 *  2. Читает \EFI\SOLOS\KERNEL.BIN с того же ESP.
 *  3. Резервирует физическую область 0x100000..0x190000 (ядро, куча,
 *     стеки, boot_info).
 *  4. ExitBootServices и прыжок на kernel entry по 0x100000.
 * =================================================================== */

#include "efi.h"
#include "../src/bootinfo.h"

#define KERNEL_LOAD_ADDR   0x100000ULL
#define KERNEL_MAX_BYTES   (256u * 512u)          /* 128 КБ */
#define RESERVED_PAGES     0x90u                  /* 0x100000..0x190000 */

static const EFI_GUID gGopGuid = EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID;
static const EFI_GUID gSfsGuid = EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID;
static const EFI_GUID gLoadedImageGuid = EFI_LOADED_IMAGE_PROTOCOL_GUID;

static EFI_SYSTEM_TABLE *gST;
static EFI_BOOT_SERVICES *gBS;
static EFI_HANDLE gImage;

void *memset(void *dst, int value, size_t n)
{
    unsigned char *p = (unsigned char *)dst;
    for (size_t i = 0; i < n; i++) p[i] = (unsigned char)value;
    return dst;
}

void *memcpy(void *dst, const void *src, size_t n)
{
    unsigned char *d = (unsigned char *)dst;
    const unsigned char *s = (const unsigned char *)src;
    for (size_t i = 0; i < n; i++) d[i] = s[i];
    return dst;
}

static void putstr(const CHAR16 *s)
{
    if (gST && gST->ConOut && gST->ConOut->OutputString) {
        gST->ConOut->OutputString(gST->ConOut, s);
    }
}

static void puthex(UINT64 value)
{
    static const CHAR16 digits[] = L"0123456789ABCDEF";
    CHAR16 buf[19];
    buf[0] = L'0';
    buf[1] = L'x';
    for (int i = 0; i < 16; i++) {
        buf[2 + i] = digits[(value >> (60 - i * 4)) & 0xF];
    }
    buf[18] = 0;
    putstr(buf);
}

static void fail(const CHAR16 *msg, EFI_STATUS status)
{
    putstr(L"\r\n[solOS loader] ");
    putstr(msg);
    putstr(L" (status=");
    puthex((UINT64)status);
    putstr(L")\r\n");
    if (gBS && gBS->Stall) gBS->Stall(5000000);
    for (;;) {
        __asm__ volatile ("cli; hlt");
    }
}

EFI_STATUS EFIAPI efi_main(EFI_HANDLE ImageHandle, EFI_SYSTEM_TABLE *SystemTable)
{
    gImage = ImageHandle;
    gST = SystemTable;
    gBS = SystemTable->BootServices;

    putstr(L"solOS UEFI loader v0.1\r\n");

    /* Отключить сторожевой таймер UEFI (5 минут). */
    if (gBS->SetWatchdogTimer) gBS->SetWatchdogTimer(0, 0, 0, 0);

    /* ---------- GOP ---------- */
    EFI_GRAPHICS_OUTPUT_PROTOCOL *gop = 0;
    EFI_STATUS st = gBS->LocateProtocol((EFI_GUID *)&gGopGuid, 0, (void **)&gop);
    if (EFI_ERROR(st) || !gop || !gop->Mode || !gop->Mode->Info) {
        fail(L"GOP not available", st);
    }

    /* ---------- файловая система ESP ---------- */
    EFI_LOADED_IMAGE_PROTOCOL *loaded = 0;
    st = gBS->HandleProtocol(ImageHandle, (EFI_GUID *)&gLoadedImageGuid,
                             (void **)&loaded);
    if (EFI_ERROR(st) || !loaded) fail(L"LoadedImage protocol failed", st);

    EFI_SIMPLE_FILE_SYSTEM_PROTOCOL *sfs = 0;
    st = gBS->HandleProtocol(loaded->DeviceHandle,
                             (EFI_GUID *)&gSfsGuid, (void **)&sfs);
    if (EFI_ERROR(st) || !sfs) fail(L"SimpleFileSystem failed", st);

    EFI_FILE_PROTOCOL *root = 0;
    st = sfs->OpenVolume(sfs, &root);
    if (EFI_ERROR(st) || !root) fail(L"OpenVolume failed", st);

    EFI_FILE_PROTOCOL *kernel_file = 0;
    CHAR16 kernel_path[] = L"\\EFI\\SOLOS\\KERNEL.BIN";
    st = root->Open(root, &kernel_file, kernel_path, 1 /* READ */, 0);
    if (EFI_ERROR(st) || !kernel_file) fail(L"KERNEL.BIN not found", st);

    /* ---------- зарезервировать физическую память ядра ---------- */
    EFI_PHYSICAL_ADDRESS kernel_phys = KERNEL_LOAD_ADDR;
    st = gBS->AllocatePages(AllocateAddress, EfiLoaderData,
                            RESERVED_PAGES, &kernel_phys);
    if (EFI_ERROR(st)) fail(L"cannot reserve 0x100000-0x190000", st);

    /* ---------- прочитать kernel.bin ---------- */
    UINTN total = 0;
    while (total < KERNEL_MAX_BYTES) {
        UINTN chunk = KERNEL_MAX_BYTES - total;
        st = kernel_file->Read(kernel_file, &chunk,
                               (void *)(KERNEL_LOAD_ADDR + total));
        if (EFI_ERROR(st)) fail(L"kernel read failed", st);
        if (chunk == 0) break;
        total += chunk;
    }
    kernel_file->Close(kernel_file);
    if (total < 1024) fail(L"kernel too small", EFI_SUCCESS);

    /* ---------- boot_info для ядра ---------- */
    struct solos_boot_info *bi =
        (struct solos_boot_info *)SOLOS_BOOTINFO_ADDR;
    memset(bi, 0, sizeof(*bi));
    bi->magic = SOLOS_BOOTINFO_MAGIC;
    bi->version = SOLOS_BOOTINFO_VER;
    bi->size = (UINT32)sizeof(*bi);
    bi->kernel_size = total;

    EFI_GRAPHICS_OUTPUT_PROTOCOL_MODE *m = gop->Mode;
    EFI_GRAPHICS_OUTPUT_MODE_INFORMATION *info = m->Info;
    bi->fb_base = m->FrameBufferBase;
    bi->fb_size = m->FrameBufferSize;
    bi->fb_width = info->HorizontalResolution;
    bi->fb_height = info->VerticalResolution;
    bi->fb_pitch = info->PixelsPerScanLine;
    bi->fb_bpp = 32;

    if (info->PixelFormat == PixelRedGreenBlueReserved8BitPerColor) {
        bi->red_mask = 0x00FF0000;
        bi->green_mask = 0x0000FF00;
        bi->blue_mask = 0x000000FF;
    } else if (info->PixelFormat == PixelBlueGreenRedReserved8BitPerColor) {
        bi->red_mask = 0x000000FF;
        bi->green_mask = 0x0000FF00;
        bi->blue_mask = 0x00FF0000;
    } else {
        bi->red_mask = info->PixelInformation.RedMask;
        bi->green_mask = info->PixelInformation.GreenMask;
        bi->blue_mask = info->PixelInformation.BlueMask;
    }

    putstr(L"kernel loaded (");
    puthex(total);
    putstr(L" bytes), framebuffer ");
    puthex(bi->fb_width);
    putstr(L"x");
    puthex(bi->fb_height);
    putstr(L"\r\n");

    /* ---------- MemoryMap + ExitBootServices ---------- */
    UINTN map_size = 0, map_key = 0, desc_size = 0;
    UINT32 desc_ver = 0;
    gBS->GetMemoryMap(&map_size, 0, &map_key, &desc_size, &desc_ver);

    UINTN alloc_size = map_size + desc_size * 4 + 8192;
    EFI_MEMORY_DESCRIPTOR *map = 0;
    st = gBS->AllocatePool(EfiLoaderData, alloc_size, (void **)&map);
    if (EFI_ERROR(st)) fail(L"AllocatePool(map)", st);

    map_size = alloc_size;
    st = gBS->GetMemoryMap(&map_size, map, &map_key, &desc_size, &desc_ver);
    if (EFI_ERROR(st)) fail(L"GetMemoryMap", st);

    st = gBS->ExitBootServices(ImageHandle, map_key);
    if (EFI_ERROR(st)) {
        /* Ключ мог устареть из-за аллокаций между вызовом и Exit. */
        map_size = alloc_size;
        gBS->GetMemoryMap(&map_size, map, &map_key, &desc_size, &desc_ver);
        st = gBS->ExitBootServices(ImageHandle, map_key);
        if (EFI_ERROR(st)) {
            /* BootServices ещё доступны, но печать уже не критична. */
            fail(L"ExitBootServices failed", st);
        }
    }

    /* ---------- прыжок в ядро ---------- */
    __asm__ volatile ("cli");
    void (*kernel_entry)(void) = (void (*)(void))KERNEL_LOAD_ADDR;
    kernel_entry();

    for (;;) {
        __asm__ volatile ("cli; hlt");
    }
}
