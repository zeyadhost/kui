/* This ELF uses the Linux x86-64 syscall ABI and also runs unchanged on Linux. */
.global _start
.section .text
_start:
    cmpq $1, (%rsp)
    jb failed
    mov $39, %eax                /* getpid */
    syscall
    test %rax, %rax
    jle failed

    mov $1, %eax                 /* write(STDOUT_FILENO, text, length) */
    mov $1, %edi
    lea message(%rip), %rsi
    mov $length, %edx
    syscall
    cmp $length, %rax
    jne failed
    xor %edi, %edi
    jmp exit
failed:
    mov $1, %edi
exit:
    mov $60, %eax                /* exit(status) */
    syscall
.section .rodata
message:
    .ascii "Hello from a Linux ELF\n"
.set length, . - message
.section .note.GNU-stack,"",@progbits
