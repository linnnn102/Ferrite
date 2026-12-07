//! Finds the prime numbers below 1000 and prints them, 15 per line: real
//! computation in user mode.

#![no_std]
#![no_main]

use user::{entry, print, println, uptime_ms};

entry!(main);

const LIMIT: usize = 1000;

fn main() {
    let start = uptime_ms();
    // The sieve of Eratosthenes, in a stack array.
    let mut composite = [false; LIMIT];
    let mut count = 0;
    for n in 2..LIMIT {
        if composite[n] {
            continue;
        }
        print!("{:>4}", n);
        count += 1;
        if count % 15 == 0 {
            println!();
        }
        for multiple in (n * n..LIMIT).step_by(n) {
            composite[multiple] = true;
        }
    }
    println!(
        "\n{} primes below {} in {} ms",
        count,
        LIMIT,
        uptime_ms() - start
    );
}
