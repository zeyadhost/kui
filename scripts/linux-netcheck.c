/* Exercise both transports against an explicit echo port on the QEMU host. */
#include "linux-entry.h"

static int echo(int type, unsigned port) {
    unsigned char addr[16] = {2, 0, port >> 8, port, 10, 0, 2, 2};
    static const char msg[] = "kui echo";
    char reply[sizeof(msg)];
    long fd = call(41, 2, type, 0);
    if (fd < 0) return 1;
    int failed = call(42, fd, (long)addr, sizeof(addr)) < 0 ||
                 call(1, fd, (long)msg, sizeof(msg)) != sizeof(msg);
    long got = 0;
    while (!failed && got < sizeof(msg)) {
        long n = call(0, fd, (long)reply + got, sizeof(msg) - got);
        if (n <= 0) failed = 1;
        else got += n;
    }
    for (long i = 0; i < got; i++) if (reply[i] != msg[i]) failed = 1;
    call(3, fd, 0, 0);
    return failed;
}
int program(long argc, char **argv) {
    unsigned port = 0;
    if (argc == 2) {
        for (char *p = argv[1]; *p; p++) {
            if (*p < '0' || *p > '9') return 2;
            port = port * 10 + *p - '0';
            if (port > 65535) return 2;
        }
    }
    if (port == 0) {
        static const char usage[] = "usage: netcheck QEMU_HOST_ECHO_PORT\n";
        call(1, 2, (long)usage, sizeof(usage) - 1);
        return 2;
    }
    if (echo(1, port)) { call(1, 2, (long)"TCP echo failed\n", 16); return 1; }
    if (echo(2, port)) { call(1, 2, (long)"UDP echo failed\n", 16); return 1; }
    static const char ok[] = "TCP and UDP echo ok\n";
    call(1, 1, (long)ok, sizeof(ok) - 1);
    return 0;
}
