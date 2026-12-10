/*
 * Badger OS x86_64 Long-Mode Kernel Linker Script (UEFI / QEMU q35 / VirtualBox)
 *
 * Places the kernel in the canonical higher half (`0xFFFFFFFF80000000`) with strict
 * 4 KiB page separation between `.text` (R-X), `.rodata` (R--), and `.data`/`.bss` (RW-)
 * so W^X holds from the first page-table switch.
 */

OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

KERNEL_BASE = 0xFFFFFFFF80000000;

SECTIONS
{
    . = KERNEL_BASE;

    __kernel_start = .;

    .text ALIGN(4096) : {
        __text_start = .;
        *(.text.boot)
        *(.text .text.*)
        . = ALIGN(4096);
        __text_end = .;
    }

    .rodata ALIGN(4096) : {
        __rodata_start = .;
        *(.rodata .rodata.*)
        . = ALIGN(4096);
        __rodata_end = .;
    }

    .data ALIGN(4096) : {
        __data_start = .;
        *(.data .data.*)
        . = ALIGN(4096);
        __data_end = .;
    }

    .bss ALIGN(4096) : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __bss_end = .;
    }

    __kernel_end = .;

    /DISCARD/ : {
        *(.eh_frame*)
        *(.comment*)
        *(.note*)
    }
}
