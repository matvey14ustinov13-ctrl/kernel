//! Кооперативный планировщик потоков ядра (без прерываний).
//!
//! Потоки переключаются только явно — вызовом `yield_now()` / `sched_yield()`.
//! Главный поток (tid 0) — это поток, в котором работает shell; его стек
//! расположен в entry.asm (вершина 0x190000). Для сервисных потоков
//! (tid 1..MAX_THREADS-1) статические стеки по 8 КБ размещены в области
//! 0x140000..0x150000 (identity-маппинг, свободная память выше ядра).

use core::ptr::addr_of_mut;

pub const MAX_THREADS: usize = 8;
pub const MAIN_TID: usize = 0;

const STACK_REGION_BASE: usize = 0x140000;
const STACK_STRIDE: usize = 0x2000; // 8 КБ на поток

#[derive(Copy, Clone, PartialEq, Eq)]
#[repr(u32)]
pub enum ThreadState {
    Free = 0,
    Ready = 1,
    Running = 2,
    Zombie = 3,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct Thread {
    pub rsp: u64,
    pub state: ThreadState,
    pub stop: bool,
    pub exit_code: i64,
    pub entry: usize, // fn(u64) -> i64 как адрес
    pub arg: u64,
}

impl Thread {
    const fn empty() -> Thread {
        Thread {
            rsp: 0,
            state: ThreadState::Free,
            stop: false,
            exit_code: 0,
            entry: 0,
            arg: 0,
        }
    }
}

static mut THREADS: [Thread; MAX_THREADS] = [Thread::empty(); MAX_THREADS];
static mut CURRENT: usize = MAIN_TID;
static mut SWITCH_COUNT: u64 = 0;

extern "C" {
    fn thread_switch(old_rsp: *mut u64, new_rsp: u64);
    fn thread_trampoline();
}

#[inline(always)]
unsafe fn th(tid: usize) -> *mut Thread {
    (addr_of_mut!(THREADS) as *mut Thread).add(tid)
}

/// Инициализация планировщика: главный поток (shell) становится текущим.
pub fn init() {
    unsafe {
        let mut i = 0;
        while i < MAX_THREADS {
            let t = th(i);
            (*t).rsp = 0;
            (*t).state = if i == MAIN_TID {
                ThreadState::Running
            } else {
                ThreadState::Free
            };
            (*t).stop = false;
            (*t).exit_code = 0;
            (*t).entry = 0;
            (*t).arg = 0;
            i += 1;
        }
        CURRENT = MAIN_TID;
        SWITCH_COUNT = 0;
    }
}

/// Создать поток, выполняющий `entry(arg)` на собственном стеке.
/// Возвращает tid или None, если свободных слотов нет.
pub fn spawn(entry: fn(u64) -> i64, arg: u64) -> Option<usize> {
    unsafe {
        let mut tid = MAX_THREADS;
        let mut i = 1;
        while i < MAX_THREADS {
            if (*th(i)).state == ThreadState::Free {
                tid = i;
                break;
            }
            i += 1;
        }
        if tid == MAX_THREADS {
            return None;
        }

        // Стек потока: [STACK_REGION_BASE + tid*STRIDE, +STRIDE)
        let stack_top = STACK_REGION_BASE + (tid + 1) * STACK_STRIDE;

        // Кадр для thread_switch:
        //   [stack_top-16]              = адрес thread_trampoline (ret)
        //   [stack_top-64 .. stack_top-16) = 6 callee-saved регистров (нули)
        let slot = (stack_top - 16) as *mut u64;
        *slot = thread_trampoline as *const () as usize as u64;
        let sp = (stack_top - 64) as *mut u64;
        let mut k = 0;
        while k < 6 {
            *sp.add(k) = 0;
            k += 1;
        }

        let t = th(tid);
        (*t).rsp = sp as u64;
        (*t).state = ThreadState::Ready;
        (*t).stop = false;
        (*t).exit_code = 0;
        (*t).entry = entry as *const () as usize;
        (*t).arg = arg;
        Some(tid)
    }
}

/// Попросить поток завершиться (поток проверяет флаг на ближайшем yield).
pub fn stop(tid: usize) -> bool {
    unsafe {
        if tid == MAIN_TID || tid >= MAX_THREADS {
            return false;
        }
        let t = th(tid);
        let st = (*t).state;
        if st == ThreadState::Ready || st == ThreadState::Running {
            (*t).stop = true;
            true
        } else {
            false
        }
    }
}

pub fn switch_count() -> u64 {
    unsafe { SWITCH_COUNT }
}

pub fn thread_count() -> usize {
    unsafe {
        let mut n = 0usize;
        let mut i = 1;
        while i < MAX_THREADS {
            let st = (*th(i)).state;
            if st == ThreadState::Ready || st == ThreadState::Running {
                n += 1;
            }
            i += 1;
        }
        n
    }
}

/// Точка входа нового потока (вызывается из thread_trampoline).
#[no_mangle]
pub extern "C" fn thread_entry() -> ! {
    unsafe {
        let tid = CURRENT;
        let t = th(tid);
        let entry = (*t).entry;
        let arg = (*t).arg;
        let f: fn(u64) -> i64 = core::mem::transmute(entry);
        let code = f(arg);
        (*t).exit_code = code;
        (*t).state = ThreadState::Zombie;
    }
    loop {
        yield_now();
    }
}

/// Экспорт для C-слоя (kernel.c): ожидание клавиатуры вызывает sched_yield().
#[no_mangle]
pub extern "C" fn sched_yield() {
    yield_now();
}

/// Кооперативная передача управления следующему готовому потоку
/// (round-robin). Здесь же переиспользуются завершившиеся потоки-зомби.
pub fn yield_now() {
    unsafe {
        let cur = CURRENT;
        let ct = th(cur);

        // Запрос остановки: поток завершается в ближайшей точке yield.
        if cur != MAIN_TID
            && (*ct).stop
            && (*ct).state == ThreadState::Running
        {
            (*ct).state = ThreadState::Zombie;
            (*ct).exit_code = 0;
        }

        if (*ct).state == ThreadState::Running {
            (*ct).state = ThreadState::Ready;
        }

        // Переиспользуем зомби (кроме текущего — он ещё на своём стеке).
        let mut t = 0;
        while t < MAX_THREADS {
            if t != cur && (*th(t)).state == ThreadState::Zombie {
                let code = (*th(t)).exit_code;
                let stopped = (*th(t)).stop;
                (*th(t)).state = ThreadState::Free;
                crate::init::on_thread_exit(t as i32, code, stopped);
            }
            t += 1;
        }

        // Выбор следующего готового потока (round-robin).
        let mut next = usize::MAX;
        let mut off = 1;
        while off <= MAX_THREADS {
            let c = (cur + off) % MAX_THREADS;
            if (*th(c)).state == ThreadState::Ready {
                next = c;
                break;
            }
            off += 1;
        }

        if next == usize::MAX {
            // Готовых потоков нет (теоретически недостижимо: main всегда Ready).
            loop {
                core::arch::asm!("cli", "hlt");
            }
        }

        (*th(next)).state = ThreadState::Running;
        CURRENT = next;
        SWITCH_COUNT = SWITCH_COUNT.wrapping_add(1);

        let old_rsp = addr_of_mut!((*ct).rsp);
        let new_rsp = (*th(next)).rsp;
        thread_switch(old_rsp, new_rsp);
    }
}
