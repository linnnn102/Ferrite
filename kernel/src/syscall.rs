//! System calls: how user programs ask the kernel for services.
//!
//! A program puts the call number in `rax` and up to two arguments in `rdi`
//! and `rsi`, then runs `int 0x80`. The result comes back in `rax`
//! (u64::MAX = error). The gate is a trap gate, so interrupts stay on while
//! a call runs; calls that switch processes turn them off first.

use crate::interrupts::{self, InterruptFrame};
use crate::{paging, print, process, serial_print, timer};

pub const SYSCALL_VECTOR: u8 = 0x80;

const EXIT: u64 = 0; // exit(code) -> never returns
const WRITE: u64 = 1; // write(buf, len) -> len
const YIELD: u64 = 2; // yield() -> 0
const SLEEP: u64 = 3; // sleep(ms) -> 0
const GETPID: u64 = 4; // getpid() -> pid
const UPTIME: u64 = 5; // uptime() -> milliseconds since boot

/// Longest single write.
const MAX_WRITE: u64 = 4096;

/// Runs the system call described by `frame` and returns the frame to
/// resume (another process's, if the call blocked or exited).
pub fn dispatch(frame: &mut InterruptFrame) -> u64 {
    let rsp = frame as *mut InterruptFrame as u64;
    let (arg1, arg2) = (frame.rdi, frame.rsi);
    let result = match frame.rax {
        EXIT => {
            interrupts::disable();
            return process::exit_current(rsp);
        }
        YIELD => {
            frame.rax = 0;
            interrupts::disable();
            return process::schedule(rsp, false);
        }
        SLEEP => {
            frame.rax = 0;
            interrupts::disable();
            return process::sleep_current(rsp, arg1);
        }
        WRITE => write(arg1, arg2),
        GETPID => process::current_pid() as u64,
        UPTIME => timer::uptime_ms(),
        _ => u64::MAX,
    };
    frame.rax = result;
    rsp
}

/// Prints `len` bytes of text from the user's address `buf`.
fn write(buf: u64, len: u64) -> u64 {
    // Never trust a pointer from user mode: it must lie in the process's own
    // mapped user pages, or the kernel could be tricked into reading itself.
    if len > MAX_WRITE || !paging::is_user_range(process::current_cr3(), buf, len) {
        return u64::MAX;
    }
    // SAFETY: the whole range is mapped user memory of the running process,
    // whose address space is active.
    let bytes = unsafe { core::slice::from_raw_parts(buf as *const u8, len as usize) };
    let Ok(text) = core::str::from_utf8(bytes) else {
        return u64::MAX;
    };
    print!("{}", text);
    serial_print!("{}", text);
    len
}

/// Handles a CPU exception caused by a user program: the program is ended,
/// and the kernel carries on. Returns the frame of the process to run next.
pub fn user_fault(frame: &mut InterruptFrame, name: &str) -> u64 {
    let rsp = frame as *mut InterruptFrame as u64;
    // Printing takes the screen lock, which a preempted process may hold, so
    // let interrupts in while we print.
    interrupts::enable();
    let pid = process::current_pid();
    crate::println!("[PID {}] killed: {} at {:#x}", pid, name, frame.rip);
    crate::serial_println!("[PID {}] killed: {} at {:#x}", pid, name, frame.rip);
    interrupts::disable();
    process::exit_current(rsp)
}
