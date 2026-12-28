#include "../userspace/stream.h"

/* Only this pipeline stage gets the file grant. */
int program(long argc, char **argv) {
    if (argc > 2) return 2;
    long fd = argc == 1 ? 0 : call(SYS_OPEN, (long)argv[1], 0, 0);
    if (fd < 0) return 1;
    char buf[512];
    int error = copy_stream(fd, 1, buf, sizeof(buf));
    return call(SYS_CLOSE, fd, 0, 0) != 0 || error;
}
