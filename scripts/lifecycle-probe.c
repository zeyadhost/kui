#include "linux-entry.h"

static long sys(long nr, long a, long b, long c, long d, long e) {
    register long r10 __asm__("r10") = d, r8 __asm__("r8") = e, r9 __asm__("r9") = 0;
    long result;
    __asm__ volatile("syscall"
                     : "=a"(result)
                     : "a"(nr), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory");
    return result;
}
#define CHECK(x)                                                                               \
    do {                                                                                       \
        if (!(x))                                                                              \
            return __LINE__;                                                                   \
    } while (0)
static volatile int caught, running = 1;
static volatile long thread_value, main_pid;
static long tls = 1234, main_tls = 789;
static char stack[8192] __attribute__((aligned(16)));
static int have_avx;
static int avx_enabled(void) {
    unsigned a, b, c, d;
    __asm__ volatile("cpuid" : "=a"(a), "=b"(b), "=c"(c), "=d"(d) : "a"(1));
    return (c & 0x18000000) == 0x18000000;
}
static long high_half(void) {
    long value;
    __asm__ volatile("vextractf128 $1,%%ymm14,%%xmm13; vmovq %%xmm13,%0" : "=r"(value));
    return value;
}
static long vector_value(void) {
    long value;
    __asm__ volatile("movq %%xmm15,%0" : "=r"(value));
    return value;
}
static void handler(int sig) {
    if (have_avx) __asm__ volatile("vxorps %ymm14,%ymm14,%ymm14");
    __asm__ volatile("pxor %xmm15,%xmm15; fninit");
    caught = sig;
}
extern void restore(void);
extern long start_thread(long flags, void *sp, long unused, volatile int *tid, long *base);
__asm__(".text\nrestore: mov $15,%eax; syscall; ud2\n"
        "start_thread: mov %rcx,%r10; mov $56,%eax; syscall; test %rax,%rax; jnz 1f;"
        "call thread_body; xor %edi,%edi; mov $60,%eax; syscall; ud2; 1: ret\n");
void thread_body(void) {
    long val;
    __asm__ volatile("mov %%fs:0,%0" : "=r"(val));
    if (call(39, 0, 0, 0) == main_pid && call(186, 0, 0, 0) != main_pid)
        thread_value = val;
}
int program(long argc, char **argv) {
    have_avx = avx_enabled();
    if (have_avx) {
        CHECK(high_half() == 0);
        long lane[4] = {1, 2, 123456, 4};
        __asm__ volatile("vmovdqu %0,%%ymm14" :: "m"(lane));
    }
    CHECK(vector_value() == 0);
    long number = 123456;
    __asm__ volatile("movq %0,%%xmm15; fildq %0" ::"m"(number));
    main_pid = call(39, 0, 0, 0);
    int status = 0, pipe[2], priority = 0;
    CHECK(call(141, 0, 0, 10) == 0 && call(140, 0, 0, 0) == 10);
    CHECK(call(144, 0, 3, (long)&priority) == 0 && call(145, 0, 0, 0) == 3);
    long act[] = {(long)handler, 0x04000000, (long)restore, 0};
    CHECK(sys(13, 10, (long)act, 0, 8, 0) == 0);
    CHECK(call(62, main_pid, 10, 0) == 0 && caught == 10);
    CHECK(vector_value() == number);
    CHECK(!have_avx || high_half() == number);
    CHECK(call(62, 1, 9, 0) == -3);
    CHECK(call(22, (long)pipe, 0, 0) == 0);
    volatile long *shared = (void *)sys(9, 0, 4096, 3, 0x21, -1);
    volatile long *private = (void *)sys(9, 0, 8192, 3, 0x22, -1);
    CHECK((long)shared > 0 && (long)private > 0);
    *private = 91;
    *shared = 11;
    long queue = call(68, 0, 0600, 0);
    struct {
        long type, value;
    } msg = {2, 73};
    CHECK(queue > 0 && sys(70, queue, (long)&msg, 8, 0, 04000) == -42);
    long child = call(57, 0, 0, 0);
    CHECK(child >= 0);
    if (!child) {
        CHECK(vector_value() == 123456);
        CHECK(!have_avx || high_half() == number);
        if (have_avx) __asm__ volatile("vxorps %ymm14,%ymm14,%ymm14");
        __asm__ volatile("pxor %xmm15,%xmm15; fninit");
        CHECK(call(110, 0, 0, 0) == main_pid && *private == 91 && *shared == 11);
        CHECK(sys(69, queue, (long)&msg, 8, 0, 0) == 0);
        *private = 33;
        private[512] = 12;
        *shared = 42;
        CHECK(call(3, pipe[0], 0, 0) == 0 && call(33, pipe[1], 1, 0) == 1);
        CHECK(call(1, 1, (long)"C", 1) == 1);
        return 37;
    }
    msg.value = 0;
    CHECK(sys(70, queue, (long)&msg, 4, 2, 0) == -7);
    CHECK(sys(70, queue, (long)&msg, 8, -2, 0) == 8 && msg.value == 73);
    CHECK(call(71, queue, 0, 0) == 0 && sys(70, queue, (long)&msg, 8, 0, 0) == -43);
    char c;
    CHECK(call(3, pipe[1], 0, 0) == 0 && call(0, pipe[0], (long)&c, 1) == 1 && c == 'C');
    CHECK(call(0, pipe[0], (long)&c, 1) == 0);
    CHECK(sys(61, child, 1, 0, 0, 0) == -14);
    CHECK(sys(61, child, (long)&status, 0, 0, 0) == child && status == (37 << 8));
    CHECK(sys(61, child, 0, 0, 0, 0) == -10);
    long restored;
    __asm__ volatile("fistpq %0" : "=m"(restored));
    CHECK(restored == number && vector_value() == number);
    CHECK(!have_avx || high_half() == number);
    CHECK(*shared == 42 && *private == 91 && private[512] == 0);
    *private = 67;
    CHECK(*private == 67);
    // Deliver a caught signal to a different process while it is asleep.
    *shared = 0;
    child = call(57, 0, 0, 0);
    if (!child) {
        caught = 0;
        long delay[2] = {1, 0};
        *shared = 1;
        long result = call(35, (long)delay, 0, 0);
        CHECK(caught == 10 && result == -4);
        return 0;
    }
    CHECK(child > 0);
    while (!*shared)
        call(24, 0, 0, 0);
    // Allow a timer preemption between the readiness store and nanosleep.
    call(24, 0, 0, 0);
    CHECK(call(62, child, 10, 0) == 0);
    CHECK(sys(61, -1, (long)&status, 0, 0, 0) == child && status == 0);
    child = call(57, 0, 0, 0);
    if (!child)
        for (;;)
            __asm__ volatile("pause");
    CHECK(child > 0 && sys(61, child, 0, 1, 0, 0) == 0);
    CHECK(call(62, child, 15, 0) == 0);
    CHECK(sys(61, -1, (long)&status, 0, 0, 0) == child && status == 15);
    CHECK(call(158, 0x1002, (long)&main_tls, 0) == 0);
    CHECK(start_thread(0x290900, stack + sizeof stack, 0, &running, &tls) > 0);
    while (running) {
        long n = sys(202, (long)&running, 0, 1, 0, 0);
        CHECK(n == 0 || n == -11);
    }
    long val;
    __asm__ volatile("mov %%fs:0,%0" : "=r"(val));
    CHECK(thread_value == 1234 && val == 789);
    return 0;
}
