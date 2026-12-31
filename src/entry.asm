; ===================================================================
;  entry.asm — точка входа ядра (64-bit long mode)
;  Вызывается загрузчиком по адресу 0x100000.
;  Ставит стек и вызывает Rust-функцию kmain.
; ===================================================================

[BITS 64]

; адрес ядра (совпадает с местом загрузки)
KERNEL_BASE equ 0x100000

; простой стек в безопасной области
STACK_TOP   equ 0x190000

; отладочный вывод через порт 0xE9
%macro DBG 1
    mov al, %1
    mov dx, 0xE9
    out dx, al
%endmacro

section .text
global _start
extern kmain

_start:
    ; ставим стек
    mov rsp, STACK_TOP
    mov rbp, rsp

    DBG 'E'                 ; entry point reached

    ; вызываем Rust kmain
    call kmain

    DBG 'X'                 ; kmain returned (should not happen)

    ; если kmain вернулась — останавливаемся
.halt:
    cli
    hlt
    jmp .halt