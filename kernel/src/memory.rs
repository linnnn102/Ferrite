//! Physical memory: the BIOS memory map (E820) and a frame allocator that
//! hands out 4 KiB pages of RAM.

use crate::interrupts;
use crate::spinlock::Spinlock;

/// Size of a page / frame.
pub const FRAME_SIZE: u64 = 4096;

/// Where the bootloader stored the E820 map (see boot/e820.asm).
const MEMORY_MAP: usize = 0x5000;

/// Frames below this belong to the kernel: its code, stacks, heap (1-2 MiB).
const FIRST_FREE: u64 = 0x20_0000;

/// The most RAM we manage. The kernel identity-maps the first 1 GiB.
pub const MAX_PHYS: u64 = 1 << 30;
const MAX_FRAMES: usize = (MAX_PHYS / FRAME_SIZE) as usize;

/// One entry of the BIOS memory map.
#[derive(Clone, Copy)]
#[repr(C, packed)]
pub struct E820Entry {
    pub base: u64,
    pub length: u64,
    pub kind: u32,
    pub attributes: u32,
}

impl E820Entry {
    /// Type 1 is RAM the OS may use. Everything else is reserved.
    pub fn is_usable(&self) -> bool {
        self.kind == 1
    }

    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            1 => "usable",
            2 => "reserved",
            3 => "ACPI reclaimable",
            4 => "ACPI NVS",
            5 => "bad memory",
            _ => "unknown",
        }
    }
}

/// The memory map the bootloader got from the BIOS.
pub fn memory_map() -> &'static [E820Entry] {
    // SAFETY: the bootloader wrote a u32 count at MEMORY_MAP and that many
    // 24-byte entries after it (at most 64). Nothing writes there afterwards,
    // and the region is identity-mapped.
    unsafe {
        let count = (MEMORY_MAP as *const u32).read() as usize;
        core::slice::from_raw_parts((MEMORY_MAP + 8) as *const E820Entry, count.min(64))
    }
}

/// A bitmap with one bit per frame: 1 = in use (or not RAM), 0 = free.
struct FrameAllocator {
    bitmap: [u64; MAX_FRAMES / 64],
    total: usize,
    free: usize,
}

/// Locked only with interrupts off: the process code frees frames from
/// interrupt handlers too (see process.rs for why that matters).
static FRAMES: Spinlock<FrameAllocator> = Spinlock::new(FrameAllocator {
    bitmap: [u64::MAX; MAX_FRAMES / 64], // everything "in use" until init
    total: 0,
    free: 0,
});

/// Marks every whole frame of usable RAM above FIRST_FREE as free.
pub fn init() {
    interrupts::without_interrupts(|| {
        let mut frames = FRAMES.lock();
        for entry in memory_map().iter().filter(|e| e.is_usable()) {
            let start = (entry.base.max(FIRST_FREE)).next_multiple_of(FRAME_SIZE);
            let end = (entry.base + entry.length).min(MAX_PHYS) / FRAME_SIZE * FRAME_SIZE;
            let mut addr = start;
            while addr < end {
                let index = (addr / FRAME_SIZE) as usize;
                frames.bitmap[index / 64] &= !(1 << (index % 64));
                frames.total += 1;
                frames.free += 1;
                addr += FRAME_SIZE;
            }
        }
    });
}

/// Takes a free frame and returns its physical address. The frame is
/// zeroed. `None` when memory is full.
pub fn alloc_frame() -> Option<u64> {
    let addr = interrupts::without_interrupts(|| {
        let mut frames = FRAMES.lock();
        let word = frames.bitmap.iter().position(|&w| w != u64::MAX)?;
        let bit = frames.bitmap[word].trailing_ones() as usize;
        frames.bitmap[word] |= 1 << bit;
        frames.free -= 1;
        Some((word * 64 + bit) as u64 * FRAME_SIZE)
    })?;
    // SAFETY: the frame was free, so nothing else uses it, and all RAM below
    // MAX_PHYS is identity-mapped by paging::init.
    unsafe { core::ptr::write_bytes(addr as *mut u8, 0, FRAME_SIZE as usize) };
    Some(addr)
}

/// Gives a frame from `alloc_frame` back.
pub fn free_frame(addr: u64) {
    if !(FIRST_FREE..MAX_PHYS).contains(&addr) || !addr.is_multiple_of(FRAME_SIZE) {
        panic!("free_frame: invalid address {:#x}", addr);
    }
    interrupts::without_interrupts(|| {
        let mut frames = FRAMES.lock();
        let index = (addr / FRAME_SIZE) as usize;
        let mask = 1 << (index % 64);
        if frames.bitmap[index / 64] & mask == 0 {
            panic!("free_frame: frame {:#x} is already free", addr);
        }
        frames.bitmap[index / 64] &= !mask;
        frames.free += 1;
    });
}

/// (free frames, total frames) for `meminfo`.
pub fn frame_stats() -> (usize, usize) {
    interrupts::without_interrupts(|| {
        let frames = FRAMES.lock();
        (frames.free, frames.total)
    })
}
