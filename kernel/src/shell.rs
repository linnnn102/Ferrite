use crate::fs::{FileSystem, FsError, Node};
use crate::port::Port;
use crate::{heap, interrupts, keyboard, memory, process, tasks, timer, userprog, vga};
use alloc::string::String;
use alloc::vec::Vec;

/// Longest line the shell accepts. Stops one held-down key from filling the heap.
const MAX_LINE: usize = 200;

/// Each command (with its arguments) and what it does, for `help` and usage errors.
/// Descriptions stay short (20 chars): `help` shows two per 80-column line.
const COMMANDS: [(&str, &str); 24] = [
    ("help", "list commands"),
    ("ls [DIR]", "list a directory"),
    ("cd [DIR]", "change directory"),
    ("pwd", "current directory"),
    ("mkdir DIR", "create a directory"),
    ("touch FILE", "create an empty file"),
    ("write FILE TEXT", "write TEXT to FILE"),
    ("cat FILE", "print a file"),
    ("mv FROM TO", "move or rename"),
    ("rm PATH", "delete a file or dir"),
    ("ps", "list processes"),
    ("spawn PROGRAM", "clock|counter|hello"),
    ("kill PID", "stop a process"),
    ("run PROGRAM [&]", "hello|evil|loop"),
    ("echo TEXT", "print TEXT"),
    ("clear", "clear the screen"),
    ("uptime", "time since boot"),
    ("ticks", "timer ticks"),
    ("sleep MS", "wait MS milliseconds"),
    ("meminfo", "memory usage"),
    ("memmap", "BIOS memory map"),
    ("crash null|stack", "test fault handling"),
    ("panic", "kernel panic"),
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
            for pair in COMMANDS.chunks(2) {
                for (usage, what) in pair {
                    out!("  {:<16} {:<20}", usage, what);
                }
                out!("\n");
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
        ("ps", []) => ps(),
        ("spawn", [name]) => match tasks::PROGRAMS.iter().find(|(n, _)| n == name) {
            Some(&(name, entry)) => match process::spawn(name, entry) {
                Some(pid) => out!("started {} as PID {}\n", name, pid),
                None => out!("error: too many processes\n"),
            },
            None => out!("unknown program: {}. Try: clock, counter, hello\n", name),
        },
        ("run", [name]) => run_program(name, false),
        ("run", [name, "&"]) => run_program(name, true),
        ("kill", [pid]) => match pid.parse::<u32>() {
            Ok(pid) if process::kill(pid) => {}
            _ => out!("error: no such process (or it's the shell/idle)\n"),
        },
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
        ("meminfo", []) => meminfo(),
        ("memmap", []) => {
            for e in memory::memory_map() {
                let (base, length) = (e.base, e.length); // copy out of the packed struct
                out!(
                    "  {:#012x} - {:#012x}  {:>8} KiB  {}\n",
                    base,
                    base + length - 1,
                    length / 1024,
                    e.kind_name()
                );
            }
        }
        ("crash", ["null"]) => {
            // SAFETY: deliberately not safe: page 0 is unmapped, so this
            // read page-faults, which is what the command demonstrates.
            unsafe { core::arch::asm!("mov rax, [0]", out("rax") _, options(nostack)) }
        }
        ("crash", ["stack"]) => {
            out!("recursing until the stack hits its guard page...\n");
            recurse(0);
        }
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

/// Prints heap and physical memory usage.
fn meminfo() {
    let (free, total) = memory::frame_stats();
    out!(
        "heap:   {} bytes used of {} KiB\n",
        heap::used(),
        heap::HEAP_SIZE / 1024
    );
    out!(
        "frames: {} used, {} free of {} ({} MiB free)\n",
        total - free,
        free,
        total,
        free * 4 / 1024
    );
}

/// Uses 512 bytes of stack per call, forever, to overflow the stack.
fn recurse(depth: u64) -> u64 {
    let buffer = core::hint::black_box([depth; 64]);
    if depth == u64::MAX {
        return 0;
    }
    recurse(depth + 1) + buffer[0]
}

/// Starts user program `name`. Unless `background`, waits until it ends,
/// like a shell running a command in the foreground.
fn run_program(name: &str, background: bool) {
    let Some((name, code)) = userprog::find(name) else {
        out!("unknown program: {}. Try: hello, evil, loop\n", name);
        return;
    };
    match process::spawn_user(name, code) {
        Ok(pid) if background => out!("started {} as PID {}\n", name, pid),
        Ok(pid) => {
            while process::is_alive(pid) {
                process::sleep_ms(20);
            }
        }
        Err(e) => out!("error: {}\n", e),
    }
}

/// Prints the process table.
fn ps() {
    let me = process::current_pid();
    out!("  PID  STATE     MODE    CPU(ticks)  NAME\n");
    for p in process::list().into_iter().flatten() {
        let state = match p.state {
            _ if p.pid == me => "running",
            process::State::Ready => "ready",
            process::State::Sleeping { .. } => "sleeping",
        };
        out!(
            "  {:>3}  {:<8}  {:<6}  {:>10}  {}\n",
            p.pid,
            state,
            if p.cr3 == 0 { "kernel" } else { "user" },
            p.cpu_ticks,
            p.name
        );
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
