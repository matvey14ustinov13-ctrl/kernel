//! Встроенный init — упрощённый аналог systemd на потоках ядра.
//!
//! Сервис = поток ядра + описание (имя, функция, политика перезапуска,
//! число перезапусков, состояние). Менеджер сервисов:
//!   - регистрирует сервисы и автозапускает включённые (enabled);
//!   - перезапускает упавшие сервисы по политике no / on-failure / always
//!     с ограничением max_restarts;
//!   - умеет запускать/останавливать/перезапускать сервисы из shell;
//!   - отдаёт таблицу сервисов и статистику строками (для shlang Host).
//!
//! Всё кооперативно: сервисные потоки обязаны периодически вызывать
//! `sched::yield_now()`, тогда остановка и перезапуск работают.

use core::ptr::addr_of_mut;

use alloc::format;
use alloc::string::String;

use crate::sched;
use crate::print;

const HEARTBEAT_PERIOD: u64 = 2_000_000;
const CRASH_YIELDS: u64 = 1_000_000;

const ATTR_GREEN: u8 = 0x0A;
const ATTR_WHITE: u8 = 0x0F;
const ATTR_RED: u8 = 0x0C;
const ATTR_YELLOW: u8 = 0x0E;
const ATTR_CYAN: u8 = 0x0B;

pub const MAX_SERVICES: usize = 6;

extern "C" {
    fn vga_set_color(attr: u8);
    fn dbg_char(c: u8);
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

unsafe fn log_line(color: u8, text: &str) {
    vga_set_color(ATTR_CYAN);
    print("[init] ");
    vga_set_color(color);
    print(text);
    print("\n");
    vga_set_color(ATTR_WHITE);
}

unsafe fn dbg_str(s: &str) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        dbg_char(*b.as_ptr().add(i));
        i += 1;
    }
}

// ---------- демонстрационные сервисы ----------

fn svc_counter() -> i64 {
    loop {
        unsafe {
            COUNTER = COUNTER.wrapping_add(1);
        }
        sched::yield_now();
    }
}

/// heartbeat: «always»-сервис, пишет отметку в порт 0xE9 (debug.log).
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

/// crasher: имитирует падение (возвращает код 1), init перезапускает
/// его до исчерпания max_restarts, после чего сервис переходит в failed.
fn svc_crasher() -> i64 {
    unsafe {
        log_line(
            ATTR_YELLOW,
            &format!("crasher: started, will fail after {} yields", CRASH_YIELDS),
        );
    }
    let mut n: u64 = 0;
    while n < CRASH_YIELDS {
        sched::yield_now();
        n += 1;
    }
    1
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

fn service_thread_entry(idx: u64) -> i64 {
    unsafe {
        let s = svc(idx as usize);
        match (*s).func {
            Some(f) => f(),
            None => 1,
        }
    }
}

/// Запустить сервис idx. Ok(msg) — сообщение без "[init] " и без '\n'.
unsafe fn start_index(idx: usize) -> Result<String, String> {
    let s = svc(idx);
    if !(*s).used {
        return Err(String::from("svc: unknown service"));
    }
    if (*s).state == ServiceState::Active {
        return Err(format!("svc: '{}' is already active", (*s).name));
    }
    match sched::spawn(service_thread_entry, idx as u64) {
        Some(tid) => {
            (*s).thread = tid as i32;
            (*s).state = ServiceState::Active;
            Ok(format!("started '{}' (thread {})", (*s).name, tid))
        }
        None => {
            (*s).state = ServiceState::Failed;
            Err(format!(
                "svc: failed to spawn '{}': no free thread slots",
                (*s).name
            ))
        }
    }
}

fn find_by_name(name: &str) -> Option<usize> {
    unsafe {
        let mut i = 0;
        while i < MAX_SERVICES {
            let s = svc(i);
            if (*s).used && (*s).name.eq_ignore_ascii_case(name) {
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
            // Сообщение о ручной остановке возвращает service_ctl().
            (*s).state = ServiceState::Stopped;
            return;
        }

        log_line(
            if code == 0 { ATTR_WHITE } else { ATTR_RED },
            &format!("service '{}' exited with code {}", (*s).name, code),
        );

        let want_restart = match (*s).policy {
            RestartPolicy::No => false,
            RestartPolicy::OnFailure => code != 0,
            RestartPolicy::Always => true,
        };

        if want_restart {
            if (*s).restarts < (*s).max_restarts {
                (*s).restarts += 1;
                log_line(
                    ATTR_YELLOW,
                    &format!(
                        "restarting '{}' (attempt {}/{})",
                        (*s).name, (*s).restarts, (*s).max_restarts
                    ),
                );
                (*s).state = ServiceState::Inactive;
                match start_index(idx) {
                    Ok(msg) => log_line(ATTR_GREEN, &msg),
                    Err(e) => {
                        (*s).state = ServiceState::Failed;
                        log_line(ATTR_RED, &e);
                    }
                }
            } else {
                (*s).state = ServiceState::Failed;
                log_line(
                    ATTR_RED,
                    &format!("service '{}' failed: restart limit reached", (*s).name),
                );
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
        log_line(ATTR_WHITE, "service manager started");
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
                match start_index(i) {
                    Ok(msg) => log_line(ATTR_GREEN, &msg),
                    Err(e) => log_line(ATTR_RED, &e),
                }
            }
            i += 1;
        }
    }
}

// ---------- API для shlang Host ----------

pub fn services_table() -> String {
    unsafe {
        let mut out = String::new();
        out.push_str("NAME        STATE     RESTARTS  POLICY      DESCRIPTION\n");
        let mut i = 0;
        while i < MAX_SERVICES {
            let s = svc(i);
            if (*s).used {
                out.push_str(&format!(
                    "{:<12}{:<10}{:<10}{:<12}{}\n",
                    (*s).name,
                    (*s).state.name(),
                    format!("{}/{}", (*s).restarts, (*s).max_restarts),
                    (*s).policy.name(),
                    (*s).desc
                ));
            }
            i += 1;
        }
        out
    }
}

pub fn stats_string() -> String {
    unsafe {
        let mut states = String::new();
        let mut i = 0;
        while i < MAX_SERVICES {
            let s = svc(i);
            if (*s).used {
                states.push_str((*s).name);
                states.push('=');
                states.push_str((*s).state.name());
                states.push(' ');
            }
            i += 1;
        }
        let counter = COUNTER;
        format!(
            "scheduler switches: {}\ncounter value:      {}\nservice threads:    {}\nservice states:     {}\n",
            sched::switch_count(),
            counter,
            sched::thread_count(),
            states
        )
    }
}

pub fn counter_value() -> u64 {
    unsafe { COUNTER }
}

unsafe fn wait_inactive(s: *mut Service) {
    let mut guard = 0u64;
    while (*s).state == ServiceState::Active && guard < 1_000_000 {
        sched::yield_now();
        guard += 1;
    }
}

/// Управление сервисом из shlang: action = start | stop | restart.
/// Возвращает текст для вывода (Ok) или сообщение об ошибке (Err).
pub fn service_ctl(action: &str, name: &str) -> Result<String, String> {
    unsafe {
        let idx = match find_by_name(name) {
            Some(i) => i,
            None => return Err(format!("svc: unknown service: {}", name)),
        };
        let s = svc(idx);
        match action {
            "start" => {
                if (*s).state == ServiceState::Failed
                    && (*s).restarts >= (*s).max_restarts
                {
                    (*s).restarts = 0;
                }
                let msg = start_index(idx)?;
                Ok(format!("[init] {}\n", msg))
            }
            "stop" => {
                if (*s).state != ServiceState::Active {
                    return Err(format!("svc: '{}' is not active", (*s).name));
                }
                let tid = (*s).thread;
                if tid < 0 || !sched::stop(tid as usize) {
                    return Err(format!("svc: cannot stop '{}'", (*s).name));
                }
                let mut out = format!("[init] stopping '{}'...\n", (*s).name);
                wait_inactive(s);
                out.push_str(&format!("[init] stopped '{}'\n", (*s).name));
                Ok(out)
            }
            "restart" => {
                let mut out = String::new();
                if (*s).state == ServiceState::Active {
                    let tid = (*s).thread;
                    if tid >= 0 && sched::stop(tid as usize) {
                        out.push_str(&format!("[init] stopping '{}'...\n", (*s).name));
                        wait_inactive(s);
                        out.push_str(&format!("[init] stopped '{}'\n", (*s).name));
                    }
                }
                if (*s).state == ServiceState::Failed
                    && (*s).restarts >= (*s).max_restarts
                {
                    (*s).restarts = 0;
                }
                let msg = start_index(idx)?;
                out.push_str(&format!("[init] {}\n", msg));
                Ok(out)
            }
            other => Err(format!("svc: unknown action: {}", other)),
        }
    }
}
