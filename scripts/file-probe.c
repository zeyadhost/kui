/* Independently linked x86-64 ELF. Return the failing source line to the guest. */
#include "linux-entry.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)
#define OPEN(path) call(2, (long)(path), 0, 0)
#define READ(fd, n) call(0, fd, (long)buf, n)
#define SEEK(fd, n, w) call(8, fd, n, w)
#define CLOSE(fd) call(3, fd, 0, 0)

int program(long argc, char **argv) {
    char buf[128];
    CHECK(call(2, -1, 0, 0) == -14);
    for (int i = 0; i < 128; i++) buf[i] = 'x';
    CHECK(OPEN(buf) == -36);
    CHECK(OPEN("/data/../server.log") == -2);
    CHECK(OPEN("/apps/linux-demo.oui") == -2);
    CHECK(OPEN(argv[2]) == -2);
    if (argc == 3) {
        CHECK(OPEN(argv[1]) == -2);
        return 0;
    }
    CHECK(call(2, (long)argv[1], 1, 0) == -30);
    CHECK(OPEN(argv[1]) == 3);
    CHECK(call(257, -100, (long)argv[1], 0) == 4);
    CHECK(call(0, 3, -1, 8) == -14);
    CHECK(READ(3, 4) == 4 && buf[0] == argv[3][0]);
    CHECK(SEEK(4, 0, 1) == 0 && SEEK(3, 0, 1) == 4);
    CHECK(SEEK(3, -5, 1) == -22 && SEEK(3, 0, 1) == 4);
    CHECK(call(1, 3, (long)buf, 1) == -9);
    CHECK(SEEK(3, -1, 2) > 0 && READ(3, 4) == 1 && buf[0] == '\n');
    CHECK(READ(3, 4) == 0);
    CHECK(CLOSE(3) == 0 && READ(3, 1) == -9 && CLOSE(3) == -9);
    CHECK(OPEN(argv[1]) == 3);
    long count = 0, n;
    while ((n = READ(3, sizeof(buf))) > 0) {
        if (argv[3][0] == 'B') {
            for (long i = 0; i < n; i++) {
                long pos = count + i;
                CHECK(buf[i] == (pos == 8192 ? '\n' : (pos % 2 ? 0 : 'B')));
            }
        }
        CHECK(call(1, 1, (long)buf, n) == n);
        count += n;
    }
    CHECK(n == 0 && count == SEEK(4, 0, 2));
    CHECK(CLOSE(0) == 0 && OPEN(argv[1]) == 0);
    CHECK(READ(0, 1) == 1 && buf[0] == argv[3][0]);
    return 0; /* leave open descriptors for exit cleanup */
}
