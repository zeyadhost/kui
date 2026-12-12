#include "linux-entry.h"

/* Only this pipeline stage gets the file grant. */
int program(long argc, char **argv) {
    if (argc > 2) return 2;
    long fd = argc == 1 ? 0 : call(2, (long)argv[1], 0, 0);
    if (fd < 0) return 1;
    char buf[512];
    for (;;) {
        long n = call(0, fd, (long)buf, sizeof(buf));
        if (n < 0) return 1;
        if (!n) break;
        for (long sent = 0; sent < n;) {
            long wrote = call(1, 1, (long)(buf + sent), n - sent);
            if (wrote <= 0) return 1;
            sent += wrote;
        }
    }
    return call(3, fd, 0, 0) != 0;
}
