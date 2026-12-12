#include "linux-entry.h"

static int wait_child(long child, long options, int expected) {
    register long usage __asm__("r10") = 0;
    long ret;
    int status = -1;
    __asm__ volatile("syscall"
                     : "=a"(ret)
                     : "a"(61), "D"(child), "S"(&status), "d"(options), "r"(usage)
                     : "rcx", "r11", "memory");
    return ret == child && status == expected;
}
static int pty_checks(void) {
    unsigned char term[36], buf[32];
    int lock = 0, id = -1;
    long m = call(2, (long)"/dev/ptmx", 2 | 0x100, 0);
    if (m < 0 || call(16, m, 0x80045430, (long)&id) || id < 0)
        return 10;
    if (call(16, m, 0x5441, 2) != -5 || call(16, m, 0x40045431, (long)&lock))
        return 11;
    long s = call(16, m, 0x5441, 2);
    if (s < 0 || call(16, s, 0x5401, (long)term) || (term[12] & 10) != 10)
        return 12;
    unsigned short size[] = {32, 99, 0, 0};
    if (call(16, m, 0x5414, (long)size))
        return 13;
    size[0] = size[1] = 0;
    if (call(16, s, 0x5413, (long)size) || size[0] != 32 || size[1] != 99)
        return 14;
    if (call(1, m, (long)"hi\r", 3) != 3 || call(0, s, (long)buf, 8) != 3 || buf[2] != '\n')
        return 15;
    if (call(0, m, (long)buf, 16) != 4 || buf[2] != '\r' || buf[3] != '\n')
        return 16;
    term[12] = term[0] = term[1] = term[4] = 0;
    term[22] = 0;
    term[23] = 1;
    if (call(16, s, 0x5402, (long)term))
        return 17;
    long child = call(57, 0, 0, 0);
    if (child < 0)
        return 18;
    if (!child) {
        if (call(3, m, 0, 0))
            return 19;
        long pid = call(39, 0, 0, 0);
        if (call(109, 0, 0, 0) || call(111, 0, 0, 0) != pid || call(121, 0, 0, 0) != pid)
            return 20;
        if (call(62, pid, 19, 0))
            return 26;
        if (call(0, s, (long)buf, 1) != 1 || buf[0] != 3)
            return 21;
        if (call(1, s, (long)"ok", 2) != 2)
            return 22;
        call(60, 0, 0, 0);
    }
    if (!wait_child(child, 2, (19 << 8) | 0x7f) || call(62, -child, 18, 0) ||
        !wait_child(child, 8, 0xffff))
        return 27;
    if (call(3, s, 0, 0) || call(1, m, (long)"\3", 1) != 1)
        return 23;
    if (call(0, m, (long)buf, 16) != 2 || buf[0] != 'o' || buf[1] != 'k' || !wait_child(child, 0, 0))
        return 24;
    if (call(0, m, (long)buf, 1) != -5 || call(3, m, 0, 0))
        return 25;
    return 0;
}

int program(long argc, char **argv) {
    int err = pty_checks();
    if (err)
        return err;
    unsigned short size[4];
    char buf[128];
    // No shell authority, even with the same syscall number.
    if (call(0x4b01, 4, 0, 0) != -38)
        return 1;
    if (call(0, 0, (long)buf, 2) != 2 || buf[0] != 'a' || buf[1] != 'b')
        return 2;
    if (call(0, 0, (long)buf, 2) != 1 || buf[0] != '\n')
        return 3;
    if (call(16, 1, 0x5413, (long)size) || size[0] != 21 || size[1] != 80)
        return 4;
    for (int i = 0; i < sizeof(buf); i++)
        buf[i] = i;
    for (int i = 0; i < 640; i++)
        if (call(1, 1 + (i & 1), (long)buf, sizeof(buf)) != sizeof(buf))
            return 5;
    if (call(0, 0, (long)buf, sizeof(buf)) != 0)
        return 6;
    if (call(3, 0, 0, 0) || call(0, 0, (long)buf, 1) != -9)
        return 7;
    return 0;
}
