#include "linux-entry.h"

int program(long argc, char **argv) {
    for (long i = 1; i < argc; i++) {
        if (i > 1 && call(1, 1, (long)" ", 1) != 1) return 1;
        long n = 0;
        while (argv[i][n]) n++;
        if (call(1, 1, (long)argv[i], n) != n) return 1;
    }
    return call(1, 1, (long)"\n", 1) != 1;
}
