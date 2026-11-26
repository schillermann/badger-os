/* Linker script for QEMU AArch64 'virt' machine (RAM starts at 0x4000_0000) */
ENTRY(_start)

PHDRS
{
    text   PT_LOAD FLAGS(5); /* R_X (PF_R | PF_X) */
    rodata PT_LOAD FLAGS(4); /* R__ (PF_R)        */
    data   PT_LOAD FLAGS(6); /* RW_ (PF_R | PF_W) */
}

SECTIONS
{
    /* QEMU virt loads the kernel near the start of RAM at 0x40080000 */
    . = 0x40080000;

    .text : {
        KEEP(*(.text._start))
        . = ALIGN(2048);
        KEEP(*(.text.vectors))
        *(.text .text.*)
    } :text

    .rodata : ALIGN(4096) {
        *(.rodata .rodata.*)
    } :rodata

    .data : ALIGN(4096) {
        *(.data .data.*)
    } :data

    .bss (NOLOAD) : ALIGN(4096) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(8);
        __bss_end = .;
    } :data

    /* 64 KiB kernel boot stack (grows downwards), reserved in RW PT_LOAD MemSiz */
    .stack (NOLOAD) : ALIGN(4096) {
        __stack_bottom = .;
        . += 0x10000;
        __stack_top = .;
    } :data

    /DISCARD/ : {
        *(.comment)
        *(.gnu*)
        *(.note*)
        *(.eh_frame*)
    }
}
