//! Entry stub.  Runs at whatever address the firmware loaded us to (0x00080000),
//! so everything here must be position independent: no `adrp` against link-time
//! symbols, only `adr` for nearby labels and literal-pool loads for absolute
//! addresses.

core::arch::global_asm!(
    r#"
.section .text.boot
.globl _start
_start:
    // Only core 0 runs the loader; the firmware parks the others anyway.
    mrs     x1, mpidr_el1
    and     x1, x1, #3
    cbz     x1, 1f
0:  wfe
    b       0b

1:  // x0 holds the DTB address from the firmware - keep it all the way through.
    // Real hardware enters at EL2 (armstub8), QEMU's -kernel enters at EL3.
    // Drop to EL2 so the kernel we hand over to sees the same thing either way.
    mrs     x1, CurrentEL
    lsr     x1, x1, #2
    cmp     x1, #3
    b.ne    2f
    mov     x1, #0x5b1              // SCR_EL3: NS | RES1 | SMD | HCE | RW
    msr     scr_el3, x1
    mov     x1, #0x3c9              // SPSR_EL3: EL2h, DAIF masked
    msr     spsr_el3, x1
    adr     x1, 2f
    msr     elr_el3, x1
    eret

2:  // Copy ourselves to the link address.
    adr     x1, _start              // where we are actually running
    ldr     x2, =__chainboot_start       // where we were linked
    ldr     x3, =__chainboot_end
    sub     x3, x3, x2              // length, 8-byte aligned by the linker script
    cmp     x1, x2
    b.eq    4f
3:  ldr     x4, [x1], #8
    str     x4, [x2], #8
    subs    x3, x3, #8
    b.ne    3b
4:  dsb     sy
    ic      iallu
    dsb     sy
    isb

    ldr     x1, =5f                 // absolute, so this lands in the copy
    br      x1

5:  ldr     x1, =__bss_start
    ldr     x2, =__bss_end
6:  cmp     x1, x2
    b.hs    7f
    str     xzr, [x1], #8
    b       6b

7:  ldr     x1, =__stack_top
    mov     sp, x1
    b       chainboot_main               // x0 = DTB
    .ltorg
"#
);
