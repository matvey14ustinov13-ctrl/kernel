//! Простой bump-аллокатор кучи для `alloc` в ядре.
//!
//! Область кучи: 0x150000..0x188000 (224 КБ) — свободная identity-мапленная
//! память между стеками сервисных потоков (0x140000..0x150000) и стеком
//! главного потока (вершина 0x190000). dealloc — no-op (память не
//! возвращается), чего достаточно для shell/ramfs.

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

const HEAP_START: usize = 0x150000;
const HEAP_END: usize = 0x188000;

static NEXT: AtomicUsize = AtomicUsize::new(HEAP_START);

pub struct BumpAllocator;

unsafe impl GlobalAlloc for BumpAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let align = layout.align().max(16);
        let cur = NEXT.load(Ordering::Relaxed);
        let aligned = (cur + align - 1) & !(align - 1);
        let end = match aligned.checked_add(layout.size()) {
            Some(e) => e,
            None => return core::ptr::null_mut(),
        };
        if end > HEAP_END {
            return core::ptr::null_mut();
        }
        NEXT.store(end, Ordering::Relaxed);
        aligned as *mut u8
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[global_allocator]
static ALLOCATOR: BumpAllocator = BumpAllocator;

/// Сколько байт кучи уже занято.
pub fn used() -> usize {
    NEXT.load(Ordering::Relaxed).saturating_sub(HEAP_START)
}

/// Полный размер кучи в байтах.
pub fn total() -> usize {
    HEAP_END - HEAP_START
}
