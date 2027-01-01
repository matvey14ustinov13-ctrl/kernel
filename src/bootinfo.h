/* ===================================================================
 *  bootinfo.h — данные, которые UEFI-загрузчик передаёт ядру.
 *  Legacy BIOS-загрузчик эту структуру не заполняет (magic не совпадает),
 *  поэтому ядро откатывается на VGA text mode 0xB8000.
 * =================================================================== */
#ifndef SOLOS_BOOTINFO_H
#define SOLOS_BOOTINFO_H

#include <stdint.h>

#define SOLOS_BOOTINFO_ADDR   0x120000ULL
#define SOLOS_BOOTINFO_MAGIC  0x534F4C4F53424931ULL /* "SOLOSBI1" в LE */
#define SOLOS_BOOTINFO_VER    1u

struct solos_boot_info {
    uint64_t magic;
    uint32_t version;
    uint32_t size;

    uint64_t fb_base;          /* физический адрес линейного фреймбуфера */
    uint32_t fb_width;         /* пикселей по горизонтали */
    uint32_t fb_height;        /* пикселей по вертикали */
    uint32_t fb_pitch;         /* пикселей в одной строке (PixelsPerScanLine) */
    uint32_t fb_bpp;           /* бит на пиксель (обычно 32) */

    uint32_t red_mask;
    uint32_t green_mask;
    uint32_t blue_mask;
    uint32_t reserved0;

    uint64_t fb_size;          /* размер фреймбуфера в байтах */

    uint64_t kernel_size;       /* фактический размер kernel.bin */
    uint64_t rsdp;             /* ACPI RSDP (зарезервировано на будущее) */
};

#endif
