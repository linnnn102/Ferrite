//! Spins forever without system calls. Only the timer interrupt can take the
//! CPU back from it: preemption works for user programs too. Stop it with
//! `kill`.

#![no_std]
#![no_main]

use user::entry;

entry!(main);

fn main() {
    loop {
        core::hint::spin_loop();
    }
}
