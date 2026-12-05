use crate::pic;
use crate::port::Port;
use core::sync::atomic::{AtomicU64, Ordering};

/// Timer interrupts per second.
pub const HZ: u64 = 100;

/// The PIT's input clock in Hz.
const PIT_BASE_FREQUENCY: u64 = 1_193_182;

/// The PIT divisor for HZ. Computed and checked at compile time.
const DIVISOR: u16 = {
    let d = PIT_BASE_FREQUENCY / HZ;
    assert!(d >= 1 && d <= 0xffff, "HZ is out of the PIT's range");
    d as u16
};

const PIT_CHANNEL0: Port = Port::new(0x40);
const PIT_COMMAND: Port = Port::new(0x43);

/// Timer ticks since `init`. Written by the IRQ0 handler, read by everyone else.
static TICKS: AtomicU64 = AtomicU64::new(0);

/// Sets the PIT to HZ ticks per second and unmasks IRQ0.
/// Call before `interrupts::enable()`, so the first tick already uses HZ.
pub fn init() {
    // SAFETY: 0x43/0x40 are the PIT's command and channel 0 ports. 0x36 selects
    // channel 0, low byte then high byte, mode 3; the two writes load the divisor.
    // This only changes how often IRQ0 fires; it doesn't touch memory.
    unsafe {
        PIT_COMMAND.write(0x36);
        PIT_CHANNEL0.write((DIVISOR & 0xff) as u8);
        PIT_CHANNEL0.write((DIVISOR >> 8) as u8);
    }
    pic::unmask(0);
}

/// Counts one tick. Called by the IRQ0 handler only.
pub fn tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

/// Timer ticks since `init`.
#[allow(dead_code)] // used by the shell (Phase 6)
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Milliseconds since `init`.
#[allow(dead_code)] // used by the shell (Phase 6)
pub fn uptime_ms() -> u64 {
    ticks() * 1000 / HZ
}

/// Waits at least `ms` milliseconds.
///
/// Interrupts must be enabled, or this never returns. Never call it from an
/// interrupt handler (handlers run with interrupts off).
#[allow(dead_code)] // used by the shell (Phase 6)
pub fn sleep_ms(ms: u64) {
    // Round up to whole ticks, plus one because we start partway through a tick.
    let end = ticks() + (ms * HZ).div_ceil(1000) + 1;
    while ticks() < end {
        // SAFETY: `hlt` only pauses the CPU until the next interrupt (the timer
        // wakes it at least every 1/HZ s); it doesn't touch memory or registers.
        unsafe { core::arch::asm!("hlt") }
    }
}
