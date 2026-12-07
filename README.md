# Ferrite

A small x86-64 operating system written from scratch: a two-stage NASM bootloader and a freestanding `#![no_std]` Rust kernel with:
- preemptive multitasking
- per-process virtual memory
- user programs running in ring 3
- system calls
- an ATA disk driver
- a persistent file system
- an ELF program loader
- an interactive shell

It uses no GRUB, no `bootloader` crate and no external Rust dependencies.

```
ferrite:/> ls /bin
  evil                 12784 bytes
  hello                12800 bytes
  primes               12840 bytes
  spin                 4312 bytes
ferrite:/> run hello
Hello from a Rust program on disk! PID 3, line 1 of 3
...
ferrite:/> run evil
evil: write(kernel memory) returned 0xffffffffffffffff (refused)
evil: reading kernel memory at 0x10000...
[PID 4] killed: Page Fault at 0x8000000069
ferrite:/>
```

## Features

**Boot**
- **Two-stage bootloader:** stage 1 loads stage 2 and the kernel with BIOS LBA reads, in 32 KiB chunks. Stage 2 reads the BIOS (E820) memory map, then switches from real mode to protected mode to long mode.

**Hardware drivers**
- **Interrupts:** a GDT with a TSS (with a separate stack for double faults) and an IDT with handlers for all 32 CPU exceptions.
- **Timer and keyboard:** the 8259 PIC is remapped, the PIT runs at 100 Hz, and a PS/2 keyboard driver feeds a lock-free ring buffer.
- **Screen and serial:** VGA text output with colors, scrolling and a hardware cursor, plus COM1 serial output. `print!` and `println!` write to both.

**Memory**
- **Physical memory:** a bitmap frame allocator built from the E820 map, and a kernel heap (`alloc`: `Vec`, `String`, `BTreeMap`).
- **Paging:** the kernel's own 4-level page tables identity-map the first 1 GiB. Unmapped guard pages turn null-pointer reads and stack overflows into clear faults.

**Processes and user programs**
- **Processes:** each has its own kernel stack. A round-robin scheduler is preempted by the timer, and processes can sleep, yield and be killed. An idle process runs when nothing else can.
- **User mode:** every user process has its own address space and runs in ring 3.
  - **System calls:** programs reach the kernel only through `int 0x80`: `exit`, `write`, `yield`, `sleep`, `getpid` and `uptime`.
  - **Protection:** the kernel checks every pointer a program passes it. A program that faults is killed, and the kernel keeps running.
- **User programs:** separate Rust executables linked at `0x80_0000_0000` with a small system-call library (`print!`, `sleep_ms`, ...). The kernel's ELF loader loads them from `/bin`.

**Storage**
- **Disk driver:** ATA PIO, for the data disk on the primary slave.
- **File system:** hierarchical directories and files, saved to the data disk after every change, so files survive reboots.

**Shell**
- Interactive, with 25 commands (`help` lists them all):

| Area | Commands |
|---|---|
| Files | `ls`, `cd`, `pwd`, `mkdir`, `touch`, `write`, `cat`, `mv` (move and rename), `rm` |
| Programs and processes | `run PROGRAM [&]`, `ps`, `kill`, `spawn` (kernel tasks: `clock`, `counter`, `hello`) |
| System | `meminfo`, `memmap`, `diskinfo`, `uptime`, `ticks`, `sleep`, `echo`, `clear`, `reboot` |
| Fault testing | `crash null`, `crash stack`, `panic` |

## Requirements

- [NASM](https://www.nasm.us/)
- Rust 1.88 or newer (edition 2024), with the bare-metal target and LLVM tools:
  ```sh
  rustup target add x86_64-unknown-none
  rustup component add llvm-tools-preview
  cargo install cargo-binutils   # provides rust-objcopy
  ```
- QEMU (`qemu-system-x86_64`)
- Python 3, used by the build to install the user programs onto the data disk

On macOS: `brew install nasm qemu`.

## Build and run

```sh
make          # build the boot disk (build/os.img) and the data disk (build/disk.img)
make run      # boot in QEMU; serial output on the terminal, interrupt log in build/qemu.log
make debug    # boot paused, GDB stub on :1234 (lldb: gdb-remote 1234)
make clean    # delete all build output, including the data disk and its files
```

QEMU gets two disks:
- **`build/os.img`** (primary master): `[boot sector][stage 2][kernel]`.
- **`build/disk.img`** (primary slave): the file system. It is created once and never overwritten, so files survive rebuilds. Every build reinstalls the programs into `/bin` and keeps all other files.

The bootloader loads `KERNEL_SECTORS` sectors of kernel, set in the `Makefile`. If the kernel grows past that, the build fails with a message telling you to raise it.

## Memory layout

| Address | Contents |
|---|---|
| `0x1000`–`0x3FFF` | boot page tables (the kernel replaces them with its own) |
| `0x5000` | E820 memory map from stage 2 |
| `0x7C00` / `0x7E00` | stage 1 / stage 2 |
| `0x10000` | kernel (code, data, `.bss`, which must end below `0x7F000`) |
| `0x7F000` | guard page |
| `0x80000`–`0x8FFFF` | boot stack (used by the shell) |
| `0x100000`–`0x1FFFFF` | kernel heap (1 MiB) |
| `0x200000`–1 GiB | page frames: page tables and user process memory |
| `0x80_0000_0000` | user space: programs at the start, a 16 KiB stack ending 16 MiB in |

## Project layout

```
boot/
  bootsect.asm      stage 1 (loads stage 2 and the kernel) and stage 2
  e820.asm          BIOS memory map
  disk.asm          BIOS disk reads for stage 2
  gdt.asm           32-bit GDT
  switch_pm.asm     real mode -> protected mode
  long_mode.asm     CPUID check, boot page tables, protected -> long mode
  print*.asm        BIOS / VGA print helpers
kernel/src/
  main.rs           kmain: initializes everything, then runs the shell
  vga.rs serial.rs  screen and serial output, print!/println!
  gdt.rs idt.rs     GDT + TSS, IDT
  interrupts.rs     interrupt entry stubs, exception and IRQ dispatch
  pic.rs timer.rs keyboard.rs port.rs
  memory.rs         E820 map, physical frame allocator
  paging.rs         kernel page tables, user address spaces
  heap.rs           kernel heap allocator
  spinlock.rs       spinlock
  process.rs        processes and the scheduler
  syscall.rs        system calls, user fault handling
  elf.rs            ELF program loader
  ata.rs            ATA disk driver
  fs.rs             file system, saving to and loading from disk
  shell.rs          the shell
  tasks.rs          built-in kernel tasks (clock, counter, hello)
kernel/linker.ld    kernel layout starting at 0x10000
user/
  src/lib.rs        system-call library for user programs
  src/bin/          hello, primes, evil, spin
  user.ld           user programs start at 0x80_0000_0000
tools/install.py    installs programs into /bin on the data disk image
Makefile            build, run, debug
```

## Try it

```
ls /bin                 the programs on disk
run hello               a Rust program in ring 3 (append & to run it in the background)
run primes              computes the primes below 1000
run spin &              an endless loop, yet the shell stays responsive
ps                      list processes; then: kill PID
run evil                tries to read kernel memory and gets killed
mkdir docs              create a directory and a file, then rename it:
write docs/a.txt hi
mv docs/a.txt docs/b.txt
reboot                  QEMU exits (-no-reboot); make run, then: cat docs/b.txt
crash null              page fault in the kernel (halts)
```
