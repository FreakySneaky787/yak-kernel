/* How `ld` lays out the Rust programs: the same two LOAD segments as programs/user.ld of chapter 21 - code and
   constants (R X) from 0x400000, data and .bss (R W) on pages of their own behind them, so that no page has the
   flags of two segments (the loader refuses a segment that is writable and executable). */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

PHDRS
{
    code PT_LOAD FLAGS(5); /* R X */
    data PT_LOAD FLAGS(6); /* R W */
}

SECTIONS
{
    . = 0x400000;
    .text   : { *(.text._start) *(.text .text.*) } :code
    .rodata : { *(.rodata .rodata.*) } :code

    . = ALIGN(0x1000);
    .data : { *(.data .data.*) } :data
    .bss  : { *(.bss .bss.* COMMON) } :data

    /DISCARD/ : { *(.note .note.* .comment .eh_frame*) }
}
