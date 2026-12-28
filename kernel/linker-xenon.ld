ENTRY(_start)

PHDRS {
    payload PT_LOAD FLAGS(7);
}

SECTIONS {
    /* XeLL Reloaded loads ELF32 payloads at 18 MiB, well below the FDT at 0x05FE0000. */
    . = 0x01200000;
    __image_start = .;

    .text : {
        KEEP(*(.text.boot))
        *(.text*)
    } :payload

    .rodata : ALIGN(16) {
        *(.rodata*)
    } :payload

    .data : ALIGN(16) {
        *(.data*)
        *(.sdata*)
        *(.toc*)
        *(.got*)
    } :payload

    .bss : ALIGN(16) {
        __bss_start = .;
        *(.bss*)
        *(.sbss*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
        __stack_bottom = .;
        . += 0x40000; /* 256 KiB primary CPU stack */
        . = ALIGN(16);
        __stack_top = .;
    } :payload

    . = ALIGN(4096);
    __heap_start = .;

    ASSERT(__heap_start < 0x02400000, "kui-xenon image exceeds boot window")

    /DISCARD/ : {
        *(.eh_frame*)
        *(.comment)
        *(.note*)
    }
}
