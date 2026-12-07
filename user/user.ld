/* User programs are linked to run at USER_BASE (0x80_0000_0000), the start
   of user space in every process's address space. */
ENTRY(_start)

SECTIONS
{
    . = 0x8000000000;
    .text   : { *(.text .text.*) }
    . = ALIGN(4096);
    .rodata : { *(.rodata .rodata.*) }
    . = ALIGN(4096);
    .data   : { *(.got) *(.data .data.*) }
    .bss    : { *(.bss .bss.*) *(COMMON) }

    /* Unwinding tables and compiler notes: the kernel doesn't use them. */
    /DISCARD/ : { *(.eh_frame*) *(.comment) }
}
