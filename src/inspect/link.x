ENTRY(_inspect_start)
__inspect_user_flash_tail = 0x40;
EXTERN(__tekmar_no_panic_guard)
ASSERT(DEFINED(__tekmar_no_panic_guard), "missing target panic guard")
MEMORY { CODE (rx) : ORIGIN = 0x40001000, LENGTH = 8K }
SECTIONS {
    .text : { KEEP(*(.text.entry)) *(.text .text.*) *(.rodata .rodata.*) } > CODE
    .ARM.exidx : { *(.ARM.exidx*) } > CODE
    .data : { *(.data .data.* .bss .bss.* COMMON) } > CODE
    ASSERT(SIZEOF(.data) == 0, "inspector must not depend on initialized RAM")
    /DISCARD/ : { *(.ARM.extab*) *(.eh_frame*) }
}
