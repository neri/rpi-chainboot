/* rpi-chainboot loader.
 *
 * The firmware loads kernel8.img at 0x00080000 and starts it there, but that is
 * also where the kernel we are about to receive wants to live.  So we link at
 * CHAINBOOT_BASE and the (position independent) boot stub copies us there before
 * anything else runs.  0x00080000 is then free for the whole transfer.
 */
ENTRY(_start)

CHAINBOOT_BASE  = 0x02000000;
STACK_SIZE = 0x10000;      /* 64 KiB */
DTB_AREA   = 0x02100000;   /* must stay clear of the image + stack */

SECTIONS
{
    . = CHAINBOOT_BASE;
    __chainboot_start = .;

    .text : {
        KEEP(*(.text.boot))
        *(.text .text.*)
    }
    .rodata : ALIGN(8) { *(.rodata .rodata.*) }
    .data   : ALIGN(8) { *(.data .data.*) }

    . = ALIGN(8);
    __chainboot_end = .;        /* end of what the boot stub has to copy */

    .bss (NOLOAD) : ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    }

    . = ALIGN(16);
    . = . + STACK_SIZE;
    __stack_top = .;

    ASSERT(__stack_top <= DTB_AREA, "chainboot image + stack overlaps the DTB area")

    /DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) *(.ARM.exidx*) }
}
