#include "../userspace/stream.h"

int program(long argc, char **argv) {
    for (long i = 1; i < argc; i++) {
        if (i > 1 && write_all(1, " ", 1) != 0) return 1;
        long n = 0;
        while (argv[i][n]) n++;
        if (write_all(1, argv[i], n) != 0) return 1;
    }
    return write_all(1, "\n", 1) != 0;
}
