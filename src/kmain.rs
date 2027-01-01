//! Простое ядро на Rust (no_std, amd64).
//! Вызывается из entry.asm (64-битный режим, long mode).
//! Интерактивный shell реализован на языке shlang (отдельный проект,
//! подключён как git-сабмодуль `shlang/`): файлы, переменные, условия,
//! цепочки/конвейеры, root, сервисы встроенного init.

#![no_std]
#![no_main]
#![allow(unused_unsafe)]

extern crate alloc;

use core::panic::PanicInfo;

// При сборке через `rustc --emit obj` без std/panic_unwind rustc не
// генерирует два служебных символа, которые ожидает liballoc. Определяем
// их сами: shim стабильности аллокатора — пустая функция, обработчик
// ошибки выделения памяти — аварийная остановка.
#[export_name = "_RNvCs3G7pDRQHpOl_7___rustc35___rust_no_alloc_shim_is_unstable_v2"]
pub extern "C" fn rust_no_alloc_shim_is_unstable_v2() {}

#[export_name = "_RNvCs3G7pDRQHpOl_7___rustc26___rust_alloc_error_handler"]
pub extern "C" fn rust_alloc_error_handler(_size: usize, _align: usize) -> ! {
    loop {
        unsafe { core::arch::asm!("cli", "hlt") }
    }
}

mod heap;
mod init;
mod sched;

#[allow(dead_code, unused_imports)]
#[path = "../shlang/src/lib.rs"]
mod shlang;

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
const LINE_MAX: usize = 256;

// «виртуальных yield-итераций» на секунду (для delay в shlang)
const YIELDS_PER_SEC: u64 = 3_000_000;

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

// ---------- вывод ----------

pub(crate) unsafe fn vga_puts_slice(s: &[u8]) {
    vga_puts_len(s.as_ptr(), s.len());
}

pub(crate) unsafe fn print(s: &str) {
    vga_puts_slice(s.as_bytes());
}

/// Вывод UTF-8 строки на VGA (кириллица транслитерируется в CP866).
fn vga_write_utf8(s: &str) {
    for ch in s.chars() {
        let code = ch as u32;
        let byte = if code < 0x80 {
            code as u8
        } else {
            match ch {
                'А'..='Я' => 0x80 + (code - 0x410) as u8,
                'а'..='п' => 0xA0 + (code - 0x430) as u8,
                'р'..='я' => 0xE0 + (code - 0x440) as u8,
                'Ё' => 0xF0,
                'ё' => 0xF1,
                _ => b'?',
            }
        };
        unsafe {
            vga_put_char(byte);
        }
    }
}

// ---------- хост для shlang ----------

struct KernelHost;

impl shlang::Host for KernelHost {
    fn write(&mut self, text: &str) {
        vga_write_utf8(text);
    }

    fn service_list(&mut self) -> alloc::string::String {
        init::services_table()
    }

    fn service_ctl(
        &mut self,
        action: &str,
        name: &str,
    ) -> Result<alloc::string::String, alloc::string::String> {
        init::service_ctl(action, name)
    }

    fn sysinfo(&mut self) -> alloc::string::String {
        let mut s = alloc::string::String::new();
        s.push_str("mateyka-kernel v0.5 (x86_64, UEFI/BIOS, Rust + C + asm + shlang)\n");
        s.push_str(&alloc::format!(
            "heap used / total:  {} / {} bytes\n",
            heap::used(),
            heap::total()
        ));
        s.push_str(&init::stats_string());
        s
    }

    fn clear(&mut self) {
        unsafe {
            vga_init();
            vga_set_color(ATTR_WHITE);
        }
    }

    fn reboot(&mut self) -> bool {
        unsafe { machine_reboot() }
    }

    fn delay(&mut self, secs: u64) {
        // Кооперативная пауза: главный поток в yield, сервисы продолжают жить.
        let mut s = 0u64;
        while s < secs {
            let mut n = 0u64;
            while n < YIELDS_PER_SEC {
                sched::yield_now();
                n += 1;
            }
            s += 1;
        }
    }

    fn version(&mut self) -> &'static str {
        "mateyka-kernel v0.5 (UEFI/BIOS, shlang 0.1)"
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

        // Shell на языке shlang.
        let mut shell = shlang::Interpreter::new(KernelHost);
        shell
            .fs_mut()
            .seed_file("/sys/version", "mateyka-kernel v0.5 (UEFI/BIOS, shlang 0.1)\n");
        shell.fs_mut().seed_file(
            "/home/user/hello.cmd",
            "let name = \"World!\"\nprint \"Hello, (\"name\")\"\nmkdir logs\nwrite logs/note.txt \"Hello from script\"\ncat logs/note.txt\n",
        );

        dbg_char(b'6');
        vga_set_color(ATTR_WHITE);
        print("\nshlang shell ready. Type 'help' or 'run hello.cmd'.\n\n");
        let _ = init::counter_value();

        loop {
            vga_set_color(ATTR_GREEN);
            print(shell.cwd());
            print(if shell.is_root() { "# " } else { "> " });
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
            let cmd = core::str::from_utf8_unchecked(line_slice);
            shell.eval(cmd);
        }
    }
}
