/* Linker script for isolated Badger OS RISC-V 64 U-mode user-space applications.
 *
 * Enforces strict 4 KiB page separation between W^X segments:
 *   - .text   : R-X (PF_R | PF_X)
 *   - .rodata : R-- (PF_R)
 *   - .data/.bss : RW- (PF_R | PF_W)
 */
OUTPUT_ARCH(riscv)
ENTRY(_start)

PHDRS
{
    text   PT_LOAD FLAGS(5); /* R_X (PF_R | PF_X) */
    rodata PT_LOAD FLAGS(4); /* R__ (PF_R)        */
    data   PT_LOAD FLAGS(6); /* RW_ (PF_R | PF_W) */
}

SECTIONS
{
    . = 0x0000000000400000;

    .text : ALIGN(4096) {
        KEEP(*(.text._start))
        *(.text .text.*)
        . = ALIGN(4096);
    } :text

    .rodata : ALIGN(4096) {
        *(.rodata .rodata.*)
        *(.srodata .srodata.*)
        . = ALIGN(4096);
    } :rodata

    .data : ALIGN(4096) {
        *(.data .data.*)
        *(.sdata .sdata.*)
    } :data

    .bss (NOLOAD) : {
        *(.sbss .sbss.*)
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
    } :data

    /DISCARD/ : {
        *(.comment)
        *(.gnu*)
        *(.note*)
        *(.eh_frame*)
        *(.riscv.attributes)
    }
}
