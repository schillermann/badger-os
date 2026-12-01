/* Linker script for QEMU RISC-V 64 'virt' machine (OpenSBI S-mode payload):
 * - Physical RAM starts at 0x8000_0000; OpenSBI occupies [0x8000_0000..0x8020_0000)
 *   and jumps to S-mode payload at physical 0x8020_0000 with a0 = hartid, a1 = dtb_phys.
 * - Early bootstrap (_start + 4 KiB Sv39 root L2 table) runs at physical 0x8020_0000.
 * - Privileged S-mode kernel executes in higher-half Sv39 space (VMA = LMA + KERNEL_OFFSET).
 * - Strict 4 KiB page boundaries separate R-X (.text), R-- (.rodata), RW- (.data/.bss),
 *   an unmapped 4 KiB stack guard page, and RW- (.stack + 256-frame page-table arena).
 */
OUTPUT_ARCH(riscv)
ENTRY(_start)

KERNEL_OFFSET = 0xffffffc000000000;

PHDRS
{
    boot_rx PT_LOAD FLAGS(5); /* R_X (PF_R | PF_X) */
    boot_rw PT_LOAD FLAGS(6); /* RW_ (PF_R | PF_W) */
    text    PT_LOAD FLAGS(5); /* R_X (PF_R | PF_X) */
    rodata  PT_LOAD FLAGS(4); /* R__ (PF_R)        */
    data    PT_LOAD FLAGS(6); /* RW_ (PF_R | PF_W) */
}

SECTIONS
{
    . = 0x80200000;

    .text.boot : {
        KEEP(*(.text._start))
        . = ALIGN(4096);
    } :boot_rx

    . = ALIGN(4096);
    .bss.boot_pt (NOLOAD) : {
        __boot_pt_start = .;
        __boot_l2 = .;
        . += 0x1000;
        __boot_pt_end = .;
    } :boot_rw

    /* Switch VMA into higher-half Sv39 space while preserving physical LMA */
    . = ALIGN(4096) + KERNEL_OFFSET;

    .text : AT(ADDR(.text) - KERNEL_OFFSET) {
        __rx_start = .;
        . = ALIGN(4096);
        KEEP(*(.text.trap_vector))
        *(.text .text.*)
        . = ALIGN(4096);
        __rx_end = .;
    } :text

    . = ALIGN(4096);
    .rodata : AT(ADDR(.rodata) - KERNEL_OFFSET) {
        __ro_start = .;
        *(.rodata .rodata.*)
        *(.srodata .srodata.*)
        . = ALIGN(4096);
        __ro_end = .;
    } :rodata

    . = ALIGN(4096);
    .data : AT(ADDR(.data) - KERNEL_OFFSET) {
        __rw_data_start = .;
        *(.data .data.*)
        *(.sdata .sdata.*)
    } :data

    . = ALIGN(4096);
    .bss (NOLOAD) : AT(ADDR(.bss) - KERNEL_OFFSET) {
        __bss_start = .;
        *(.sbss .sbss.*)
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __bss_end = .;
        __rw_data_end = .;
    } :data

    /* 4 KiB unmapped guard page directly below __stack_bottom */
    . = ALIGN(4096);
    .stack_guard (NOLOAD) : AT(ADDR(.stack_guard) - KERNEL_OFFSET) {
        __stack_guard_start = .;
        . += 0x1000;
        __stack_guard_end = .;
    } :data

    /* 256 KiB kernel boot stack (grows downwards) + 1 MiB (256-frame) page-table arena */
    . = ALIGN(4096);
    .stack (NOLOAD) : AT(ADDR(.stack) - KERNEL_OFFSET) {
        __rw_arena_start = .;
        __stack_bottom = .;
        . += 0x40000;
        __stack_top = .;
    } :data

    . = ALIGN(4096);
    .pt_arena (NOLOAD) : AT(ADDR(.pt_arena) - KERNEL_OFFSET) {
        __pt_arena_start = .;
        . += 0x100000;
        __pt_arena_end = .;
        __rw_arena_end = .;
    } :data

    __free_ram_virt_start = ALIGN(4096);
    __image_size = (__free_ram_virt_start - KERNEL_OFFSET) - 0x80200000;

    /DISCARD/ : {
        *(.comment)
        *(.gnu*)
        *(.note*)
        *(.eh_frame*)
        *(.riscv.attributes)
    }
}
