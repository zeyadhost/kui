# ELFv2 call boundary. SPRG0 holds the kernel frame while all GPRs belong
# to the process. No access through a user stack pointer on exception.
.macro nonvolatile op
.irp reg,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    \op \reg,(8*\reg)(1)
.endr
.endm
.macro user_regs op
.irp reg,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    \op \reg,(8*\reg)(31)
.endr
.endm

.globl xenon_enter
xenon_enter:
    stdu 1,-256(1)
    mflr 0
    std 0,16(1)
    mfcr 0
    std 0,24(1)
    std 2,32(1)
    std 3,40(1)
    mfmsr 0
    std 0,48(1)
    nonvolatile std
    mtspr 272,1
    mfspr 7,25
    std 7,72(1)
    # Clear any outstanding reservation at the privilege boundary.
    addi 7,1,96
    stwcx. 7,0,7
    std 6,64(1)
    cmpdi 6,0
    beq 1f
    mfspr 7,318
    std 7,80(1)
    # Enable hardware page-table search and real-mode partition addressing.
    li 8,0x400
    andc 7,7,8
    ori 7,7,8
    mtspr 318,7
1:
    # HPT and one 256 MiB segment. slbia preserves slot zero.
    isync
    slbia
    mtspr 25,4
    lis 6,0x1800
    slbmte 5,6
    isync
    mr 31,3
    ld 0,256(31)
    mtsrr0 0
    li 0,1
    sldi 0,0,63
    ori 0,0,0xc030
    mtsrr1 0
    ld 0,264(31)
    mtlr 0
    ld 0,272(31)
    mtctr 0
    ld 0,280(31)
    mtxer 0
    lis 0,4
    mtdec 0
    ld 0,288(31)
    mtcr 0
    user_regs ld
    ld 1,8(31)
    ld 0,0(31)
    ld 31,248(31)
    rfid

.macro trap offset
.globl xenon_trap_\offset
xenon_trap_\offset:
    mtspr 273,0
    li 0,0x\offset
    b user_return
.endm
.irp offset,300,380,400,480,500,600,700,800,900,c00,d00,f20
    trap \offset
.endr

user_return:
    mtspr 274,1
    mfcr 1
    mtspr 275,1
    mfsrr1 1
    andi. 1,1,0x4000
    beq kernel_fault
    mfspr 1,272
    std 31,56(1)
    ld 31,40(1)
    user_regs std
    mr 3,0
    mfspr 0,273
    std 0,0(31)
    mfspr 0,274
    std 0,8(31)
    ld 0,56(1)
    std 0,248(31)
    mfsrr0 0
    std 0,256(31)
    mflr 0
    std 0,264(31)
    mfctr 0
    std 0,272(31)
    mfxer 0
    std 0,280(31)
    mfspr 0,275
    std 0,288(31)
    mfsrr1 0
    std 0,296(31)
    addi 7,1,96
    stwcx. 7,0,7
    lis 0,0x7fff
    mtdec 0
    lis 4,0x1000
    slbie 4
    isync
    ld 0,72(1)
    mtspr 25,0
    ld 0,64(1)
    cmpdi 0,0
    beq 2f
    ld 0,80(1)
    mtspr 318,0
2:
    ld 0,48(1)
    mtmsrd 0
    isync
    nonvolatile ld
    ld 0,16(1)
    mtlr 0
    ld 0,24(1)
    mtcr 0
    ld 2,32(1)
    addi 1,1,256
    blr

# A kernel exception must never return through a stale process frame.
kernel_fault:
    b kernel_fault
