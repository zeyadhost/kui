#include "linux-entry.h"

int program(long argc, char **argv) {
    unsigned short size[4];
    char buf[128];
    // No shell authority, even with the same syscall number.
    if (call(0x4b01, 4, 0, 0) != -38) return 1;
    if (call(0, 0, (long)buf, 2) != 2 || buf[0] != 'a' || buf[1] != 'b') return 2;
    if (call(0, 0, (long)buf, 2) != 1 || buf[0] != '\n') return 3;
    if (call(16, 1, 0x5413, (long)size) || size[0] != 21 || size[1] != 80) return 4;
    for (int i = 0; i < sizeof(buf); i++) buf[i] = i;
    for (int i = 0; i < 640; i++)
        if (call(1, 1 + (i & 1), (long)buf, sizeof(buf)) != sizeof(buf)) return 5;
    if (call(0, 0, (long)buf, sizeof(buf)) != 0) return 6;
    if (call(3, 0, 0, 0) || call(0, 0, (long)buf, 1) != -9) return 7;
    return 0;
}
