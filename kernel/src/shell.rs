use crate::fs::{FileSystem, FsError, Node};
use crate::port::Port;
use crate::{heap, interrupts, keyboard, timer, vga};
use alloc::string::String;
use alloc::vec::Vec;

/// Longest line the shell accepts. Stops one held-down key from filling the heap.
const MAX_LINE: usize = 200;

/// Each command (with its arguments) and what it does, for `help` and usage errors.
const COMMANDS: [(&str, &str); 18] = [
    ("help", "list commands"),
    ("ls [DIR]", "list a directory"),
    ("cd [DIR]", "change directory"),
    ("pwd", "print the current directory"),
    ("mkdir DIR", "create a directory"),
    ("touch FILE", "create an empty file"),
    ("write FILE TEXT", "write TEXT into FILE"),
    ("cat FILE", "print a file"),
    ("mv FROM TO", "move or rename"),
    ("rm PATH", "delete a file or empty directory"),
    ("echo TEXT", "print TEXT"),
    ("clear", "clear the screen"),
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
    let mut fs = FileSystem::new();
    // A file to find on first boot. Can't fail: the root exists and is empty.
    let _ = fs.write("/readme.txt", "Welcome to Ferrite!");
    out!("\nType 'help' for a list of commands.\n");
    prompt(&fs);
    loop {
        // Check the buffer with interrupts off, so a key can't arrive between
        // the check and the `hlt` and sit unread until the next interrupt.
        interrupts::disable();
        let Some(scancode) = keyboard::read_scancode() else {
            interrupts::enable_and_hlt();
            continue;
        };
        interrupts::enable();
        let Some(byte) = decoder.decode(scancode) else {
            continue;
        };
        match byte {
            b'\n' => {
                out!("\n");
                execute(&line, &mut fs);
                line.clear();
                prompt(&fs);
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

/// Prints the prompt, e.g. "ferrite:/docs> ".
fn prompt(fs: &FileSystem) {
    out!("ferrite:{}> ", fs.cwd());
}

/// Runs one command line.
fn execute(line: &str, fs: &mut FileSystem) {
    let mut words = line.split_whitespace();
    let Some(command) = words.next() else {
        return; // empty line
    };
    let args: Vec<&str> = words.collect();
    match (command, args.as_slice()) {
        ("help", []) => {
            for (usage, what) in COMMANDS {
                out!("  {:<16} {}\n", usage, what);
            }
        }
        ("ls", []) => list(fs, "."),
        ("ls", [dir]) => list(fs, dir),
        ("cd", []) => report(fs.cd("/")),
        ("cd", [dir]) => report(fs.cd(dir)),
        ("pwd", []) => out!("{}\n", fs.cwd()),
        ("mkdir", [dir]) => report(fs.mkdir(dir)),
        ("touch", [file]) => report(fs.touch(file)),
        ("write", [file, text @ ..]) if !text.is_empty() => report(fs.write(file, &text.join(" "))),
        ("cat", [file]) => match fs.read(file) {
            Ok(text) => out!("{}\n", text),
            Err(e) => out!("error: {}\n", e),
        },
        ("mv", [from, to]) => report(fs.rename(from, to)),
        ("rm", [path]) => report(fs.remove(path)),
        ("echo", words) => out!("{}\n", words.join(" ")),
        ("clear", []) => vga::WRITER.lock().clear(),
        ("uptime", []) => {
            let ms = timer::uptime_ms();
            out!("up {}.{:02} s\n", ms / 1000, ms % 1000 / 10);
        }
        ("ticks", []) => out!("{} ticks at {} Hz\n", timer::ticks(), timer::HZ),
        ("sleep", [ms]) => match ms.parse::<u64>() {
            Ok(ms) => timer::sleep_ms(ms),
            Err(_) => out!("usage: sleep MS\n"),
        },
        ("meminfo", []) => out!(
            "heap: {} bytes used of {} KiB\n",
            heap::used(),
            heap::HEAP_SIZE / 1024
        ),
        ("panic", []) => panic!("shell panic!"),
        ("reboot", []) => reboot(),
        // A known command with the wrong arguments: show its usage from the table.
        _ => match COMMANDS
            .iter()
            .find(|(usage, _)| usage.split(' ').next() == Some(command))
        {
            Some((usage, _)) => out!("usage: {}\n", usage),
            None => out!("unknown command: {}. Type 'help'.\n", command),
        },
    }
}

/// Prints a directory listing: directories end in '/', files show their size.
fn list(fs: &FileSystem, dir: &str) {
    match fs.list(dir) {
        Ok(entries) => {
            for (name, node) in entries {
                match node {
                    Node::Dir => out!("  {}/\n", name),
                    Node::File(text) => out!("  {:<20} {} bytes\n", name, text.len()),
                }
            }
        }
        Err(e) => out!("error: {}\n", e),
    }
}

/// Prints the error, if any. Success prints nothing, like Unix commands.
fn report(result: Result<(), FsError>) {
    if let Err(e) = result {
        out!("error: {}\n", e);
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
