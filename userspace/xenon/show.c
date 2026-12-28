#include "user.h"

static int run(const char *path, unsigned long len) {
    if (!len)
        return EINVAL;
    long fd = call(SYS_OPEN, (long)path, 0, 0);
    if (fd < 0)
        return -fd;
    char buf[4096];
    int error = copy_stream(fd, 1, buf, sizeof(buf));
    long result = call(SYS_CLOSE, fd, 0, 0);
    return error ? error : -result;
}
