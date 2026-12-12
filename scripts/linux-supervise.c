/* Bounded userspace supervision for a noninteractive /bin command. */
#include "linux-entry.h"
static int relay(int fd, const char *s, long n) {
    while (n > 0) {
        long sent = call(1, fd, (long)s, n);
        if (sent == -4)
            continue;
        if (sent <= 0)
            return -1;
        s += sent;
        n -= sent;
    }
    return 0;
}
static long wait_one(long pid, int *status) {
    register long usage __asm__("r10") = 0;
    long ret;
    __asm__ volatile("syscall"
                     : "=a"(ret)
                     : "a"(61), "D"(pid), "S"(status), "d"(0), "r"(usage)
                     : "rcx", "r11", "memory");
    return ret;
}
int program(long argc, char **argv) {
    if (argc < 2) {
        const char help[] = "usage: supervise /bin/PROGRAM [ARGS...]\n";
        relay(2, help, sizeof(help) - 1);
        return 2;
    }
    for (int attempt = 0; attempt < 3; attempt++) {
        int p[2];
        if (call(22, (long)p, 0, 0))
            return 125;
        long child = call(57, 0, 0, 0);
        if (child < 0)
            return 125;
        if (!child) {
            call(3, p[0], 0, 0);
            if (call(33, p[1], 1, 0) != 1 || call(33, p[1], 2, 0) != 2)
                return 125;
            if (p[1] > 2)
                call(3, p[1], 0, 0);
#ifdef KUI_SELFTEST
            if (!attempt)
                __asm__ volatile("ud2");
#endif
            call(59, (long)argv[1], (long)&argv[1], 0);
            return 127;
        }
        call(3, p[1], 0, 0);
        char bytes[128];
        long n;
        while ((n = call(0, p[0], (long)bytes, sizeof(bytes))) > 0) {
            if (relay(1, bytes, n))
                break;
        }
        call(3, p[0], 0, 0);
        int status = 0;
        if (wait_one(child, &status) != child || n != 0)
            return 125;
        if (!status)
            return 0;
        int code = status & 127 ? 128 + (status & 127) : status >> 8;
        if (code == 127 || attempt == 2)
            return code;
        const char retry[] = "supervise: restarting child\n";
        relay(2, retry, sizeof(retry) - 1);
    }
    return 125;
}
