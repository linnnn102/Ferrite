//! The kernel's own page tables.
//!
//! The first 1 GiB of physical memory is identity-mapped (virtual address =
//! physical address), so the kernel can reach any frame directly. The first
//! 2 MiB use 4 KiB pages so single pages can be left unmapped as guards:
//! touching one causes a page fault instead of silently corrupting memory.

use crate::memory::{self, FRAME_SIZE};
use crate::process;
use alloc::boxed::Box;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PRESENT: u64 = 1 << 0;
pub const WRITABLE: u64 = 1 << 1;
pub const USER: u64 = 1 << 2;
/// In a page directory entry: maps a 2 MiB page instead of pointing to a table.
const HUGE: u64 = 1 << 7;

/// The page below the boot stack. The bootloader starts the stack at
/// 0x90000; it may grow down to 0x80000 (64 KiB).
pub const BOOT_STACK_GUARD: u64 = 0x7f000;

/// One page table (at any level): 512 entries, page-aligned as the CPU requires.
#[repr(C, align(4096))]
pub struct PageTable(pub [u64; 512]);

/// Physical address of the kernel's top-level table (PML4).
static KERNEL_PML4: AtomicU64 = AtomicU64::new(0);

/// True for pages that are deliberately left unmapped.
fn is_guard(addr: u64) -> bool {
    addr == 0 // so a null pointer dereference faults
        || addr == BOOT_STACK_GUARD
        || process::is_stack_guard(addr)
}

/// Allocates a zeroed table that lives forever. The kernel's tables are on
/// the heap (identity-mapped, below 2 MiB), so their address is physical too.
fn new_table() -> &'static mut PageTable {
    Box::leak(Box::new(PageTable([0; 512])))
}

/// Builds the kernel's page tables and switches to them.
pub fn init() {
    // Page table for 0-2 MiB, in 4 KiB pages, minus the guard pages.
    let pt = new_table();
    for (i, entry) in pt.0.iter_mut().enumerate() {
        let addr = i as u64 * FRAME_SIZE;
        if !is_guard(addr) {
            *entry = addr | PRESENT | WRITABLE;
        }
    }
    // Page directory for 0-1 GiB: the table above, then 2 MiB pages.
    let pd = new_table();
    pd.0[0] = &*pt as *const PageTable as u64 | PRESENT | WRITABLE;
    for (i, entry) in pd.0.iter_mut().enumerate().skip(1) {
        *entry = (i as u64 * 0x20_0000) | PRESENT | WRITABLE | HUGE;
    }
    let pdpt = new_table();
    pdpt.0[0] = &*pd as *const PageTable as u64 | PRESENT | WRITABLE;
    let pml4 = new_table();
    pml4.0[0] = &*pdpt as *const PageTable as u64 | PRESENT | WRITABLE;

    let pml4_addr = &*pml4 as *const PageTable as u64;
    KERNEL_PML4.store(pml4_addr, Ordering::Relaxed);
    // SAFETY: the new tables map every address the kernel uses to the same
    // physical address as the bootloader's tables did (only the unused guard
    // pages are missing), so the code, stack and data stay where they are.
    unsafe { core::arch::asm!("mov cr3, {}", in(reg) pml4_addr, options(nostack)) }
}

/// Physical address of the kernel's PML4.
pub fn kernel_pml4() -> u64 {
    KERNEL_PML4.load(Ordering::Relaxed)
}

// ===== User address spaces =====
//
// Every user process has its own PML4. Entry 0 is copied from the kernel's,
// so the kernel (identity map, first 512 GiB) is present in every address
// space, but without the USER flag: ring 3 can't touch it. Entry 1, the
// 512 GiB starting at USER_BASE, belongs to the process alone.

/// Where user programs are loaded: the start of PML4 entry 1.
pub const USER_BASE: u64 = 0x80_0000_0000;
/// The end of user space (PML4 entry 1 covers 512 GiB).
pub const USER_END: u64 = 0x100_0000_0000;

/// The table an entry points to (all tables are identity-mapped).
fn table_at(entry: u64) -> &'static mut PageTable {
    let addr = entry & 0x000f_ffff_ffff_f000; // bits 12-51: the physical address
    // SAFETY: `entry` is a present entry of one of our tables, so it points
    // to a page table we allocated, which is identity-mapped.
    unsafe { &mut *(addr as *mut PageTable) }
}

/// Creates an empty user address space and returns its PML4's physical
/// address (the value for CR3).
pub fn new_user_space() -> Option<u64> {
    let pml4 = memory::alloc_frame()?;
    let kernel = table_at(kernel_pml4());
    table_at(pml4).0[0] = kernel.0[0];
    Some(pml4)
}

/// Maps the user page at `virt` to frame `phys` in address space `pml4`,
/// creating the tables in between. Fails if a frame for a table can't be
/// allocated.
pub fn map_user_page(pml4: u64, virt: u64, phys: u64, flags: u64) -> Option<()> {
    let indices = [(virt >> 39) & 511, (virt >> 30) & 511, (virt >> 21) & 511];
    let mut table = table_at(pml4);
    for index in indices {
        let entry = &mut table.0[index as usize];
        if *entry & PRESENT == 0 {
            *entry = memory::alloc_frame()? | PRESENT | WRITABLE | USER;
        }
        table = table_at(*entry);
    }
    table.0[((virt >> 12) & 511) as usize] = phys | flags | PRESENT | USER;
    Some(())
}

/// Allocates a zeroed frame and maps it as the writable user page at `virt`.
/// Returns the frame's address. Fails (leaking nothing) if out of memory.
pub fn map_new_user_page(pml4: u64, virt: u64) -> Option<u64> {
    let frame = memory::alloc_frame()?;
    if map_user_page(pml4, virt, frame, WRITABLE).is_none() {
        memory::free_frame(frame);
        return None;
    }
    Some(frame)
}

/// The physical address `virt` maps to in `pml4`, if it is a present user page.
pub fn translate(pml4: u64, virt: u64) -> Option<u64> {
    let indices = [
        (virt >> 39) & 511,
        (virt >> 30) & 511,
        (virt >> 21) & 511,
        (virt >> 12) & 511,
    ];
    let mut entry = pml4 | PRESENT | USER;
    for index in indices {
        entry = table_at(entry).0[index as usize];
        if entry & (PRESENT | USER) != PRESENT | USER || entry & HUGE != 0 {
            return None;
        }
    }
    Some((entry & 0x000f_ffff_ffff_f000) + (virt & 0xfff))
}

/// True if every byte of [addr, addr + len) is in mapped user pages of
/// `pml4`. System calls check pointers from user programs with this before
/// touching them.
pub fn is_user_range(pml4: u64, addr: u64, len: u64) -> bool {
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    if addr < USER_BASE || end > USER_END {
        return false;
    }
    let mut page = addr & !0xfff;
    while page < end {
        if translate(pml4, page).is_none() {
            return false;
        }
        page += FRAME_SIZE;
    }
    true
}

/// Frees a user address space: every user page, every table under PML4
/// entry 1.., and the PML4 itself. The shared kernel part (entry 0) is kept.
/// Must not be the active address space.
pub fn free_user_space(pml4: u64) {
    for &l4 in &table_at(pml4).0[1..256] {
        if l4 & PRESENT == 0 {
            continue;
        }
        for &l3 in &table_at(l4).0 {
            if l3 & PRESENT == 0 {
                continue;
            }
            for &l2 in &table_at(l3).0 {
                if l2 & PRESENT == 0 {
                    continue;
                }
                for &l1 in &table_at(l2).0 {
                    if l1 & PRESENT != 0 {
                        memory::free_frame(l1 & 0x000f_ffff_ffff_f000);
                    }
                }
                memory::free_frame(l2 & 0x000f_ffff_ffff_f000);
            }
            memory::free_frame(l3 & 0x000f_ffff_ffff_f000);
        }
        memory::free_frame(l4 & 0x000f_ffff_ffff_f000);
    }
    memory::free_frame(pml4);
}

/// Switches to address space `pml4` (0 = the kernel's), if it isn't active.
pub fn switch_to(pml4: u64) {
    let target = if pml4 == 0 { kernel_pml4() } else { pml4 };
    let current: u64;
    // SAFETY: reading CR3 has no side effects.
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) current, options(nomem, nostack)) }
    if current != target {
        // SAFETY: every address space maps the kernel identically (entry 0 is
        // shared), so the code and stack we're running on stay valid.
        unsafe { core::arch::asm!("mov cr3, {}", in(reg) target, options(nostack)) }
    }
}
