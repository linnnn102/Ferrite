use crate::ata;
use crate::fs::{FileSystem, FsError, Node};
use crate::port::Port;
use crate::{heap, interrupts, keyboard, memory, process, tasks, timer, vga};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

/// Longest line the shell accepts. Stops one held-down key from filling the heap.
const MAX_LINE: usize = 200;

/// Each command (with its arguments) and what it does, for `help` and usage errors.
/// Descriptions stay short (20 chars): `help` shows two per 80-column line.
const COMMANDS: [(&str, &str); 25] = [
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
    ("run PROGRAM [&]", "run /bin/PROGRAM"),
    ("echo TEXT", "print TEXT"),
    ("clear", "clear the screen"),
    ("uptime", "time since boot"),
    ("ticks", "timer ticks"),
    ("sleep MS", "wait MS milliseconds"),
    ("meminfo", "memory usage"),
    ("memmap", "BIOS memory map"),
    ("diskinfo", "data disk info"),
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
    let mut fs = open_file_system();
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
        ("mkdir", [dir]) => changed(fs.mkdir(dir), fs),
        ("touch", [file]) => changed(fs.touch(file), fs),
        ("write", [file, text @ ..]) if !text.is_empty() => {
            changed(fs.write(file, &text.join(" ")), fs)
        }
        ("cat", [file]) => match fs.read(file) {
            Ok(bytes) => match core::str::from_utf8(bytes) {
                Ok(text) => out!("{}\n", text),
                Err(_) => out!("{}: binary file ({} bytes)\n", file, bytes.len()),
            },
            Err(e) => out!("error: {}\n", e),
        },
        ("mv", [from, to]) => changed(fs.rename(from, to), fs),
        ("rm", [path]) => changed(fs.remove(path), fs),
        ("ps", []) => ps(),
        ("spawn", [name]) => match tasks::PROGRAMS.iter().find(|(n, _)| n == name) {
            Some(&(name, entry)) => match process::spawn(name, entry) {
                Some(pid) => out!("started {} as PID {}\n", name, pid),
                None => out!("error: too many processes\n"),
            },
            None => out!("unknown program: {}. Try: clock, counter, hello\n", name),
        },
        ("run", [program]) => run_program(fs, program, false),
        ("run", [program, "&"]) => run_program(fs, program, true),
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
        ("diskinfo", []) => diskinfo(fs),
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
                    Node::File(data) => out!("  {:<20} {} bytes\n", name, data.len()),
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

/// Starts the program in file /bin/PROGRAM (or at PROGRAM, if it is a path
/// with a '/'). Unless `background`, waits until it ends, like a shell
/// running a command in the foreground.
fn run_program(fs: &FileSystem, program: &str, background: bool) {
    let path = if program.contains('/') {
        String::from(program)
    } else {
        format!("/bin/{}", program)
    };
    let image = match fs.read(&path) {
        Ok(image) => image,
        Err(e) => {
            out!("{}: {}\n", path, e);
            return;
        }
    };
    let name = program.rsplit('/').next().unwrap_or(program);
    match process::spawn_user(name, image) {
        Ok(pid) if background => out!("started {} as PID {}\n", name, pid),
        Ok(pid) => {
            while process::is_alive(pid) {
                process::sleep_ms(20);
            }
        }
        Err(e) => out!("{}: {}\n", path, e),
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
            p.name.as_str()
        );
    }
}

/// True once the file system was loaded from (or created on) the data disk,
/// so changes should be saved there.
static ON_DISK: AtomicBool = AtomicBool::new(false);

/// Loads the file system from the data disk, or starts a new one.
fn open_file_system() -> FileSystem {
    match FileSystem::load() {
        Ok(Some(fs)) => {
            ON_DISK.store(true, Ordering::Relaxed);
            out!(
                "Loaded the file system from disk ({} bytes).\n",
                fs.stored_size()
            );
            fs
        }
        Ok(None) => {
            ON_DISK.store(true, Ordering::Relaxed);
            out!("Empty data disk: created a new file system.\n");
            let mut fs = FileSystem::new();
            changed(fs.write("/readme.txt", "Welcome to Ferrite!"), &fs);
            fs
        }
        Err(e) => {
            out!("No data disk ({}): files will not be saved.\n", e);
            let mut fs = FileSystem::new();
            let _ = fs.write("/readme.txt", "Welcome to Ferrite!");
            fs
        }
    }
}

/// Reports a file system change: prints the error, or saves the file system
/// to disk after a successful change.
fn changed(result: Result<(), FsError>, fs: &FileSystem) {
    match result {
        Err(e) => out!("error: {}\n", e),
        Ok(()) if ON_DISK.load(Ordering::Relaxed) => {
            if let Err(e) = fs.save() {
                out!("warning: not saved to disk: {}\n", e);
            }
        }
        Ok(()) => {}
    }
}

/// Prints the data disk's model and size, and how much the file system uses.
fn diskinfo(fs: &FileSystem) {
    match ata::identify() {
        Ok(info) => {
            let model = core::str::from_utf8(&info.model).unwrap_or("?").trim();
            out!("disk:  {} ({} KiB)\n", model, info.sectors / 2);
            out!("files: {} bytes stored\n", fs.stored_size());
        }
        Err(e) => out!("no data disk: {}\n", e),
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
