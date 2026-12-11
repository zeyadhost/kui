use core::arch::global_asm;

global_asm!(r#"
    .pushsection .text.kui_user,"ax",@progbits
    .global kui_stopwatch_start, kui_stopwatch_end
    kui_stopwatch_start:
        // R12 holds saved milliseconds, R13 the interval start, R14 the running flag.
        // Fresh processes receive zeroed registers from the loader.
    1:
        mov eax, {command}
        int 0x80
        cmp eax, {test_fault}
        je 6f
        mov r15, rax
        mov eax, {time}
        int 0x80
        cmp r15d, 1
        jne 2f
        test r14d, r14d
        jnz 4f
        mov r13, rax
        mov r14d, 1
        jmp 4f
    2:
        cmp r15d, 2
        jne 3f
        test r14d, r14d
        jz 4f
        mov rdi, rax
        sub rdi, r13
        add r12, rdi
        xor r14d, r14d
        jmp 4f
    3:
        cmp r15d, 3
        jne 4f
        xor r12d, r12d
        mov r13, rax
    4:
        mov rdi, r12
        test r14d, r14d
        jz 5f
        sub rax, r13
        add rdi, rax
    5:
        mov rsi, r14
        mov eax, {report}
        int 0x80
        mov eax, {yield_cpu}
        int 0x80
        jmp 1b
    6:
        ud2
    kui_stopwatch_end:
    .popsection
"#,
    command = const super::SYS_STOPWATCH_COMMAND,
    time = const super::SYS_MONOTONIC_MS,
    report = const super::SYS_STOPWATCH_REPORT,
    yield_cpu = const super::SYS_YIELD,
    test_fault = const super::STOPWATCH_TEST_FAULT,
);
