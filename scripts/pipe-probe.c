#include "linux-entry.h"

#define CHECK(expr) do { if (!(expr)) return __LINE__; } while (0)
#define READ(fd) call(0, fd, (long)buf, sizeof(buf))
#define WRITE(fd) call(1, fd, (long)buf, sizeof(buf))
#define CLOSE(fd) call(3, fd, 0, 0)

int program(long argc, char **argv) {
    char buf[256] = {0};
    int fds[2];
    if (argc == 2) {
        switch (argv[1][0]) {
        case 'f':
            __asm__ volatile("ud2");
            return 1;
        case 's':
            for (;;) __asm__ volatile("pause");
        case 'r':
            CHECK(READ(0) == 0);
            return 0;
        case 'w':
            for (int i = 0; i < 16; i++) CHECK(WRITE(1) == sizeof(buf));
            CHECK(WRITE(1) == -32);
            return 0;
        case 'b': {
            CHECK(call(2, (long)"/data/sample.bin", 0, 0) == -2);
            long n, total = 0;
            while ((n = READ(0)) > 0) {
                for (long i = 0; i < n; i++, total++)
                    CHECK(buf[i] == (total == 8192 ? '\n' : (total % 2 ? 0 : 'B')));
            }
            CHECK(n == 0 && total == 8193);
            return 0;
        }
        default: return 1;
        }
    }
    CHECK(call(293, (long)fds, 1, 0) == -22);
    for (int i = 0; i < 40; i++) CHECK(call(22, -1, 0, 0) == -14);
    CHECK(call(293, (long)fds, 0x80800, 0) == 0);
    CHECK(fds[0] == 3 && fds[1] == 4);
    CHECK(READ(3) == -11 && READ(4) == -9 && WRITE(3) == -9);
    CHECK(call(8, 3, 0, 0) == -29);
    CHECK(call(1, 4, -1, 2) == -14);
    buf[0] = 'X';
    CHECK(WRITE(4) == sizeof(buf));
    CHECK(call(0, 3, -1, 2) == -14);
    CHECK(CLOSE(4) == 0);
    buf[0] = 0;
    CHECK(READ(3) == sizeof(buf) && buf[0] == 'X');
    CHECK(READ(3) == 0 && CLOSE(3) == 0);
    CHECK(call(22, (long)fds, 0, 0) == 0);
    CHECK(CLOSE(fds[0]) == 0 && WRITE(fds[1]) == -32);
    return 0;
}
