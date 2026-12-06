//! Built-in user programs, written in assembly. They run in ring 3 in their
//! own address space and can only reach the kernel through system calls.
//! The code is position-independent (rip-relative), so it runs wherever it
//! is loaded.

core::arch::global_asm!(
    ".section .rodata.user, \"a\"",
    // hello: prints a greeting three times, half a second apart, then exits.
    ".global user_hello_start",
    ".global user_hello_end",
    "user_hello_start:",
    "    mov ebx, 3", // loop counter
    "2:",
    "    lea rdi, [rip + 3f]", // write(msg, len)
    "    lea rsi, [rip + 4f]", // len = end - start
    "    sub rsi, rdi",
    "    mov eax, 1",
    "    int 0x80",
    "    mov edi, 500", // sleep(500)
    "    mov eax, 3",
    "    int 0x80",
    "    dec ebx",
    "    jnz 2b",
    "    xor edi, edi", // exit(0)
    "    xor eax, eax",
    "    int 0x80",
    "3:  .ascii \"Hello from user mode (ring 3)!\\n\"",
    "4:",
    "user_hello_end:",
    // evil: tries to read the kernel's memory. The page isn't USER, so the
    // CPU raises a page fault and the kernel ends the program.
    ".global user_evil_start",
    ".global user_evil_end",
    "user_evil_start:",
    "    lea rdi, [rip + 3f]",
    "    lea rsi, [rip + 4f]", // len = end - start
    "    sub rsi, rdi",
    "    mov eax, 1",
    "    int 0x80",
    "    mov rax, [0x10000]", // the kernel's first instruction
    "    xor edi, edi",
    "    xor eax, eax",
    "    int 0x80",
    "3:  .ascii \"evil: reading kernel memory at 0x10000...\\n\"",
    "4:",
    "user_evil_end:",
    // loop: spins forever without system calls. Only the timer can take the
    // CPU back from it: preemption works for user code too.
    ".global user_loop_start",
    ".global user_loop_end",
    "user_loop_start:",
    "2:  jmp 2b",
    "user_loop_end:",
);

unsafe extern "C" {
    static user_hello_start: u8;
    static user_hello_end: u8;
    static user_evil_start: u8;
    static user_evil_end: u8;
    static user_loop_start: u8;
    static user_loop_end: u8;
}

/// The bytes between two labels.
fn code(start: &'static u8, end: &'static u8) -> &'static [u8] {
    let len = end as *const u8 as usize - start as *const u8 as usize;
    // SAFETY: both labels are in the same .rodata section, `start` first, so
    // the bytes between them are valid, read-only, static data.
    unsafe { core::slice::from_raw_parts(start, len) }
}

/// The user programs `run` can start, by name.
pub fn find(name: &str) -> Option<(&'static str, &'static [u8])> {
    // SAFETY: the statics are labels in the assembly above; only their
    // addresses are used.
    let programs = unsafe {
        [
            ("hello", code(&user_hello_start, &user_hello_end)),
            ("evil", code(&user_evil_start, &user_evil_end)),
            ("loop", code(&user_loop_start, &user_loop_end)),
        ]
    };
    programs.into_iter().find(|(n, _)| *n == name)
}
