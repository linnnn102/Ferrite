use crate::idt::{self, IDT};
use crate::keyboard;
use crate::pic;
use crate::process;
use crate::syscall;
use crate::timer;
use crate::{println, serial_println};

// Entry stubs for CPU exceptions 0-31 and IRQs 32-47. Each one makes the stack look the same
// (error code + vector), then jumps to isr_common, which saves registers and
// calls interrupt_handler.
core::arch::global_asm!(
    ".macro ISR_NOERR num",
    "isr\\num:",
    "    push 0",     // fake error code, so every frame has the same shape
    "    push \\num", // vector number
    "    jmp isr_common",
    ".endm",
    ".macro ISR_ERR num",
    "isr\\num:",
    "    push \\num", // the CPU already pushed an error code
    "    jmp isr_common",
    ".endm",
    ".section .text",
    "ISR_NOERR 0",
    "ISR_NOERR 1",
    "ISR_NOERR 2",
    "ISR_NOERR 3",
    "ISR_NOERR 4",
    "ISR_NOERR 5",
    "ISR_NOERR 6",
    "ISR_NOERR 7",
    "ISR_ERR   8",
    "ISR_NOERR 9",
    "ISR_ERR   10",
    "ISR_ERR   11",
    "ISR_ERR   12",
    "ISR_ERR   13",
    "ISR_ERR   14",
    "ISR_NOERR 15",
    "ISR_NOERR 16",
    "ISR_ERR   17",
    "ISR_NOERR 18",
    "ISR_NOERR 19",
    "ISR_NOERR 20",
    "ISR_ERR   21",
    "ISR_NOERR 22",
    "ISR_NOERR 23",
    "ISR_NOERR 24",
    "ISR_NOERR 25",
    "ISR_NOERR 26",
    "ISR_NOERR 27",
    "ISR_NOERR 28",
    "ISR_ERR   29",
    "ISR_ERR   30",
    "ISR_NOERR 31",
    ".irp n, 32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47",
    "ISR_NOERR \\n",
    ".endr",
    ".global isr128",
    "ISR_NOERR 128", // syscall::SYSCALL_VECTOR
    ".global isr129",
    "ISR_NOERR 129", // process::YIELD_VECTOR
    "isr_common:",
    "    push rax",
    "    push rbx",
    "    push rcx",
    "    push rdx",
    "    push rsi",
    "    push rdi",
    "    push rbp",
    "    push r8",
    "    push r9",
    "    push r10",
    "    push r11",
    "    push r12",
    "    push r13",
    "    push r14",
    "    push r15",
    "    mov rdi, rsp", // 1st argument = pointer to the saved frame
    "    cld",          // the calling convention requires the direction flag clear
    "    call interrupt_handler",
    "    mov rsp, rax", // the frame to resume: the same one, or another process's
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop r11",
    "    pop r10",
    "    pop r9",
    "    pop r8",
    "    pop rbp",
    "    pop rdi",
    "    pop rsi",
    "    pop rdx",
    "    pop rcx",
    "    pop rbx",
    "    pop rax",
    "    add rsp, 16", // drop vector + error code
    "    iretq",
    ".section .rodata",
    ".balign 8",
    ".global isr_table",
    "isr_table:",
    "    .quad isr0, isr1, isr2, isr3, isr4, isr5, isr6, isr7",
    "    .quad isr8, isr9, isr10, isr11, isr12, isr13, isr14, isr15",
    "    .quad isr16, isr17, isr18, isr19, isr20, isr21, isr22, isr23",
    "    .quad isr24, isr25, isr26, isr27, isr28, isr29, isr30, isr31",
    "    .quad isr32, isr33, isr34, isr35, isr36, isr37, isr38, isr39",
    "    .quad isr40, isr41, isr42, isr43, isr44, isr45, isr46, isr47"
);

unsafe extern "C" {
    /// Addresses of the 48 exception stubs, defined in the assembly above.
    static isr_table: [u64; 48];
    /// The stub for `syscall::SYSCALL_VECTOR`.
    fn isr128();
    /// The stub for `process::YIELD_VECTOR`.
    fn isr129();
}

/// The registers saved by isr_common and the CPU, in stack order.
/// A process that isn't running is paused as one of these on its stack.
#[allow(dead_code)] // every field must exist to match the stack, even if unread
#[derive(Default)]
#[repr(C)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

const EXCEPTION_NAMES: [&str; 32] = [
    "Divide Error",
    "Debug",
    "Non-Maskable Interrupt",
    "Breakpoint",
    "Overflow",
    "Bound Range Exceeded",
    "Invalid Opcode",
    "Device Not Available",
    "Double Fault",
    "Coprocessor Segment Overrun",
    "Invalid TSS",
    "Segment Not Present",
    "Stack-Segment Fault",
    "General Protection Fault",
    "Page Fault",
    "Reserved",
    "x87 Floating-Point Exception",
    "Alignment Check",
    "Machine Check",
    "SIMD Floating-Point Exception",
    "Virtualization Exception",
    "Control Protection Exception",
    "Reserved",
    "Reserved",
    "Reserved",
    "Reserved",
    "Reserved",
    "Reserved",
    "Hypervisor Injection Exception",
    "VMM Communication Exception",
    "Security Exception",
    "Reserved",
];

/// Handles CPU exceptions (vectors 0-31).
fn exception(frame: &InterruptFrame) {
    let name = EXCEPTION_NAMES
        .get(frame.vector as usize)
        .unwrap_or(&"Unknown");
    if frame.vector == 14 {
        let address: u64;
        // SAFETY: reading CR2 (the address that caused the page fault) has no
        // side effects.
        unsafe { core::arch::asm!("mov {}, cr2", out(reg) address, options(nomem, nostack)) }
        panic!(
            "EXCEPTION: Page Fault accessing {:#x} (error code {:#x}) at {:#x}",
            address, frame.error_code, frame.rip
        );
    }
    if frame.vector == 3 {
        println!("EXCEPTION: {} at {:#x}", name, frame.rip);
        serial_println!("EXCEPTION: {} at {:#x}", name, frame.rip);
        return;
    }
    panic!(
        "EXCEPTION: {} (vector {}, error code {:#x}) at {:#x}",
        name, frame.vector, frame.error_code, frame.rip
    );
}

/// Points IDT entries 0-47 and the yield vector at their stubs, then loads the IDT.
pub fn init() {
    // SAFETY: isr_table is defined in the assembly above as 48 `.quad` addresses in
    // .rodata, matching the declared [u64; 48], and nothing ever writes to it.
    let table: &[u64; 48] = unsafe { &isr_table };
    {
        let mut idt = IDT.lock();
        for (vector, &handler) in table.iter().enumerate() {
            idt.set_handler(vector as u8, handler);
        }
        idt.set_stack(8, crate::gdt::DOUBLE_FAULT_IST);
        idt.set_handler(process::YIELD_VECTOR, isr129 as *const () as u64);
        idt.set_handler(syscall::SYSCALL_VECTOR, isr128 as *const () as u64);
        idt.set_user_trap(syscall::SYSCALL_VECTOR);
    } // guard dropped here, so IDT is unlocked
    idt::load();
}

/// Called by isr_common for every interrupt. Returns the frame to resume:
/// `frame` itself, or another process's frame after a switch.
#[unsafe(no_mangle)]
extern "C" fn interrupt_handler(frame: &mut InterruptFrame) -> u64 {
    let rsp = frame as *mut InterruptFrame as u64;
    match frame.vector {
        // A fault in user mode ends that program, not the kernel.
        0..32 if frame.cs & 3 == 3 => {
            let name = EXCEPTION_NAMES[frame.vector as usize];
            syscall::user_fault(frame, name)
        }
        0..32 => {
            exception(frame);
            rsp
        }
        32 => {
            irq(0);
            process::schedule(rsp, true) // time slice over: next process
        }
        33..48 => {
            irq(frame.vector as u8 - pic::PIC1_OFFSET);
            rsp
        }
        0x80 => syscall::dispatch(frame),
        0x81 => process::schedule(rsp, false), // process::yield_now
        _ => unreachable!(),
    }
}

/// Handles hardware interrupt `irq` (0-15).
fn irq(irq: u8) {
    match irq {
        0 => timer::tick(),
        1 => keyboard::handle_interrupt(),
        _ => {}
    }
    pic::end_of_interrupt(irq);
}

/// Lets hardware interrupts reach the CPU (`sti`).
pub fn enable() {
    // SAFETY: the IDT has handlers for every vector the PIC can send (32-47),
    // and the PIC is remapped, so every IRQ that arrives lands in a handler.
    unsafe { core::arch::asm!("sti", options(nostack)) }
}

/// Enables interrupts and halts until the next one, as one step.
///
/// `sti` only takes effect after the instruction that follows it, so no
/// interrupt can slip in between `sti` and `hlt` and be missed.
pub fn enable_and_hlt() {
    // SAFETY: same as `enable`; `hlt` then only pauses until the next interrupt.
    unsafe { core::arch::asm!("sti", "hlt", options(nostack)) }
}

/// Runs `f` with interrupts off, then turns them back on if they were on.
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    let rflags: u64;
    // SAFETY: pushes RFLAGS and pops it into a register; nothing else changes.
    unsafe { core::arch::asm!("pushfq", "pop {}", out(reg) rflags) }
    let were_enabled = rflags & (1 << 9) != 0; // IF, the interrupt flag
    disable();
    let result = f();
    if were_enabled {
        enable();
    }
    result
}

/// Stops hardware interrupts from reaching the CPU (`cli`).
pub fn disable() {
    // SAFETY: blocking interrupts only delays IRQs; it can't break memory safety.
    unsafe { core::arch::asm!("cli", options(nostack)) }
}
