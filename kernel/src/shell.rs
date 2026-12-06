use crate::port::Port;
use crate::{heap, keyboard, timer, vga};
use alloc::string::String;
use alloc::vec::Vec;

const PROMPT: &str = "ferrite> ";
/// Longest line the shell accepts. Stops one held-down key from filling the heap.
const MAX_LINE: usize = 200;

/// Each command and what it does, for `help`.
const COMMANDS: [(&str, &str); 9] = [
    ("help", "list commands"),
    ("clear", "clear the screen"),
    ("echo TEXT", "print TEXT"),
    ("uptime", "time since boot"),
    ("ticks", "timer ticks since boot"),
    ("sleep MS", "wait MS milliseconds"),
    ("meminfo", "heap usage"),
    ("panic", "trigger a kernel panic"),
    ("reboot", "restart the machine"),
];

/// Prints to the screen and the serial port.
macro_rules! out {
    ($($arg:tt)*) => {{
        $crate::print!($($arg)*);
        $crate::serial_print!($($arg)*);
    }};
}

/// Runs the shell forever.
pub fn run() -> ! {
    let mut decoder = keyboard::Decoder::new();
    let mut line = String::new();
    out!("\nType 'help' for a list of commands.\n{}", PROMPT);
    loop {
        let Some(scancode) = keyboard::read_scancode() else {
            // SAFETY: `hlt` only pauses the CPU until the next interrupt (a key
            // press or the timer); it doesn't touch memory or registers.
            unsafe { core::arch::asm!("hlt") }
            continue;
        };
        let Some(byte) = decoder.decode(scancode) else {
            continue;
        };
        match byte {
            b'\n' => {
                out!("\n");
                execute(&line);
                line.clear();
                out!("{}", PROMPT);
            }
            0x08 => {
                // Only erase what the user typed, never the prompt.
                if line.pop().is_some() {
                    crate::print!("\x08");
                    crate::serial_print!("\x08 \x08");
                }
            }
            0x20..=0x7e if line.len() < MAX_LINE => {
                line.push(byte as char);
                out!("{}", byte as char);
            }
            _ => {}
        }
    }
}

/// Runs one command line.
fn execute(line: &str) {
    let mut words = line.split_whitespace();
    let Some(command) = words.next() else {
        return; // empty line
    };
    let args: Vec<&str> = words.collect();
    match command {
        "help" => {
            for (name, what) in COMMANDS {
                out!("  {:<12} {}\n", name, what);
            }
        }
        "clear" => vga::WRITER.lock().clear(),
        "echo" => out!("{}\n", args.join(" ")),
        "uptime" => {
            let ms = timer::uptime_ms();
            out!("up {}.{:02} s\n", ms / 1000, ms % 1000 / 10);
        }
        "ticks" => out!("{} ticks at {} Hz\n", timer::ticks(), timer::HZ),
        "sleep" => {
            if let Some(ms) = args.first().and_then(|s| s.parse::<u64>().ok()) {
                timer::sleep_ms(ms);
            } else {
                out!("usage: sleep MS\n");
            }
        }
        "meminfo" => out!(
            "heap: {} bytes used of {} KiB\n",
            heap::used(),
            heap::HEAP_SIZE / 1024
        ),
        "panic" => panic!("shell panic!"),
        "reboot" => reboot(),
        _ => out!("unknown command: {}. Type 'help'.\n", command),
    }
}

/// Resets the machine through the keyboard controller.
fn reboot() -> ! {
    // SAFETY: 0x64 is the 8042 keyboard controller's command port; 0xFE pulses
    // the CPU reset line. Nothing after it runs, so no state is left half-changed.
    unsafe { Port::new(0x64).write(0xfe) }
    loop {
        // SAFETY: only reached if the reset failed; `hlt` just pauses the CPU
        // and doesn't touch memory or registers.
        unsafe { core::arch::asm!("hlt") }
    }
}
