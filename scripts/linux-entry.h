/* Standalone x86-64 Linux ABI, no host C runtime. */
__asm__(".global _start\n_start:\nmov (%rsp),%rdi\nlea 8(%rsp),%rsi\n"
        "call program\nmov %eax,%edi\nmov $60,%eax\nsyscall\n");

static long call(long nr, long a, long b, long c) {
    long ret;
    __asm__ volatile("syscall" : "=a"(ret) : "a"(nr), "D"(a), "S"(b), "d"(c)
                     : "rcx", "r11", "memory");
    return ret;
}
