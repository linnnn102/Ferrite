#![no_std]
#![no_main]

extern crate alloc;

mod gdt;
mod heap;
mod idt;
mod interrupts;
mod keyboard;
mod pic;
mod port;
mod serial;
mod spinlock;
mod timer;
mod vga;

use core::panic::PanicInfo;

// The kernel's first instruction. Zeroes .bss, then jumps to kmain.
core::arch::global_asm!(
    ".section .text.entry, \"ax\"",
    ".global _start",
    "_start:",
    "    cld",
    "    lea rdi, [rip + __bss_start]",
    "    lea rcx, [rip + __bss_end]",
    "    sub rcx, rdi",
    "    xor eax, eax",
    "    rep stosb",
    "    jmp kmain",
);

#[unsafe(no_mangle)]
pub extern "C" fn kmain() -> ! {
    *vga::WRITER.lock() = vga::Writer::at_cursor(vga::Color::White, vga::Color::Black);
    serial::SERIAL.lock().init();
    let (row, col) = vga::get_cursor();
    println!("Ferrite kernel v0.1");
    println!("Kernel output starts at row {}, col {}", row, col);
    serial_println!("Ferrite: serial port ready");
    ok("VGA text driver");
    ok("Serial port (COM1)");
    ok("Hardware cursor");
    gdt::init();
    ok("GDT and TSS");
    interrupts::init();
    ok("CPU exception handlers");
    pic::init();
    ok("PIC remapped");
    timer::init();
    ok("PIT timer (100 Hz)");
    keyboard::init();
    ok("Keyboard driver");
    interrupts::enable();
    ok("Hardware interrupts");

    let mut decoder = keyboard::Decoder::new();
    loop {
        match keyboard::read_scancode() {
            Some(scancode) => {
                if let Some(byte) = decoder.decode(scancode) {
                    // write_bytes also moves the blinking cursor.
                    vga::WRITER.lock().write_bytes(&[byte]);
                    if byte == 0x08 {
                        // A terminal only moves left on \x08: overwrite with a space, then move back.
                        serial_print!("\x08 \x08");
                    } else {
                        serial::SERIAL.lock().write_byte(byte);
                    }
                }
            }
            // SAFETY: `hlt` only pauses the CPU until the next interrupt (a key or a
            // timer tick); it doesn't touch memory or registers.
            None => unsafe { core::arch::asm!("hlt") },
        }
    }
}

/// Prints a boot status line: a green "[ OK ]" tag followed by `msg`,
/// on the screen and on the serial port.
fn ok(msg: &str) {
    let mut w = vga::WRITER.lock();
    w.set_color(vga::Color::LightGreen, vga::Color::Black);
    w.write_bytes(b"[ OK ] ");
    w.set_color(vga::Color::LightGray, vga::Color::Black);
    w.write_bytes(msg.as_bytes());
    w.write_bytes(b"\n");
    // A different lock from WRITER, so holding `w` here can't deadlock.
    serial_println!("[ OK ] {}", msg);
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    interrupts::disable();
    // SAFETY: single CPU with interrupts off, so any holder of these locks is the
    // code that panicked, and it never resumes to use the data again.
    unsafe {
        vga::WRITER.force_unlock();
        serial::SERIAL.force_unlock();
    }

    vga::WRITER
        .lock()
        .set_color(vga::Color::LightRed, vga::Color::Black);
    println!("KERNEL PANIC: {}", info.message());
    if let Some(loc) = info.location() {
        println!("  at {}:{}:{}", loc.file(), loc.line(), loc.column());
    }

    serial_println!("KERNEL PANIC: {}", info.message());
    if let Some(loc) = info.location() {
        serial_println!("  at {}:{}:{}", loc.file(), loc.line(), loc.column());
    }

    hlt_loop();
}

/// Halts the CPU forever.
fn hlt_loop() -> ! {
    loop {
        // SAFETY: `hlt` only pauses the CPU until the next interrupt arrives;
        // it doesn't touch memory or registers.
        unsafe { core::arch::asm!("hlt") }
    }
}
