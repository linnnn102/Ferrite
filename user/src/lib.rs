//! The Ferrite user library: system calls, `print!`/`println!`, and the
//! program entry point. Every user program links with it.

#![no_std]

use core::arch::asm;
use core::fmt::{self, Write};

const EXIT: u64 = 0;
const WRITE: u64 = 1;
const YIELD: u64 = 2;
const SLEEP: u64 = 3;
const GETPID: u64 = 4;
const UPTIME: u64 = 5;

/// Asks the kernel for service `number` with two arguments.
fn syscall(number: u64, arg1: u64, arg2: u64) -> u64 {
    let result;
    // SAFETY: `int 0x80` enters the kernel, which reads rax/rdi/rsi, puts the
    // result in rax and preserves every other register.
    unsafe {
        asm!("int 0x80", inlateout("rax") number => result,
             in("rdi") arg1, in("rsi") arg2, options(nostack));
    }
    result
}

/// Ends this program.
pub fn exit(code: u64) -> ! {
    syscall(EXIT, code, 0);
    unreachable!("the kernel never returns from exit");
}

/// Prints `text`. Returns false if the kernel refused it.
pub fn write(text: &str) -> bool {
    syscall(WRITE, text.as_ptr() as u64, text.len() as u64) != u64::MAX
}

/// Lets other processes run.
pub fn yield_now() {
    syscall(YIELD, 0, 0);
}

/// Sleeps for at least `ms` milliseconds.
pub fn sleep_ms(ms: u64) {
    syscall(SLEEP, ms, 0);
}

/// This process's ID.
pub fn getpid() -> u64 {
    syscall(GETPID, 0, 0)
}

/// Milliseconds since the machine booted.
pub fn uptime_ms() -> u64 {
    syscall(UPTIME, 0, 0)
}

/// Raw system call, for programs that test the kernel's checks.
pub fn raw_syscall(number: u64, arg1: u64, arg2: u64) -> u64 {
    syscall(number, arg1, arg2)
}

/// The screen, as a `fmt::Write` target for `print!`.
pub struct Stdout;

impl Write for Stdout {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if write(s) { Ok(()) } else { Err(fmt::Error) }
    }
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    let _ = Stdout.write_fmt(args);
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => { $crate::_print(format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => { $crate::print!("{}\n", format_args!($($arg)*)) };
}

/// Defines the program's entry point, `_start`: it runs `main`, then exits.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn _start() -> ! {
            $main();
            $crate::exit(0)
        }
    };
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("panic: {}", info.message());
    exit(1)
}
