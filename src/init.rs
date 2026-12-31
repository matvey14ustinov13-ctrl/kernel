//! Встроенный init — упрощённый аналог systemd на потоках ядра.
//!
//! Сервис = поток ядра + описание (имя, функция, политика перезапуска,
//! число перезапусков, состояние). Менеджер сервисов:
//!   - регистрирует сервисы и автозапускает включённые (enabled);
//!   - перезапускает упавшие сервисы по политике no / on-failure / always
//!     с ограничением max_restarts;
//!   - умеет запускать/останавливать/перезапускать сервисы из shell;
//!   - показывает состояние сервисов (команды `services`, `service ...`).
//!
//! Всё кооперативно: сервисные потоки обязаны периодически вызывать
//! `sched::yield_now()`, тогда остановка и перезапуск работают.

use core::ptr::addr_of_mut;

use crate::sched;
use crate::{ascii_eq_ignore_case, print, starts_with_ignore_case, suffix, trim};

pub const MAX_SERVICES: usize = 6;

// «Виртуальное время» сервисов измеряется в yield-итерациях.
const HEARTBEAT_PERIOD: u64 = 2_000_000;
const CRASH_YIELDS: u64 = 1_000_000;

const ATTR_GREEN: u8 = 0x0A;
const ATTR_WHITE: u8 = 0x0F;
const ATTR_RED: u8 = 0x0C;
const ATTR_YELLOW: u8 = 0x0E;
const ATTR_CYAN: u8 = 0x0B;

extern "C" {
    fn vga_set_color(attr: u8);
    fn dbg_char(c: u8);
}

/// Вывод строки в отладочный порт 0xE9 (не мешает shell на VGA).
unsafe fn dbg_str(s: &str) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        dbg_char(*b.as_ptr().add(i));
        i += 1;
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum ServiceState {
    Inactive,
    Active,
    Failed,
    Stopped,
}

impl ServiceState {
    fn name(self) -> &'static str {
        match self {
            ServiceState::Inactive => "inactive",
            ServiceState::Active => "active",
            ServiceState::Failed => "failed",
            ServiceState::Stopped => "stopped",
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum RestartPolicy {
    No,
    OnFailure,
    Always,
}

impl RestartPolicy {
    fn name(self) -> &'static str {
        match self {
            RestartPolicy::No => "no",
            RestartPolicy::OnFailure => "on-failure",
            RestartPolicy::Always => "always",
        }
    }
}

#[derive(Copy, Clone)]
pub struct Service {
    used: bool,
    name: &'static str,
    desc: &'static str,
    func: Option<fn() -> i64>,
    policy: RestartPolicy,
    enabled: bool,
    state: ServiceState,
    restarts: u32,
    max_restarts: u32,
    thread: i32,
    exit_code: i64,
}

impl Service {
    const fn empty() -> Service {
        Service {
            used: false,
            name: "",
            desc: "",
            func: None,
            policy: RestartPolicy::No,
            enabled: false,
            state: ServiceState::Inactive,
            restarts: 0,
            max_restarts: 0,
            thread: -1,
            exit_code: 0,
        }
    }
}

static mut SERVICES: [Service; MAX_SERVICES] = [Service::empty(); MAX_SERVICES];
static mut COUNTER: u64 = 0;

#[inline(always)]
unsafe fn svc(i: usize) -> *mut Service {
    (addr_of_mut!(SERVICES) as *mut Service).add(i)
}

// ---------- вспомогательный вывод ----------

unsafe fn p_dec(mut v: u64) {
    let mut buf = [0u8; 20];
    let mut n = 0usize;
    if v == 0 {
        print("0");
        return;
    }
    while v > 0 {
        *buf.as_mut_ptr().add(n) = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    let mut i = 0usize;
    while i < n {
        let ch = *buf.as_ptr().add(n - 1 - i);
        crate::vga_puts_slice(core::slice::from_raw_parts(&ch as *const u8, 1));
        i += 1;
    }
}

fn digits10(mut v: u64) -> usize {
    let mut d = 1usize;
    while v >= 10 {
        v /= 10;
        d += 1;
    }
    d
}

unsafe fn p_pad(s: &str, width: usize) {
    print(s);
    let mut i = s.len();
    while i < width {
        print(" ");
        i += 1;
    }
}

unsafe fn log_prefix() {
    vga_set_color(ATTR_CYAN);
    print("[init] ");
}

unsafe fn log_plain(s: &str) {
    log_prefix();
    vga_set_color(ATTR_WHITE);
    print(s);
    print("\n");
}

unsafe fn print_signed(v: i64) {
    if v < 0 {
        print("-");
        p_dec((-(v + 1)) as u64 + 1);
    } else {
        p_dec(v as u64);
    }
}

// ---------- демонстрационные сервисы ----------

/// counter: бесконечно увеличивает глобальный счётчик (виден в `stats`).
fn svc_counter() -> i64 {
    loop {
        unsafe {
            COUNTER = COUNTER.wrapping_add(1);
        }
        sched::yield_now();
    }
}

/// heartbeat: «always»-сервис, периодически пишет отметку о жизни
/// в отладочный порт 0xE9 (debug.log / QEMU -debugcon), не засоряя VGA.
fn svc_heartbeat() -> i64 {
    let mut n: u64 = 0;
    loop {
        sched::yield_now();
        n = n.wrapping_add(1);
        if n >= HEARTBEAT_PERIOD {
            n = 0;
            unsafe {
                dbg_str("[heartbeat] tick\n");
            }
        }
    }
}

/// crasher: имитирует падение (возвращает код ошибки 1), init перезапускает
/// его до исчерпания max_restarts, после чего сервис переходит в failed.
fn svc_crasher() -> i64 {
    unsafe {
        log_prefix();
        vga_set_color(ATTR_YELLOW);
        print("crasher: started, will fail after ");
        p_dec(CRASH_YIELDS);
        print(" yields\n");
        vga_set_color(ATTR_WHITE);
    }
    let mut n: u64 = 0;
    while n < CRASH_YIELDS {
        sched::yield_now();
        n += 1;
    }
    1 // ненулевой код возврата = ошибка
}

// ---------- менеджер сервисов ----------

fn register(
    name: &'static str,
    desc: &'static str,
    func: fn() -> i64,
    policy: RestartPolicy,
    enabled: bool,
    max_restarts: u32,
) {
    unsafe {
        let mut i = 0;
        while i < MAX_SERVICES {
            let s = svc(i);
            if !(*s).used {
                *s = Service {
                    used: true,
                    name,
                    desc,
                    func: Some(func),
                    policy,
                    enabled,
                    state: ServiceState::Inactive,
                    restarts: 0,
                    max_restarts,
                    thread: -1,
                    exit_code: 0,
                };
                return;
            }
            i += 1;
        }
    }
}

/// Точка входа сервисного потока: arg = индекс сервиса.
fn service_thread_entry(idx: u64) -> i64 {
    unsafe {
        let s = svc(idx as usize);
        match (*s).func {
            Some(f) => f(),
            None => 1,
        }
    }
}

unsafe fn start_index(idx: usize, announce: bool) -> bool {
    let s = svc(idx);
    if !(*s).used {
        return false;
    }
    if (*s).state == ServiceState::Active {
        if announce {
            print("service: already active\n");
        }
        return false;
    }
    match sched::spawn(service_thread_entry, idx as u64) {
        Some(tid) => {
            (*s).thread = tid as i32;
            (*s).state = ServiceState::Active;
            if announce {
                log_prefix();
                vga_set_color(ATTR_GREEN);
                print("started '");
                print((*s).name);
                print("' (thread ");
                p_dec(tid as u64);
                print(")\n");
                vga_set_color(ATTR_WHITE);
            }
            true
        }
        None => {
            (*s).state = ServiceState::Failed;
            log_prefix();
            vga_set_color(ATTR_RED);
            print("failed to spawn '");
            print((*s).name);
            print("': no free thread slots\n");
            vga_set_color(ATTR_WHITE);
            false
        }
    }
}

fn find_by_name(name: &[u8]) -> Option<usize> {
    unsafe {
        let mut i = 0;
        while i < MAX_SERVICES {
            let s = svc(i);
            if (*s).used && ascii_eq_ignore_case(name, (*s).name.as_bytes()) {
                return Some(i);
            }
            i += 1;
        }
        None
    }
}

/// Вызывается планировщиком при переиспользовании потока-зомби.
pub fn on_thread_exit(tid: i32, code: i64, stopped: bool) {
    unsafe {
        let mut idx = usize::MAX;
        let mut i = 0;
        while i < MAX_SERVICES {
            let s = svc(i);
            if (*s).used && (*s).thread == tid {
                idx = i;
                break;
            }
            i += 1;
        }
        if idx == usize::MAX {
            return;
        }
        let s = svc(idx);
        (*s).thread = -1;
        (*s).exit_code = code;

        if stopped {
            (*s).state = ServiceState::Stopped;
            log_prefix();
            vga_set_color(ATTR_YELLOW);
            print("stopped '");
            print((*s).name);
            print("'\n");
            vga_set_color(ATTR_WHITE);
            return;
        }

        log_prefix();
        vga_set_color(if code == 0 { ATTR_WHITE } else { ATTR_RED });
        print("service '");
        print((*s).name);
        print("' exited with code ");
        print_signed(code);
        print("\n");
        vga_set_color(ATTR_WHITE);

        let want_restart = match (*s).policy {
            RestartPolicy::No => false,
            RestartPolicy::OnFailure => code != 0,
            RestartPolicy::Always => true,
        };

        if want_restart {
            if (*s).restarts < (*s).max_restarts {
                (*s).restarts += 1;
                log_prefix();
                vga_set_color(ATTR_YELLOW);
                print("restarting '");
                print((*s).name);
                print("' (attempt ");
                p_dec((*s).restarts as u64);
                print("/");
                p_dec((*s).max_restarts as u64);
                print(")\n");
                vga_set_color(ATTR_WHITE);
                // Разблокируем start_index (state ещё Active после запуска).
                (*s).state = ServiceState::Inactive;
                if !start_index(idx, false) {
                    (*s).state = ServiceState::Failed;
                }
            } else {
                (*s).state = ServiceState::Failed;
                log_prefix();
                vga_set_color(ATTR_RED);
                print("service '");
                print((*s).name);
                print("' failed: restart limit reached\n");
                vga_set_color(ATTR_WHITE);
            }
        } else {
            (*s).state = if code == 0 {
                ServiceState::Stopped
            } else {
                ServiceState::Failed
            };
        }
    }
}

/// Запуск init: регистрация сервисов и автозапуск enabled.
pub fn init_boot() {
    unsafe {
        log_plain("service manager started");
        register(
            "heartbeat",
            "periodic liveness message",
            svc_heartbeat,
            RestartPolicy::Always,
            true,
            100,
        );
        register(
            "counter",
            "background counter (see stats)",
            svc_counter,
            RestartPolicy::Always,
            true,
            100,
        );
        register(
            "crasher",
            "demo failure with restart limit",
            svc_crasher,
            RestartPolicy::OnFailure,
            true,
            3,
        );

        let mut i = 0;
        while i < MAX_SERVICES {
            let s = svc(i);
            if (*s).used && (*s).enabled {
                start_index(i, true);
            }
            i += 1;
        }
    }
}

// ---------- команды shell ----------

pub unsafe fn cmd_services() {
    vga_set_color(ATTR_GREEN);
    print("NAME        STATE     RESTARTS  POLICY      DESCRIPTION\n");
    vga_set_color(ATTR_WHITE);
    let mut i = 0;
    while i < MAX_SERVICES {
        let s = svc(i);
        if (*s).used {
            p_pad((*s).name, 12);
            p_pad((*s).state.name(), 10);

            let r = (*s).restarts as u64;
            let m = (*s).max_restarts as u64;
            p_dec(r);
            print("/");
            p_dec(m);
            let mut w = digits10(r) + 1 + digits10(m);
            while w < 10 {
                print(" ");
                w += 1;
            }

            p_pad((*s).policy.name(), 12);
            print((*s).desc);
            print("\n");
        }
        i += 1;
    }
}

unsafe fn stop_index(idx: usize) -> bool {
    let s = svc(idx);
    if (*s).state != ServiceState::Active {
        return false;
    }
    let tid = (*s).thread;
    if tid < 0 {
        return false;
    }
    if sched::stop(tid as usize) {
        log_prefix();
        vga_set_color(ATTR_YELLOW);
        print("stopping '");
        print((*s).name);
        print("'...\n");
        vga_set_color(ATTR_WHITE);
        true
    } else {
        false
    }
}

unsafe fn wait_inactive(s: *mut Service) {
    // Даём потоку дойти до yield; планировщик переиспользует зомби
    // и вызовет on_thread_exit(), который сменит состояние сервиса.
    let mut guard = 0u64;
    while (*s).state == ServiceState::Active && guard < 1_000_000 {
        sched::yield_now();
        guard += 1;
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Action {
    Start,
    Stop,
    Restart,
}

/// `service [list]` | `service start NAME` | `service stop NAME` | `service restart NAME`
pub unsafe fn cmd_service(args: &[u8]) {
    let a = trim(args);
    if a.is_empty() || ascii_eq_ignore_case(a, b"list") {
        cmd_services();
        return;
    }

    let action: Action;
    let rest: &[u8];

    if starts_with_ignore_case(a, b"start ") || ascii_eq_ignore_case(a, b"start") {
        action = Action::Start;
        rest = if a.len() > 5 { trim(suffix(a, 5)) } else { b"" };
    } else if starts_with_ignore_case(a, b"stop ") || ascii_eq_ignore_case(a, b"stop") {
        action = Action::Stop;
        rest = if a.len() > 4 { trim(suffix(a, 4)) } else { b"" };
    } else if starts_with_ignore_case(a, b"restart ") || ascii_eq_ignore_case(a, b"restart") {
        action = Action::Restart;
        rest = if a.len() > 7 { trim(suffix(a, 7)) } else { b"" };
    } else {
        vga_set_color(ATTR_RED);
        print("usage: service [list | start NAME | stop NAME | restart NAME]\n");
        vga_set_color(ATTR_WHITE);
        return;
    }

    if rest.is_empty() {
        vga_set_color(ATTR_RED);
        print("service: missing service name\n");
        vga_set_color(ATTR_WHITE);
        return;
    }

    match find_by_name(rest) {
        None => {
            vga_set_color(ATTR_RED);
            print("service: unknown service: ");
            crate::vga_puts_slice(rest);
            print("\n");
            vga_set_color(ATTR_WHITE);
        }
        Some(idx) => {
            let s = svc(idx);
            match action {
                Action::Start => {
                    if (*s).state == ServiceState::Active {
                        vga_set_color(ATTR_YELLOW);
                        print("service: '");
                        print((*s).name);
                        print("' is already active\n");
                        vga_set_color(ATTR_WHITE);
                    } else {
                        // ручной запуск не должен тратить лимит авто-перезапусков
                        if (*s).state == ServiceState::Failed && (*s).restarts >= (*s).max_restarts {
                            (*s).restarts = 0;
                        }
                        start_index(idx, true);
                    }
                }
                Action::Stop => {
                    if (*s).state != ServiceState::Active {
                        vga_set_color(ATTR_YELLOW);
                        print("service: '");
                        print((*s).name);
                        print("' is not active\n");
                        vga_set_color(ATTR_WHITE);
                    } else if stop_index(idx) {
                        wait_inactive(s);
                    }
                }
                Action::Restart => {
                    if (*s).state == ServiceState::Active {
                        if stop_index(idx) {
                            wait_inactive(s);
                        }
                    }
                    if (*s).state != ServiceState::Active {
                        if (*s).state == ServiceState::Failed && (*s).restarts >= (*s).max_restarts {
                            (*s).restarts = 0;
                        }
                        start_index(idx, true);
                    }
                }
            }
        }
    }
}

pub unsafe fn cmd_stats() {
    print("scheduler switches: ");
    p_dec(sched::switch_count());
    print("\n");
    print("counter value:      ");
    p_dec(COUNTER);
    print("\n");
    print("service threads:    ");
    p_dec(sched::thread_count() as u64);
    print("\n");

    print("service states:     ");
    let mut i = 0;
    while i < MAX_SERVICES {
        let s = svc(i);
        if (*s).used {
            print((*s).name);
            print("=");
            print((*s).state.name());
            print(" ");
        }
        i += 1;
    }
    print("\n");
}
