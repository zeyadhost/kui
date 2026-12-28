// Freestanding PPC64 ELFv2 entry and system calls for the bundled programs.
#pragma once

enum {
    SYS_EXIT = 1,
    SYS_READ = 3,
    SYS_WRITE = 4,
    SYS_OPEN = 5,
    SYS_CLOSE = 6,
    EIO = 5,
    EINVAL = 22,
};

// The kernel preserves all registers except r3 and CR0.SO. Convert positive
// errno with SO set to a negative result before C code can change CR0.
static inline long call(long number, long a, long b, long c) {
    register long r0 __asm__("r0") = number;
    register long r3 __asm__("r3") = a;
    register long r4 __asm__("r4") = b;
    register long r5 __asm__("r5") = c;
    __asm__ volatile("sc\n\tbns 1f\n\tneg %0,%0\n1:"
                     : "+r"(r3)
                     : "r"(r0), "r"(r4), "r"(r5)
                     : "cr0", "memory");
    return r3;
}

// Programs return zero or a positive errno as their exit status.
static int run(const char *args, unsigned long len);

_Noreturn void _start(const char *args, unsigned long len) {
    call(SYS_EXIT, run(args, len), 0, 0);
    __builtin_unreachable();
}

#include "../stream.h"
