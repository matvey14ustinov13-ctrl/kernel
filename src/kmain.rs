//! Простое ядро на Rust (no_std, amd64).
//! Вызывается из entry.asm (64-битный режим, long mode).

#![no_std]
#![no_main]
#![allow(unused_unsafe)]

use core::panic::PanicInfo;

// ---------- extern "C" функции из kernel.c ----------
extern "C" {
    fn vga_init();
    fn vga_puts_len(s: *const u8, len: usize);
    fn vga_set_color(attr: u8);
    fn vga_put_hex(value: u64);
    fn dbg_char(c: u8);
}

// атрибуты VGA-текста
const ATTR_GREEN: u8 = 0x0A;
const ATTR_WHITE: u8 = 0x0F;
const ATTR_RED: u8 = 0x0C;

// ---------- panic handler ----------
#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    unsafe {
        vga_set_color(ATTR_RED);
        vga_puts_len(b"KERNEL PANIC\r\n".as_ptr(), 14);
    }
    loop {
        unsafe { core::arch::asm!("cli", "hlt") }
    }
}

// ---------- печать строки (rust-строка, длина передаётся явно) ----------
unsafe fn print(s: &str) {
    unsafe {
        vga_puts_len(s.as_ptr(), s.len());
    }
}

// ---------- точка входа ----------
#[no_mangle]
pub extern "C" fn kmain() -> ! {
    unsafe {
        dbg_char(b'1');
        vga_init();

        dbg_char(b'2');
        vga_set_color(ATTR_GREEN);
        print("Simple kernel on Rust + C + asm\n");
        print("================================\n");

        dbg_char(b'3');
        vga_set_color(ATTR_WHITE);
        print("Welcome!\n");
        print("Mode: long mode (amd64)\n");

        dbg_char(b'4');
        vga_set_color(ATTR_GREEN);
        print("VGA buffer address: 0x");
        vga_put_hex(0xB8000);
        print("\n");

        dbg_char(b'5');
        vga_set_color(ATTR_WHITE);
        print("Kernel is running. Stopping.\n");
    }

    // вечная остановка
    loop {
        unsafe { core::arch::asm!("cli", "hlt") }
    }
}