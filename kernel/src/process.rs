//! Processes and a preemptive round-robin scheduler.
//!
//! Every process has its own kernel stack. A process that isn't running is
//! paused inside an interrupt: its registers sit in an `InterruptFrame` on its
//! stack, and `saved_rsp` points at that frame. Switching processes means
//! returning a different frame pointer from the interrupt handler, so `iretq`
//! resumes a different process.
//!
//! User processes also have their own address space (`cr3`); the scheduler
//! switches CR3 and the TSS kernel stack along with the registers.
//!
//! Locking rule: `TABLE` is used by the timer interrupt, so everyone else
//! must hold it only with interrupts off (`interrupts::without_interrupts`).
//! Otherwise the timer could interrupt the holder and spin on the lock forever.

use crate::gdt::{
    self, KERNEL_CODE_SELECTOR, KERNEL_DATA_SELECTOR, USER_CODE_SELECTOR, USER_DATA_SELECTOR,
};
use crate::interrupts::{self, InterruptFrame};
use crate::memory::FRAME_SIZE;
use crate::paging::{self, USER_BASE};
use crate::spinlock::Spinlock;
use crate::{elf, timer};
use core::mem::size_of;

pub const MAX_PROCESSES: usize = 8;
/// Each kernel stack: 16 KiB usable plus a 4 KiB guard page at the bottom.
const STACK_SIZE: usize = 20 * 1024;

/// A user process's stack: 16 KiB ending here (16 MiB into user space).
const USER_STACK_TOP: u64 = USER_BASE + 0x100_0000;
const USER_STACK_PAGES: u64 = 4;

/// The vector `yield_now` uses to enter the scheduler.
pub const YIELD_VECTOR: u8 = 0x81;

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Ready,
    Sleeping { until: u64 },
}

/// Longest process name kept (longer names are cut).
const NAME_LEN: usize = 16;

/// A process name, stored inside the `Process` (no heap), so the table can
/// be copied and the name outlives the file it came from.
#[derive(Clone, Copy)]
pub struct Name {
    bytes: [u8; NAME_LEN],
    len: usize,
}

impl Name {
    /// `const` so the static process table can use it.
    pub const fn new(name: &str) -> Self {
        let src = name.as_bytes();
        let len = if src.len() < NAME_LEN {
            src.len()
        } else {
            NAME_LEN
        };
        let mut bytes = [0; NAME_LEN];
        let mut i = 0;
        while i < len {
            bytes[i] = src[i];
            i += 1;
        }
        Name { bytes, len }
    }

    pub fn as_str(&self) -> &str {
        let bytes = &self.bytes[..self.len];
        match core::str::from_utf8(bytes) {
            Ok(name) => name,
            // Cut in the middle of a character: drop the partial one.
            Err(e) => core::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or(""),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Process {
    pub pid: u32,
    pub name: Name,
    pub state: State,
    /// Timer ticks this process was running for.
    pub cpu_ticks: u64,
    /// Where its `InterruptFrame` is while it isn't running.
    saved_rsp: u64,
    /// Its address space (PML4 address), or 0 for kernel processes, which
    /// use the kernel's.
    pub cr3: u64,
    /// `kill` was called while it was inside a system call; it ends the next
    /// time it is interrupted in user mode.
    killed: bool,
}

struct Table {
    slots: [Option<Process>; MAX_PROCESSES],
    /// The slot of the running process.
    current: usize,
    /// The slot of the idle process (0 until `init`).
    idle: usize,
    next_pid: u32,
}

/// Slot 0 is the shell: the code kmain was already running when we booted.
/// It uses the boot stack, and its frame is saved by its first interrupt.
static TABLE: Spinlock<Table> = Spinlock::new(Table {
    slots: {
        let mut slots = [None; MAX_PROCESSES];
        slots[0] = Some(Process {
            pid: 1,
            name: Name::new("shell"),
            state: State::Ready,
            cpu_ticks: 0,
            saved_rsp: 0,
            cr3: 0,
            killed: false,
        });
        slots
    },
    current: 0,
    idle: 0,
    next_pid: 2,
});

/// One kernel stack. Page-aligned, so its lowest page can be unmapped.
#[repr(C, align(4096))]
struct Stack([u8; STACK_SIZE]);

/// Kernel stacks for slots 1.. (slot 0 uses the boot stack).
static mut STACKS: [Stack; MAX_PROCESSES] = [const { Stack([0; STACK_SIZE]) }; MAX_PROCESSES];

/// The address just past the end of slot `slot`'s stack (stacks grow down).
fn stack_top(slot: usize) -> u64 {
    &raw const STACKS as u64 + ((slot + 1) * STACK_SIZE) as u64
}

/// True if `addr` is the lowest page of a process stack. paging::init leaves
/// those unmapped, so a stack overflow faults instead of corrupting the
/// stack below it.
pub fn is_stack_guard(addr: u64) -> bool {
    let base = &raw const STACKS as u64;
    let end = base + (MAX_PROCESSES * STACK_SIZE) as u64;
    (base..end).contains(&addr) && (addr - base).is_multiple_of(STACK_SIZE as u64)
}

/// Starts the idle process: it runs only when no other process is ready
/// (for example, the shell waits for a program while that program sleeps),
/// and just halts until the next interrupt.
pub fn init() {
    let pid = spawn("idle", idle).expect("process table full at boot");
    interrupts::without_interrupts(|| {
        let mut table = TABLE.lock();
        table.idle = (1..MAX_PROCESSES)
            .find(|&s| table.slots[s].is_some_and(|p| p.pid == pid))
            .unwrap_or(0);
    });
}

extern "C" fn idle() {
    loop {
        // SAFETY: `hlt` only pauses the CPU until the next interrupt.
        unsafe { core::arch::asm!("hlt") }
    }
}

/// Adds a process whose first frame is `frame` (rsp is filled in when it's
/// a kernel process). Returns its PID, or `None` if the table is full.
fn add(name: &str, mut frame: InterruptFrame, cr3: u64) -> Option<u32> {
    interrupts::without_interrupts(|| {
        let mut table = TABLE.lock();
        let slot = (1..MAX_PROCESSES).find(|&i| table.slots[i].is_none())?;

        // Put the frame at the top of the slot's kernel stack, where an
        // interrupt would have saved it, so the first switch to this process
        // "returns" into its first instruction.
        let top = stack_top(slot);
        let frame_addr = top - size_of::<InterruptFrame>() as u64;
        if cr3 == 0 {
            frame.rsp = top - 8; // as if `call` had pushed a return address
        }
        // SAFETY: the slot is free, so nothing runs on its stack, and the frame
        // fits in its top 176 bytes. The address is 16-byte aligned.
        unsafe { (frame_addr as *mut InterruptFrame).write(frame) };

        let pid = table.next_pid;
        table.next_pid += 1;
        table.slots[slot] = Some(Process {
            pid,
            name: Name::new(name),
            state: State::Ready,
            cpu_ticks: 0,
            saved_rsp: frame_addr,
            cr3,
            killed: false,
        });
        Some(pid)
    })
}

/// Starts `entry` as a new kernel process. Returns its PID, or `None` if the
/// table is full.
pub fn spawn(name: &str, entry: extern "C" fn()) -> Option<u32> {
    let frame = InterruptFrame {
        rdi: entry as *const () as u64, // 1st argument of process_start
        rip: process_start as *const () as u64,
        cs: KERNEL_CODE_SELECTOR as u64,
        rflags: 0x202, // interrupts on (IF) + the always-1 bit
        ss: KERNEL_DATA_SELECTOR as u64,
        ..Default::default()
    };
    add(name, frame, 0)
}

/// Starts a user-mode process from the ELF executable `image`, in a new
/// address space with a 16 KiB stack. Returns its PID.
pub fn spawn_user(name: &str, image: &[u8]) -> Result<u32, &'static str> {
    let pml4 = paging::new_user_space().ok_or("out of memory")?;
    let entry = match load_user(pml4, image) {
        Ok(entry) => entry,
        Err(e) => {
            paging::free_user_space(pml4);
            return Err(e);
        }
    };
    let frame = InterruptFrame {
        rip: entry,
        cs: USER_CODE_SELECTOR as u64,
        rflags: 0x202,
        rsp: USER_STACK_TOP - 8, // as if `call` had pushed a return address
        ss: USER_DATA_SELECTOR as u64,
        ..Default::default()
    };
    add(name, frame, pml4).ok_or_else(|| {
        paging::free_user_space(pml4);
        "too many processes"
    })
}

/// Loads the program into `pml4` and maps an empty stack below
/// USER_STACK_TOP. Returns the program's entry point.
fn load_user(pml4: u64, image: &[u8]) -> Result<u64, &'static str> {
    let entry = elf::load(pml4, image)?;
    for i in 1..=USER_STACK_PAGES {
        paging::map_new_user_page(pml4, USER_STACK_TOP - i * FRAME_SIZE).ok_or("out of memory")?;
    }
    Ok(entry)
}

/// Where every new process starts: runs its code, then exits.
extern "C" fn process_start(entry: extern "C" fn()) -> ! {
    entry();
    exit();
}

/// Ends the current kernel process.
pub fn exit() -> ! {
    interrupts::disable();
    remove_current();
    // Our slot is free, so the scheduler will never pick us again.
    loop {
        yield_now();
    }
}

/// Removes the running process from the table and frees its address space.
/// Interrupts must be off.
fn remove_current() {
    let process = {
        let mut table = TABLE.lock();
        let current = table.current;
        table.slots[current].take()
    };
    if let Some(p) = process
        && p.cr3 != 0
    {
        paging::switch_to(0); // can't free the address space we're running in
        paging::free_user_space(p.cr3);
    }
}

/// Ends the running process from inside an interrupt handler (a system
/// call or a fault). Returns the frame of the process to run instead.
/// Interrupts must be off.
pub fn exit_current(rsp: u64) -> u64 {
    remove_current();
    schedule(rsp, false)
}

/// Puts the running process to sleep from inside an interrupt handler.
/// Returns the frame of the process to run instead. Interrupts must be off.
pub fn sleep_current(rsp: u64, ms: u64) -> u64 {
    let until = timer::ticks() + (ms * timer::HZ).div_ceil(1000) + 1;
    {
        let mut table = TABLE.lock();
        let current = table.current;
        if let Some(p) = &mut table.slots[current] {
            p.state = State::Sleeping { until };
        }
    }
    schedule(rsp, false)
}

/// True if the frame at `rsp` was saved while running in user mode (ring 3).
fn in_user_mode(rsp: u64) -> bool {
    // SAFETY: `rsp` is a saved frame: the one the interrupt handler got, or
    // a `saved_rsp` from the table.
    unsafe { (*(rsp as *const InterruptFrame)).cs & 3 == 3 }
}

/// Ends process `pid`. Fails for the shell and for unknown PIDs.
///
/// A user process paused inside a system call may be holding a kernel lock
/// (the screen, the heap), so it is only marked; the scheduler ends it once
/// it is back in user mode. Kernel processes end at once (a limitation:
/// one killed while holding a lock would leave the lock taken).
pub fn kill(pid: u32) -> bool {
    let removed = interrupts::without_interrupts(|| {
        let mut table = TABLE.lock();
        let current = table.current;
        let slot = (1..MAX_PROCESSES)
            .find(|&s| s != current && table.slots[s].is_some_and(|p| p.pid == pid))?;
        if slot == table.idle {
            return None;
        }
        let p = table.slots[slot].as_mut()?;
        if p.cr3 != 0 && !in_user_mode(p.saved_rsp) {
            p.killed = true;
            return Some(None);
        }
        Some(table.slots[slot].take())
    });
    match removed {
        Some(Some(p)) if p.cr3 != 0 => paging::free_user_space(p.cr3), // not active
        Some(_) => {}
        None => return false,
    }
    true
}

/// True while process `pid` exists.
pub fn is_alive(pid: u32) -> bool {
    interrupts::without_interrupts(|| TABLE.lock().slots.iter().flatten().any(|p| p.pid == pid))
}

/// Gives the CPU to the next process now instead of at the next tick.
pub fn yield_now() {
    // SAFETY: vector 0x81 is in the IDT and only runs the scheduler, which
    // saves and restores every register of this process.
    unsafe { core::arch::asm!("int 0x81") }
}

/// Lets other processes run for at least `ms` milliseconds.
pub fn sleep_ms(ms: u64) {
    let until = timer::ticks() + (ms * timer::HZ).div_ceil(1000) + 1;
    while timer::ticks() < until {
        interrupts::without_interrupts(|| {
            let mut table = TABLE.lock();
            let current = table.current;
            if let Some(p) = &mut table.slots[current] {
                p.state = State::Sleeping { until };
            }
        });
        yield_now();
        // If nothing else could run, the scheduler gave the CPU straight back.
        // Wait for the next tick instead of spinning.
        if timer::ticks() < until {
            // SAFETY: `hlt` only pauses the CPU until the next interrupt.
            unsafe { core::arch::asm!("hlt") }
        }
    }
}

/// A copy of every process, for `ps`. Copied so the caller can print it
/// without holding the lock.
pub fn list() -> [Option<Process>; MAX_PROCESSES] {
    interrupts::without_interrupts(|| TABLE.lock().slots)
}

/// The address space of the running process (0 = the kernel's).
pub fn current_cr3() -> u64 {
    interrupts::without_interrupts(|| {
        let table = TABLE.lock();
        table.slots[table.current].map_or(0, |p| p.cr3)
    })
}

/// The PID of the running process.
pub fn current_pid() -> u32 {
    interrupts::without_interrupts(|| {
        let table = TABLE.lock();
        table.slots[table.current].map_or(0, |p| p.pid)
    })
}

/// Picks the process to run next. Called from the interrupt handler (so
/// interrupts are off) with the interrupted process's frame pointer `rsp`;
/// returns the frame pointer of the process to resume.
pub fn schedule(rsp: u64, timer_tick: bool) -> u64 {
    let mut table = TABLE.lock();
    let now = timer::ticks();
    let current = table.current;
    if let Some(p) = &mut table.slots[current] {
        p.saved_rsp = rsp;
        if timer_tick {
            p.cpu_ticks += 1;
        }
        // Killed while in a system call, and now safely back in user mode.
        if p.killed && in_user_mode(rsp) {
            let cr3 = p.cr3;
            table.slots[current] = None;
            paging::switch_to(0);
            paging::free_user_space(cr3);
        }
    }
    // Round robin: try the slots after the current one, ending with itself.
    // The idle process only runs when nobody else can.
    let idle = table.idle;
    let candidates = (1..=MAX_PROCESSES).map(|i| (current + i) % MAX_PROCESSES);
    for slot in candidates.filter(|&s| s != idle || idle == 0).chain([idle]) {
        let Some(p) = &mut table.slots[slot] else {
            continue;
        };
        if let State::Sleeping { until } = p.state
            && now >= until
        {
            p.state = State::Ready;
        }
        if p.state == State::Ready {
            let (next, cr3) = (p.saved_rsp, p.cr3);
            table.current = slot;
            paging::switch_to(cr3);
            // Where the CPU puts the frame if this process is interrupted in
            // user mode. (Kernel processes are interrupted on their own stack.)
            gdt::set_kernel_stack(stack_top(slot));
            return next;
        }
    }
    // Only reached before `init` started the idle process.
    rsp
}
