use crate::spinlock::Spinlock;
use core::mem::size_of;

/// GDT selectors: the byte offset of each entry in the GDT.
pub const KERNEL_CODE_SELECTOR: u16 = 0x08;
pub const KERNEL_DATA_SELECTOR: u16 = 0x10;
pub const TSS_SELECTOR: u16 = 0x18; // 16 bytes: entries 3 and 4
/// User-mode segments. The low 2 bits (3) are the privilege level: ring 3.
pub const USER_DATA_SELECTOR: u16 = 0x28 | 3;
pub const USER_CODE_SELECTOR: u16 = 0x30 | 3;

/// The IST slot (1-7) used for double faults.
pub const DOUBLE_FAULT_IST: u8 = 1;

/// The 64-bit Task State Segment. In 64-bit mode it only holds stack pointers.
#[repr(C, packed)]
struct Tss {
    reserved0: u32,
    rsp: [u64; 3], // stacks for switching privilege level (used later for user mode)
    reserved1: u64,
    ist: [u64; 7], // Interrupt Stack Table: IST1..IST7
    reserved2: u64,
    reserved3: u16,
    iomap_base: u16, // = size of the TSS, meaning "no I/O permission bitmap"
}

impl Tss {
    const fn new() -> Self {
        Self {
            reserved0: 0,
            rsp: [0; 3],
            reserved1: 0,
            ist: [0; 7],
            reserved2: 0,
            reserved3: 0,
            iomap_base: size_of::<Tss>() as u16,
        }
    }
}

/// The 10-byte value `lgdt` reads: the GDT's size minus 1, then its address.
#[repr(C, packed)]
struct GdtPointer {
    limit: u16,
    base: u64,
}

const _: () = assert!(size_of::<Tss>() == 104);
const _: () = assert!(size_of::<GdtPointer>() == 10);

const DOUBLE_FAULT_STACK_SIZE: usize = 4096 * 5;

/// The stack the CPU switches to on a double fault.
static mut DOUBLE_FAULT_STACK: [u8; DOUBLE_FAULT_STACK_SIZE] = [0; DOUBLE_FAULT_STACK_SIZE];

static TSS: Spinlock<Tss> = Spinlock::new(Tss::new());
static GDT: Spinlock<[u64; 7]> = Spinlock::new([0; 7]);

/// Builds the kernel GDT with a TSS, loads it, and loads the TSS.
pub fn init() {
    let stack_start = &raw const DOUBLE_FAULT_STACK as u64;
    let stack_end = stack_start + DOUBLE_FAULT_STACK_SIZE as u64;

    let tss_addr = {
        let mut tss = TSS.lock();
        tss.ist[(DOUBLE_FAULT_IST - 1) as usize] = stack_end;
        &*tss as *const Tss as u64
    };

    let limit = (size_of::<Tss>() - 1) as u64;
    let tss_low = (limit & 0xffff)
        | ((tss_addr & 0xff_ffff) << 16)
        | (0x89 << 40)
        | (((tss_addr >> 24) & 0xff) << 56);
    let tss_high = tss_addr >> 32;

    let gdt_addr = {
        let mut gdt = GDT.lock();
        *gdt = [
            0,
            0x00af9a000000ffff, // kernel code: 64-bit, ring 0
            0x00cf92000000ffff, // kernel data: ring 0
            tss_low,
            tss_high,
            0x00cff2000000ffff, // user data: like kernel data, but DPL 3
            0x00affa000000ffff, // user code: like kernel code, but DPL 3
        ];
        &*gdt as *const [u64; 7] as u64
    };
    let ptr = GdtPointer {
        limit: (size_of::<[u64; 7]>() - 1) as u16,
        base: gdt_addr,
    };

    // SAFETY: GDT and TSS are statics, so they stay at these addresses forever.
    // The new GDT has the same code/data segments at the same selectors as the
    // bootloader's, so reloading CS/DS/ES/SS changes nothing for running code,
    // and the TSS entry points at a valid 104-byte TSS.
    unsafe {
        core::arch::asm!(
            "lgdt [{ptr}]",           // load the new GDT
            "push {code}",            // reload CS with a far return:
            "lea {tmp}, [rip + 2f]",  //   push the selector and the address of label 2,
            "push {tmp}",
            "retfq",                  //   then "return" to it, which loads both CS and RIP
            "2:",
            "mov ds, {data:x}",       // reload the data segment registers
            "mov es, {data:x}",
            "mov ss, {data:x}",
            "ltr {tss:x}",            // load the TSS selector into the Task Register
            ptr = in(reg) &ptr,
            code = in(reg) KERNEL_CODE_SELECTOR as u64,
            data = in(reg) KERNEL_DATA_SELECTOR as u64,
            tss = in(reg) TSS_SELECTOR as u64,
            tmp = lateout(reg) _,
        );
    }
}

/// Sets the stack the CPU switches to when an interrupt arrives in user mode
/// (TSS.RSP0). The scheduler calls this with each process's kernel stack.
pub fn set_kernel_stack(top: u64) {
    TSS.lock().rsp[0] = top;
}
