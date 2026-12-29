/*
 * Linker script for Raspberry Pi Zero Rev 1.3 (BCM2835, 32-bit ARMv6).
 * Raspberry Pi VideoCore firmware (bootcode.bin + start.elf) loads `kernel.img` at 0x0000_8000.
 */

ENTRY(_start)

SECTIONS {
    . = 0x00008000;

    .text : {
        KEEP(*(.text.boot))
        *(.text .text.*)
    }

    .rodata : ALIGN(16) {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(16) {
        *(.data .data.*)
    }

    .bss (NOLOAD) : ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    }

    . = ALIGN(16);
    __stack_bottom = .;
    . += 0x00040000; /* 256 KiB stack */
    __stack_top = .;

    /DISCARD/ : {
        *(.ARM.exidx*)
        *(.ARM.extab*)
        *(.comment)
        *(.note*)
    }
}
