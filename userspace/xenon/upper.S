# Read one line through the controlling PTY and uppercase ASCII letters.
.abiversion 2
.globl _start
_start:
    li 0,3
    li 3,0
    lis 4,buffer@ha
    addi 4,4,buffer@l
    li 5,1024
    sc
    bso error
    cmpdi 3,0
    beq done
    mr 5,3
    mtctr 5
    mr 6,4
loop:
    lbz 7,0(6)
    cmplwi 7,97
    blt next
    cmplwi 7,122
    bgt next
    addi 7,7,-32
    stb 7,0(6)
next:
    addi 6,6,1
    bdnz loop
    li 0,4
    li 3,1
    sc
    bso error
    cmpd 3,5
    bne error
done:
    li 3,0
    b exit
error:
    li 3,1
exit:
    li 0,1
    sc
.section .bss,"aw",@nobits
buffer: .space 1024
