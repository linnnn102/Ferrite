use crate::spinlock::Spinlock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

/// The heap is the 1 MiB at 1-2 MiB: plain RAM, inside the bootloader's identity
/// map, and clear of the kernel, the stack and VGA memory.
pub const HEAP_START: usize = 0x10_0000;
pub const HEAP_SIZE: usize = 0x10_0000;
const HEAP_END: usize = HEAP_START + HEAP_SIZE;

/// Bump allocator state.
struct Bump {
    next: usize,        // first free address
    allocations: usize, // allocations not yet freed
}

/// A bump allocator over [HEAP_START, HEAP_END).
pub struct BumpAllocator {
    inner: Spinlock<Bump>,
}

#[global_allocator]
static ALLOCATOR: BumpAllocator = BumpAllocator {
    inner: Spinlock::new(Bump {
        next: HEAP_START,
        allocations: 0,
    }),
};

/// Rounds `addr` up to a multiple of `align` (which must be a power of two).
const fn align_up(addr: usize, align: usize) -> usize {
    (addr + align - 1) & !(align - 1)
}

// SAFETY: alloc hands out blocks inside [HEAP_START, HEAP_END), aligned as
// requested, and never overlapping a live block, because `next` only moves forward
// while any block is live. That range is RAM that nothing else uses and is mapped
// by the bootloader. The lock makes each call see and update `next` alone.
unsafe impl GlobalAlloc for BumpAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut heap = self.inner.lock();
        let start = align_up(heap.next, layout.align());
        let Some(end) = start.checked_add(layout.size()) else {
            return null_mut();
        };
        if end > HEAP_END {
            return null_mut(); // out of memory: Rust turns this into a panic
        }
        heap.next = end;
        heap.allocations += 1;
        start as *mut u8
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {
        let mut heap = self.inner.lock();
        heap.allocations -= 1;
        // Nothing is live any more, so the whole heap can be reused.
        if heap.allocations == 0 {
            heap.next = HEAP_START;
        }
    }
}

/// Bytes currently handed out (for a `meminfo` command later).
#[allow(dead_code)] // used by the shell
pub fn used() -> usize {
    ALLOCATOR.inner.lock().next - HEAP_START
}
