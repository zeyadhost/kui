#include "linux-entry.h"

int program(long argc, char **argv) {
    long spec[2] = {0, 0};
    if (argc != 2 || !argv[1][0]) return 2;
    for (char *p = argv[1]; *p; p++) {
        if (*p < '0' || *p > '9') return 2;
        spec[0] = spec[0] * 10 + (*p - '0');
        if (spec[0] > 86400) return 2;
    }
    return call(35, (long)spec, 0, 0) != 0;
}
