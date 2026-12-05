use crate::pic;
use crate::port::Port;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// The PS/2 controller's data port: the last scancode.
const DATA: Port = Port::new(0x60);

const BUF_SIZE: usize = 128;
/// Scancodes from the IRQ1 handler, waiting for `read_scancode`.
static BUF: [AtomicU8; BUF_SIZE] = [const { AtomicU8::new(0) }; BUF_SIZE];
/// Next slot the handler writes. Only the handler changes it.
static HEAD: AtomicUsize = AtomicUsize::new(0);
/// Next slot `read_scancode` reads. Only it changes it.
static TAIL: AtomicUsize = AtomicUsize::new(0);

/// Unmasks IRQ1.
pub fn init() {
    pic::unmask(1);
}

/// IRQ1 handler: reads the scancode and queues it. Drops it if the buffer is full.
pub fn handle_interrupt() {
    // SAFETY: reading 0x60 takes the pending scancode out of the PS/2 controller,
    // which is what this handler is for; it doesn't touch memory. It must be read
    // even if the buffer is full, or the controller never raises IRQ1 again.
    let scancode = unsafe { DATA.read() };
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % BUF_SIZE;
    if next == TAIL.load(Ordering::Acquire) {
        return;
    }
    BUF[head].store(scancode, Ordering::Relaxed);
    HEAD.store(next, Ordering::Release);
}

/// Takes the oldest scancode, or None if there is none.
pub fn read_scancode() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    let scancode = BUF[tail].load(Ordering::Relaxed);
    TAIL.store((tail + 1) % BUF_SIZE, Ordering::Release);
    Some(scancode)
}

const LSHIFT: u8 = 0x2a;
const RSHIFT: u8 = 0x36;
const CAPS: u8 = 0x3a;
const RELEASED: u8 = 0x80;

#[rustfmt::skip]
const NORMAL: [u8; 58] = [
    0, 0x1b, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', b'-', b'=', 0x08,
    b'\t', b'q', b'w', b'e', b'r', b't', b'y', b'u', b'i', b'o', b'p', b'[', b']', b'\n',
    0, b'a', b's', b'd', b'f', b'g', b'h', b'j', b'k', b'l', b';', b'\'', b'`',
    0, b'\\', b'z', b'x', b'c', b'v', b'b', b'n', b'm', b',', b'.', b'/', 0,
    b'*', 0, b' ',
];

#[rustfmt::skip]
const SHIFTED: [u8; 58] = [
    0, 0x1b, b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')', b'_', b'+', 0x08,
    b'\t', b'Q', b'W', b'E', b'R', b'T', b'Y', b'U', b'I', b'O', b'P', b'{', b'}', b'\n',
    0, b'A', b'S', b'D', b'F', b'G', b'H', b'J', b'K', b'L', b':', b'"', b'~',
    0, b'|', b'Z', b'X', b'C', b'V', b'B', b'N', b'M', b'<', b'>', b'?', 0,
    b'*', 0, b' ',
];

/// Turns scancodes into ASCII bytes, tracking Shift and Caps Lock.
pub struct Decoder {
    shift: bool,
    caps_lock: bool,
}

impl Decoder {
    pub const fn new() -> Self {
        Self {
            shift: false,
            caps_lock: false,
        }
    }

    /// Feeds one scancode; returns the byte it types, if any.
    pub fn decode(&mut self, scancode: u8) -> Option<u8> {
        match scancode {
            LSHIFT | RSHIFT => self.shift = true,
            s if s == LSHIFT | RELEASED || s == RSHIFT | RELEASED => self.shift = false,
            CAPS => self.caps_lock = !self.caps_lock,
            s if s & RELEASED == 0 => {
                let normal = *NORMAL.get(s as usize)?;
                // Caps Lock flips Shift, but only for letters.
                let shifted = self.shift ^ (self.caps_lock && normal.is_ascii_lowercase());
                let byte = if shifted { SHIFTED[s as usize] } else { normal };
                return if byte == 0 { None } else { Some(byte) };
            }
            _ => {} // any other release: ignore
        }
        None
    }
}
