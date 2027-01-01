; ===================================================================
;  boot.asm — загрузочный сектор (512 байт)
;  real mode -> load kernel (CHS) -> protected mode -> long mode
;
;  Ядро грузится в низкую память 0x40000 (реальный режим не может
;  писать в 0x100000 напрямую), затем в 64-битном режиме копируется
;  по адресу 0x100000, откуда и запускается.
; ===================================================================

[BITS 16]
[ORG 0x7C00]

KERNEL_SECTORS   equ 256         ; секторов ядра (128 КБ, с запасом)
KERNEL_LBA_START equ 2           ; ядро начинается с LBA-сектора 2
KERNEL_LOAD_SEG  equ 0x4000      ; сегмент записи ядра
KERNEL_LOAD_OFF  equ 0x0000      ; => физ. адрес 0x40000

; Scratch-области (страницы таблиц):
;   0x20000 — PML4
;   0x21000 — PDPT
;   0x22000 — PD (512 записей x 8 байт = 4096)

; отладочный вывод через порт 0xE9 (QEMU isa-debugcon)
%macro DBG 1
    mov al, %1
    mov dx, 0xE9
    out dx, al
%endmacro

start:
    cli
    cld
    mov bl, dl                   ; сохранить DL до DBG (DBG меняет DX)
    DBG 'B'
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7C00
    mov [boot_drive], bl         ; диск, с которого загрузились (HDD/USB/CD)

    ; ---------- загрузка ядра (int 13h AH=02h, CHS) ----------
    ; CHS выбран вместо LBA AH=42h, чтобы образ работал и с обычного
    ; диска/USB, и из El Torito-эмуляции CD (floppy/hard-disk emulation).
    DBG 'L'
    mov dl, [boot_drive]
    xor di, di
    mov es, di
    mov di, 0x7E00               ; буфер параметров для некоторых BIOS
    mov ah, 0x08                 ; получить геометрию диска
    int 0x13
    jc .read_err
    mov al, cl
    and al, 0x3F                 ; секторов на дорожке
    xor ah, ah
    mov [spt], ax
    mov al, dh
    xor ah, ah
    inc ax                       ; число головок = max head + 1
    mov [heads], ax
    mov word [cur_lba], KERNEL_LBA_START
    mov word [sectors_left], KERNEL_SECTORS
    mov word [buf_seg], KERNEL_LOAD_SEG

.read_loop:
    mov ax, [cur_lba]
    xor dx, dx
    div word [spt]               ; ax = lba / spt, dx = lba % spt
    mov cl, dl
    inc cl                       ; сектор (с 1)
    xor dx, dx
    div word [heads]             ; ax = цилиндр, dx = головка
    mov ch, al
    mov dh, dl
    mov dl, [boot_drive]
    mov bx, [buf_seg]
    mov es, bx
    xor bx, bx                   ; es:bx = буфер сектора
    mov ax, 0x0201               ; AH=02h чтение, AL=1 сектор
    int 0x13
    jc .read_err                 ; ошибка => показать код и замереть

    add word [buf_seg], 32       ; +512 байт = 32 параграфа
    inc word [cur_lba]
    dec word [sectors_left]
    jnz .read_loop
    DBG 'D'

    ; ---------- protected mode ----------
    lgdt [gdt_desc]
    mov eax, cr0
    or  eax, 1
    mov cr0, eax
    jmp CODE_SEL:pm_entry

.read_err:
    mov al, 'E'
    mov dx, 0xE9
    out dx, al
    mov al, ah                   ; код ошибки int 13h
    mov dx, 0xE9
    out dx, al
.read_halt:
    cli
    hlt
    jmp .read_halt

; ===================================================================
[BITS 32]
pm_entry:
    mov ax, DATA_SEL
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov esp, 0x80000             ; стек в безопасной области

    ; ---------- построение таблиц страниц в рантайме ----------
    ; PML4 @ 0x20000: запись 0 -> PDPT (0x21000 | 3)
    mov dword [0x20000], 0x21003
    mov dword [0x20004], 0

    ; PDPT @ 0x21000: запись 0 -> PD (0x22000 | 3)
    mov dword [0x21000], 0x22003
    mov dword [0x21004], 0

    ; PD @ 0x22000: 512 записей по 2МБ => identity-map первых 1 ГБ
    ;   запись i = (i * 0x200000) | 0x83 (P + W + PS)
    mov eax, 0x22000             ; адрес PD
    mov ecx, 0                   ; индекс записи
    mov edx, 0x83                ; флаги: present + writable + PS
.build_pd:
    mov edi, eax
    mov [edi], edx               ; младшие 4 байта записи
    mov dword [edi + 4], 0       ; старшие 4 байта = 0
    add edx, 0x200000            ; следующий адрес 2МБ-страницы
    add eax, 8
    inc ecx
    cmp ecx, 512
    jb .build_pd

    ; ---------- включение PAE + EFER.LME + paging ----------
    mov eax, cr4
    or  eax, 0x20                ; CR4.PAE
    mov cr4, eax

    mov eax, 0x20000             ; cr3 = PML4
    mov cr3, eax

    mov ecx, 0xC0000080          ; IA32_EFER
    rdmsr
    or  eax, 0x100               ; EFER.LME
    wrmsr

    mov eax, cr0
    or  eax, 0x80000000          ; paging
    or  eax, 0x00010000          ; WP (разрешить запись в код)
    mov cr0, eax

    jmp CODE64_SEL:long_mode

; ===================================================================
[BITS 64]
long_mode:
    ; в 64-битном режиме сегментные регистры DS/ES/SS должны быть нулевыми
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax

    ; ---------- копирование ядра 0x40000 -> 0x100000 ----------
    mov rsi, 0x40000             ; откуда
    mov rdi, 0x100000            ; куда
    mov rcx, KERNEL_SECTORS * 512 ; 256 * 512 = 131072 байт
    cld                          ; убедиться, что DF=0 (forward copy)
    rep movsb

    ; ---------- прыжок в ядро ----------
    DBG 'K'
    mov rax, 0x100000
    jmp rax

.halt:
    cli
    hlt
    jmp .halt

; ===================================================================
;  GDT
; ===================================================================
gdt_start:
    dq 0                         ; нулевой

gdt_code:                        ; 32-bit code (L=0!)
    dw 0xFFFF
    dw 0x0000
    db 0x00
    db 0x9A                      ; present, DPL0, code, executable
    db 0xC0                      ; granularity 4KB, 32-bit (L=0)
    db 0x00

gdt_data:                        ; data
    dw 0xFFFF
    dw 0x0000
    db 0x00
    db 0x92                      ; present, DPL0, data, writable
    db 0xC0                      ; granularity 4KB
    db 0x00

gdt_code64:                      ; 64-bit code (L=1)
    dw 0x0000
    dw 0x0000
    db 0x00
    db 0x9A                      ; present, DPL0, code, executable
    db 0x20                      ; L=1, granularity 4KB
    db 0x00

gdt_end:

gdt_desc:
    dw gdt_end - gdt_start - 1
    dd gdt_start

CODE_SEL    equ gdt_code   - gdt_start
DATA_SEL    equ gdt_data   - gdt_start
CODE64_SEL  equ gdt_code64 - gdt_start

; ===================================================================
;  Переменные загрузчика
; ===================================================================
boot_drive:     db 0             ; DL загрузочного диска
spt:            dw 0             ; секторов на дорожке
heads:          dw 0             ; число головок
cur_lba:        dw 0             ; текущий LBA (для перевода в CHS)
sectors_left:   dw 0             ; сколько секторов осталось прочитать
buf_seg:        dw 0             ; сегмент текущего буфера

; ===================================================================
;  Таблица разделов MBR (446..509)
;  Один активный раздел (Linux, 0x83) с LBA 1 на 2047 секторов (1 МБ).
;  BIOS загружает код из LBA 0, а не VBR раздела. Валидная таблица
;  разделов нужна, чтобы прошивки/ОС распознавали флешку как диск.
; ===================================================================
    times 446 - ($ - $$) db 0
    db 0x80                      ; bootable
    db 0x00, 0x02, 0x00          ; CHS start: head 0, sector 2, cyl 0 (LBA 1)
    db 0x83                      ; тип раздела: Linux
    db 0xFE, 0xFF, 0xFF          ; CHS end (LBA-only)
    dd 1                         ; LBA start
    dd 2047                      ; секторов в разделе
    times 48 db 0                ; остальные 3 записи пустые

    times 510 - ($ - $$) db 0
    dw 0xAA55