.section .text.boot, "ax"
.globl _start
_start:
    # XeLL writes argv at entry+4/entry+8 and starts secondary hardware
    # threads at entry+0x60. Branch past both regions on CPU 0.
    b primary

    .org 0x60
secondary_park:
    # Low-priority spin for secondary PPE threads until SMP bring-up.
    or 1, 1, 1
    b secondary_park

primary:
    # Direct-ELF loaders (e.g. Xenon ElfLoader) may enter all threads at _start:
    # park any hardware thread with PIR != 0 so only one CPU runs the kernel.
    mfspr 9, 1023
    cmpdi 9, 0
    bne secondary_park

    # Switch to 64-bit mode (MSR[SF] = bit 0 = 1<<63) and enable FPU (MSR[FP]=0x2000),
    # explicitly clearing VEC (0x02000000), EE/ME/SE/BE (0x9600), and IR/DR (0x30)
    # so stray hardware interrupts or VMX traps cannot reach stale XeLL vectors.
    mfmsr 10
    li 11, 1
    sldi 11, 11, 63
    or 10, 10, 11
    lis 11, 0x200          # 0x0200_0000 = VEC (AltiVec/VMX native on Xenon PPE)
    or 10, 10, 11          # enable VEC; stack is 16-byte aligned for vector saves
    li 11, 0               # ori zero-extends, avoiding signed 0x9630 trap
    ori 11, 11, 0x9630     # EE 0x8000 | ME 0x1000 | SE/BE 0x600 | IR/DR 0x30
    andc 10, 10, 11
    ori 10, 10, 0x2000     # MSR[FP]
    mtmsrd 10
    isync

    # Zero .bss (__bss_start..__bss_end, 16-byte aligned). Preserve r3 (dtb) and r4 (entry).
    lis 5, __bss_start@ha
    addi 5, 5, __bss_start@l
    lis 6, __bss_end@ha
    addi 6, 6, __bss_end@l
    li 7, 0
1:
    cmpld 5, 6
    bge 2f
    std 7, 0(5)
    addi 5, 5, 8
    b 1b
2:
    sync
    # Establish a 16-byte-aligned PowerPC64 ELFv2 stack frame at __stack_top.
    lis 1, __stack_top@ha
    addi 1, 1, __stack_top@l
    addi 1, 1, -64
    li 0, 0
    std 0, 0(1)

    # ELFv2 uses r12 = callee entry address to compute the TOC (r2).
    lis 12, xenon_main@ha
    addi 12, 12, xenon_main@l
    mtctr 12
    bctr

#include "user/transition.S"
