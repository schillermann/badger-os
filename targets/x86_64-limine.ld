/*
 * Badger OS x86_64 Limine Higher-Half Kernel Linker Script
 * (Legacy BIOS + UEFI hybrid boot via Limine Boot Protocol — e.g. Asus Eee PC 1015PX)
 *
 * Places the kernel in the canonical -2 GiB higher half (`0xFFFFFFFF80000000`) with strict
 * 4 KiB page separation and explicit ELF PHDRS enforcing W^X from boot:
 *   - `.limine_requests` : RW- (Limine patches response pointers in-place before `_start`)
 *   - `.text`            : R-X
 *   - `.rodata`          : R--
 *   - `.data` / `.bss`   : RW-
 */

OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

PHDRS
{
    limine_requests PT_LOAD FLAGS((1 << 1) | (1 << 2)); /* RW- */
    text            PT_LOAD FLAGS((1 << 0) | (1 << 2)); /* R-X */
    rodata          PT_LOAD FLAGS((1 << 2));            /* R-- */
    data            PT_LOAD FLAGS((1 << 1) | (1 << 2)); /* RW- */
}

SECTIONS
{
    . = 0xFFFFFFFF80000000;

    __kernel_start = .;

    .limine_requests ALIGN(4096) : {
        __limine_requests_start = .;
        KEEP(*(.limine_requests_start))
        KEEP(*(.limine_requests))
        KEEP(*(.limine_requests_end))
        . = ALIGN(4096);
        __limine_requests_end = .;
    } :limine_requests

    . = ALIGN(4096);

    .text ALIGN(4096) : {
        __text_start = .;
        *(.text.boot)
        *(.text .text.*)
        . = ALIGN(4096);
        __text_end = .;
    } :text

    . = ALIGN(4096);

    .rodata ALIGN(4096) : {
        __rodata_start = .;
        *(.rodata .rodata.*)
        . = ALIGN(4096);
        __rodata_end = .;
    } :rodata

    . = ALIGN(4096);

    .data ALIGN(4096) : {
        __data_start = .;
        *(.data .data.*)
        . = ALIGN(4096);
        __data_end = .;
    } :data

    .bss ALIGN(4096) : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __bss_end = .;
    } :data

    __kernel_end = .;

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note .note.*)
        *(.comment*)
    }
}
