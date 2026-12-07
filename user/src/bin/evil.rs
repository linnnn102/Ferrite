//! Misbehaves on purpose, to show the kernel protecting itself.

#![no_std]
#![no_main]

use user::{entry, println, raw_syscall};

entry!(main);

/// The kernel's first instruction.
const KERNEL: u64 = 0x10000;

fn main() {
    // 1. Ask the kernel to print its own memory: the write system call
    //    checks the pointer and refuses.
    let result = raw_syscall(1, KERNEL, 16);
    println!(
        "evil: write(kernel memory) returned {:#x} (refused)",
        result
    );

    // 2. Read kernel memory directly: the page isn't a user page, so the CPU
    //    raises a page fault and the kernel ends this program.
    println!("evil: reading kernel memory at {:#x}...", KERNEL);
    // SAFETY: none: this is the bad access the program exists to make.
    let value = unsafe { core::ptr::read_volatile(KERNEL as *const u64) };
    println!("evil: read {:#x}. The kernel is not protected!", value);
}
