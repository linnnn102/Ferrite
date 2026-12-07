//! Greets three times, half a second apart.

#![no_std]
#![no_main]

use user::{entry, getpid, println, sleep_ms};

entry!(main);

fn main() {
    for i in 1..=3 {
        println!(
            "Hello from a Rust program on disk! PID {}, line {} of 3",
            getpid(),
            i
        );
        sleep_ms(500);
    }
}
