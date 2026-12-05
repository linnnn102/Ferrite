use crate::port::Port;

/// IRQs 0-7 arrive at vectors 32-39, IRQs 8-15 at vectors 40-47.
pub const PIC1_OFFSET: u8 = 32;
pub const PIC2_OFFSET: u8 = PIC1_OFFSET + 8;

const PIC1_COMMAND: Port = Port::new(0x20);
const PIC1_DATA: Port = Port::new(0x21);
const PIC2_COMMAND: Port = Port::new(0xa0);
const PIC2_DATA: Port = Port::new(0xa1);

const ICW1_INIT: u8 = 0x11; // start initialization; an ICW4 will follow
const ICW4_8086: u8 = 0x01; // 8086 mode (the only mode a PC uses)
const EOI: u8 = 0x20; // "End Of Interrupt" command

fn io_wait() {
    // SAFETY: port 0x80 is the BIOS POST-code port. No device acts on writes to it,
    // so the write only takes time.
    unsafe { Port::new(0x80).write(0) }
}

/// Remaps IRQs 0-15 to vectors 32-47 and masks all of them.
pub fn init() {
    // SAFETY: 0x20/0x21 and 0xA0/0xA1 are the standard PIC ports, and this is the
    // 8259's documented init sequence. Interrupts are still off, and every IRQ is
    // masked at the end, so no IRQ can arrive before the IDT has handlers for it.
    unsafe {
        PIC1_COMMAND.write(ICW1_INIT);
        io_wait();
        PIC2_COMMAND.write(ICW1_INIT);
        io_wait();
        PIC1_DATA.write(PIC1_OFFSET);
        io_wait();
        PIC2_DATA.write(PIC2_OFFSET);
        io_wait();
        PIC1_DATA.write(1 << 2);
        io_wait();
        PIC2_DATA.write(2);
        io_wait();
        PIC1_DATA.write(ICW4_8086);
        io_wait();
        PIC2_DATA.write(ICW4_8086);
        io_wait();
        PIC1_DATA.write(0xff);
        PIC2_DATA.write(0xff);
    }
}

/// Lets IRQ `irq` (0-15) through to the CPU.
pub fn unmask(irq: u8) {
    let (port, bit) = if irq < 8 {
        (PIC1_DATA, irq)
    } else {
        (PIC2_DATA, irq - 8)
    };
    // SAFETY: reading a PIC data port returns its mask, and writing it back
    // only changes which IRQs are blocked. No interrupt handler changes masks,
    // so nothing can modify the mask between the read and the write.
    unsafe {
        let mask = port.read();
        port.write(mask & !(1 << bit));
    }
}

/// Tells the PIC(s) the handler for `irq` is done, so they can send the next IRQ.
/// Call exactly once at the end of each IRQ handler.
pub fn end_of_interrupt(irq: u8) {
    // SAFETY: writing EOI to a PIC command port only tells it the current IRQ
    // is handled; it doesn't touch memory. Callers send it once per delivered IRQ.
    unsafe {
        if irq >= 8 {
            PIC2_COMMAND.write(EOI);
        }
        PIC1_COMMAND.write(EOI);
    }
}
