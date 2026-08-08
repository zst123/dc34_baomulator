OUTPUT_ARCH(riscv)
ENTRY(_start)

SECTIONS {
  . = 0x60100000;
  .text : { *(.text.start) *(.text*) }
  .rodata : { *(.rodata*) *(.srodata*) }
  .data : { *(.data*) *(.sdata*) }
  __bss_start = .;
  .bss : { *(.bss*) *(.sbss*) *(COMMON) }
  __bss_end = .;
  /DISCARD/ : { *(.eh_frame*) *(.riscv.attributes) }
}
