//! Простое ядро на Rust (no_std, amd64).
//! Вызывается из entry.asm (64-битный режим, long mode).
//! Содержит простой интерактивный shell, читающий PS/2 клавиатуру
//! через тонкий C-слой (kernel.c).
//!
//! Внимание: в ядре нет обработчиков паник для bounds-check, поэтому
//! работа со срезами везде идёт через указатели с явной проверкой длин.

#![no_std]
#![no_main]
#![allow(unused_unsafe)]

use core::panic::PanicInfo;

mod init;
mod sched;

// ---------- extern "C" функции из kernel.c ----------
extern "C" {
    fn vga_init();
    fn vga_put_char(c: u8);
    fn vga_puts_len(s: *const u8, len: usize);
    fn vga_set_color(attr: u8);
    fn vga_put_hex(value: u64);
    fn dbg_char(c: u8);
    fn kbd_get_char() -> u8;
    fn machine_reboot() -> !;
}

// атрибуты VGA-текста
const ATTR_GREEN: u8 = 0x0A;
const ATTR_WHITE: u8 = 0x0F;
const ATTR_RED: u8 = 0x0C;

// максимальная длина строки ввода
const LINE_MAX: usize = 128;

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
pub(crate) unsafe fn print(s: &str) {
    unsafe {
        vga_puts_slice(s.as_bytes());
    }
}

/// Печать байтового среза (без паник и bounds-check).
pub(crate) unsafe fn vga_puts_slice(s: &[u8]) {
    unsafe {
        vga_puts_len(s.as_ptr(), s.len());
    }
}

// ---------- безопасная работа с байтовыми срезами без паник ----------

#[inline(always)]
pub(crate) fn byte_at(s: &[u8], i: usize) -> u8 {
    unsafe { *s.as_ptr().add(i) }
}

#[inline(always)]
pub(crate) fn subslice(s: &[u8], start: usize, end: usize) -> &[u8] {
    unsafe {
        if start >= end || end > s.len() {
            return &[];
        }
        core::slice::from_raw_parts(s.as_ptr().add(start), end - start)
    }
}

#[inline(always)]
pub(crate) fn suffix(s: &[u8], start: usize) -> &[u8] {
    unsafe {
        if start >= s.len() {
            return &[];
        }
        core::slice::from_raw_parts(s.as_ptr().add(start), s.len() - start)
    }
}

pub(crate) fn ascii_eq_ignore_case(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        let mut ca = byte_at(a, i);
        let mut cb = byte_at(b, i);
        if ca >= b'A' && ca <= b'Z' {
            ca += 32;
        }
        if cb >= b'A' && cb <= b'Z' {
            cb += 32;
        }
        if ca != cb {
            return false;
        }
        i += 1;
    }
    true
}

pub(crate) fn starts_with_ignore_case(s: &[u8], prefix: &[u8]) -> bool {
    if s.len() < prefix.len() {
        return false;
    }
    ascii_eq_ignore_case(subslice(s, 0, prefix.len()), prefix)
}

pub(crate) fn trim(s: &[u8]) -> &[u8] {
    let mut start = 0usize;
    while start < s.len() && (byte_at(s, start) == b' ' || byte_at(s, start) == b'\t') {
        start += 1;
    }
    let mut end = s.len();
    while end > start
        && (byte_at(s, end - 1) == b' ' || byte_at(s, end - 1) == b'\t')
    {
        end -= 1;
    }
    subslice(s, start, end)
}

fn parse_u64(s: &[u8]) -> Option<u64> {
    let s = trim(s);
    if s.is_empty() {
        return None;
    }
    let mut i = 0usize;
    let mut base: u64 = 10;
    if s.len() > 2 && byte_at(s, 0) == b'0' && (byte_at(s, 1) == b'x' || byte_at(s, 1) == b'X') {
        base = 16;
        i = 2;
    }
    if i >= s.len() {
        return None;
    }
    let mut value: u64 = 0;
    while i < s.len() {
        let c = byte_at(s, i);
        let digit: u64 = if c >= b'0' && c <= b'9' {
            (c - b'0') as u64
        } else if base == 16 && c >= b'a' && c <= b'f' {
            (c - b'a' + 10) as u64
        } else if base == 16 && c >= b'A' && c <= b'F' {
            (c - b'A' + 10) as u64
        } else {
            return None;
        };
        if digit >= base {
            return None;
        }
        value = value.wrapping_mul(base).wrapping_add(digit);
        i += 1;
    }
    Some(value)
}

// ---------- выполнение команды shell ----------
unsafe fn execute_command(line: &[u8]) {
    let cmd = trim(line);
    if cmd.is_empty() {
        return;
    }

    if ascii_eq_ignore_case(cmd, b"help") {
        unsafe {
            vga_set_color(ATTR_WHITE);
            print("Available commands:\n");
            print("  help      - this help\n");
            print("  clear     - clear screen\n");
            print("  version   - kernel version\n");
            print("  echo TEXT - print TEXT\n");
            print("  hex NUM   - print NUM in hex (0x.. or decimal)\n");
            print("  services  - list init services\n");
            print("  service   - service [list|start|stop|restart] NAME\n");
            print("  stats     - scheduler/services statistics\n");
            print("  reboot    - reboot machine\n");
        }
    } else if ascii_eq_ignore_case(cmd, b"clear") {
        unsafe {
            vga_init();
            vga_set_color(ATTR_WHITE);
        }
    } else if ascii_eq_ignore_case(cmd, b"version") {
        unsafe {
            vga_set_color(ATTR_GREEN);
            print("kernel v0.3 (Rust + C + asm, no_std, amd64)\n");
            vga_set_color(ATTR_WHITE);
        }
    } else if ascii_eq_ignore_case(cmd, b"echo") {
        unsafe {
            print("\n");
        }
    } else if starts_with_ignore_case(cmd, b"echo ") {
        let arg = suffix(cmd, 5);
        unsafe {
            vga_puts_len(arg.as_ptr(), arg.len());
            print("\n");
        }
    } else if starts_with_ignore_case(cmd, b"hex ") {
        let arg = suffix(cmd, 4);
        match parse_u64(arg) {
            Some(value) => unsafe {
                print("0x");
                vga_put_hex(value);
                print("\n");
            },
            None => unsafe {
                vga_set_color(ATTR_RED);
                print("hex: invalid number\n");
                vga_set_color(ATTR_WHITE);
            },
        }
    } else if ascii_eq_ignore_case(cmd, b"services") {
        unsafe {
            init::cmd_services();
        }
    } else if ascii_eq_ignore_case(cmd, b"service") {
        unsafe {
            init::cmd_service(b"");
        }
    } else if starts_with_ignore_case(cmd, b"service ") {
        let arg = suffix(cmd, 8);
        unsafe {
            init::cmd_service(arg);
        }
    } else if ascii_eq_ignore_case(cmd, b"stats") {
        unsafe {
            init::cmd_stats();
        }
    } else if ascii_eq_ignore_case(cmd, b"reboot") {
        unsafe {
            vga_set_color(ATTR_RED);
            print("Rebooting...\n");
            machine_reboot();
        }
    } else {
        unsafe {
            vga_set_color(ATTR_RED);
            print("Unknown command: ");
            vga_puts_len(cmd.as_ptr(), cmd.len());
            print("\n");
            vga_set_color(ATTR_WHITE);
        }
    }
}

// ---------- точка входа ----------
#[no_mangle]
pub extern "C" fn kmain() -> ! {
    let mut line = [0u8; LINE_MAX];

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
        print("\n");

        // Встроенный init: планировщик потоков + менеджер сервисов.
        sched::init();
        init::init_boot();

        vga_set_color(ATTR_WHITE);
        print("\nType 'help' for available commands.\n\n");

        loop {
            vga_set_color(ATTR_GREEN);
            print("> ");
            vga_set_color(ATTR_WHITE);

            let mut len = 0usize;
            loop {
                let c = kbd_get_char();
                if c == b'\n' {
                    print("\n");
                    break;
                } else if c == b'\x08' {
                    if len > 0 {
                        len -= 1;
                        vga_put_char(b'\x08');
                    }
                } else if c >= 0x20 && c < 0x7F {
                    if len < LINE_MAX - 1 {
                        *line.as_mut_ptr().add(len) = c;
                        len += 1;
                        vga_put_char(c);
                    }
                }
            }
            let line_slice = core::slice::from_raw_parts(line.as_ptr(), len);
            execute_command(line_slice);
        }
    }
}
