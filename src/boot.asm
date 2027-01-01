; ===================================================================
;  boot.asm — загрузочный сектор (512 байт)
;  real mode -> load kernel (LBA) -> protected mode -> long mode
;
;  Ядро грузится в низкую память 0x40000 (реальный режим не может
;  писать в 0x100000 напрямую), затем в 64-битном режиме копируется
;  по адресу 0x100000, откуда и запускается.
; ===================================================================

[BITS 16]
[ORG 0x7C00]

KERNEL_SECTORS   equ 256         ; секторов ядра (128 КБ, с запасом)
KERNEL_CHUNK     equ 64          ; секторов за один вызов int 13h (32 КБ)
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
    DBG 'B'
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7C00

    ; ---------- загрузка ядра (int 13h AH=42h, LBA) ----------
    mov word [dap_offset], KERNEL_LOAD_OFF
    mov word [dap_segment], KERNEL_LOAD_SEG
    mov dword [dap_lba_low], KERNEL_LBA_START
    mov dword [dap_lba_high], 0

    DBG 'L'
    mov cx, KERNEL_SECTORS
.read:
    mov word [dap_count], KERNEL_CHUNK
    cmp cx, KERNEL_CHUNK
    jae .count_ok
    mov [dap_count], cx
.count_ok:
    mov ah, 0x42
    mov dl, 0x80                 ; первый жёсткий диск
    mov si, dap
    int 0x13
    jc .read_err                 ; ошибка => показать код и замереть

    ; сдвинуть буфер, LBA и счётчик оставшихся секторов
    mov ax, [dap_count]
    mov bx, ax
    shl bx, 5                    ; секторов * 32 параграфа (512 байт)
    add [dap_segment], bx
    add word [dap_lba_low], ax
    adc word [dap_lba_low + 2], 0
    adc word [dap_lba_high], 0
    adc word [dap_lba_high + 2], 0
    sub cx, ax
    jnz .read
    DBG 'D'

    ; ---------- protected mode ----------
    DBG 'P'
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
    DBG 'M'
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
    DBG 'T'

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

    DBG 'G'
    jmp CODE64_SEL:long_mode

; ===================================================================
[BITS 64]
long_mode:
    DBG '6'
    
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

    DBG 'C'                      ; copy done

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
;  DAP (Disk Address Packet)
; ===================================================================
dap:
    db 0x10                      ; +0  size of packet (16 bytes)
    db 0                         ; +1  reserved
dap_count:    dw 0               ; +2  sectors (WORD по спецификации!)
dap_offset:   dw 0               ; +4  offset буфера
dap_segment:  dw 0               ; +6  сегмент буфера
dap_lba_low:  dd 0               ; +8  LBA (младшие 32 бита)
dap_lba_high: dd 0               ; +12 LBA (старшие 32 бита)

; ===================================================================
    times 510 - ($ - $$) db 0
    dw 0xAA55