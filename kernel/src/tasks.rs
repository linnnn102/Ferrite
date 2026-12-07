//! Built-in programs the shell can start as processes with `spawn`.
//! They are `extern "C"` because process_start receives them in a register.

use crate::{println, process, serial_println, timer, vga};
use alloc::format;

/// Each program's name and code.
pub const PROGRAMS: [(&str, extern "C" fn()); 3] =
    [("clock", clock), ("counter", counter), ("hello", hello)];

/// Shows the uptime in the top-right corner, 10 times a second.
extern "C" fn clock() {
    loop {
        let ms = timer::uptime_ms();
        let text = format!(" up {:>4}.{} s ", ms / 1000, ms % 1000 / 100);
        vga::write_at(
            0,
            80 - text.len(),
            &text,
            vga::Color::Black,
            vga::Color::Cyan, // a light background (8-15) would blink
        );
        process::sleep_ms(100);
    }
}

/// Counts forever without ever giving up the CPU. Only the timer
/// interrupt (preemption) lets the other processes run.
extern "C" fn counter() {
    let mut n: u64 = 0;
    loop {
        n = core::hint::black_box(n.wrapping_add(1));
    }
}

/// Says hello three times, half a second apart, then exits.
extern "C" fn hello() {
    let pid = process::current_pid();
    for i in 1..=3 {
        println!("[PID {}] hello {}/3", pid, i);
        serial_println!("[PID {}] hello {}/3", pid, i);
        process::sleep_ms(500);
    }
}
