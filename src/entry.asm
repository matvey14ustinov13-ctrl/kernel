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
    cli                         ; на всякий случай: IDT в ядре нет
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

; ===================================================================
;  Кооперативное переключение потоков ядра (без прерываний)
;
;  void thread_switch(uint64_t *old_rsp, uint64_t new_rsp)
;    rdi = куда сохранить RSP текущего потока
;    rsi = RSP потока, на который переключаемся
;
;  Сохраняем/восстанавливаем только callee-saved регистры (SysV ABI):
;  rbx, rbp, r12-r15; адрес возврата уже лежит на стеке.
; ===================================================================
global thread_switch
thread_switch:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov [rdi], rsp
    mov rsp, rsi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

; Стартовый trampoline нового потока.
; Вызывает Rust-функцию thread_entry (она никогда не возвращается).
; На входе RSP = stack_top - 8 (после ret), делаем выравнивание под call.
extern thread_entry
global thread_trampoline
thread_trampoline:
    sub rsp, 8
    call thread_entry
.hang:
    cli
    hlt
    jmp .hang