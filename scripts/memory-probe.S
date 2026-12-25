# Static Linux x86-64 test executable. No libc, kui symbols or kernel linkage.
.global _start
.macro map size, prot=3
    mov $9, %eax
    xor %edi, %edi
    mov $\size, %esi
    mov $\prot, %edx
    mov $0x22, %r10d
    mov $-1, %r8
    xor %r9d, %r9d
    syscall
.endm
.text
_start:
    cmpq $3, (%rsp)
    jne allocate
spin:
    pause
    jmp spin
allocate:
    map 12288
    test %rax, %rax
    js fail
    mov %rax, %rbx
    movb $1, (%rbx)
    movb $2, 4096(%rbx)
    movb $3, 8192(%rbx)
    lea 4096(%rbx), %rdi
    mov $1, %esi
    mov $11, %eax
    syscall
    test %rax, %rax
    jne fail
    map 4096
    lea 4096(%rbx), %rdi
    cmp %rdi, %rax
    jne fail
    cmpb $0, (%rax)
    jne fail
    cmpb $1, (%rbx)
    jne fail
    cmpb $3, 8192(%rbx)
    jne fail
    # The first read above installed the pinned zero page. Writes must
    # break COW. A protection round trip keeps data, DONTNEED drops it.
    movb $9, 4096(%rbx)
    lea 4096(%rbx), %rdi
    mov $4096, %esi
    xor %edx, %edx
    mov $10, %eax
    syscall
    test %rax, %rax
    jne fail
    mov $3, %edx
    mov $10, %eax
    syscall
    test %rax, %rax
    jne fail
    cmpb $9, 4096(%rbx)
    jne fail
    mov $4, %edx
    mov $28, %eax
    syscall
    test %rax, %rax
    jne fail
    cmpb $0, 4096(%rbx)
    jne fail
    cmpb $1, (%rbx)
    jne fail
    cmpb $3, 8192(%rbx)
    jne fail
    # Span a page-table boundary, then check the 256 MiB process limit.
    map 4194304
    test %rax, %rax
    js fail
    movb $7, 4194303(%rax)
    cmpb $7, 4194303(%rax)
    jne fail
    # The arena grew for large static programs: 16 MiB must fit and work.
    map 16777216
    test %rax, %rax
    js fail
    movb $7, 16777215(%rax)
    cmpb $7, 16777215(%rax)
    jne fail
    # The arena is 65536 pages: one page past the cap is ENOMEM, and a
    # whole-arena map cannot fit beside these mappings (first-fit hole
    # search failure is EINVAL in kui's mmap contract).
    map 268439552
    cmp $-12, %rax
    jne fail
    map 268435456
    cmp $-22, %rax
    jne fail
    map 4096, 7
    cmp $-22, %rax
    jne fail
    cmpq $1, (%rsp)
    je pass
    map 4096, 1
    test %rax, %rax
    js fail
    movb $4, (%rax)  # Expected user-mode page fault.
fail:
    mov $1, %edi
    jmp exit
pass:
    xor %edi, %edi
exit:
    mov $60, %eax
    syscall
