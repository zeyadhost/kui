#include "user.h"

static int run(const char *path, unsigned long len) {
    if (!len)
        return EINVAL;
    long fd = syscall(SYS_OPEN, (long)path, 0, 0);
    if (fd < 0)
        return -fd;
    int error = copy_stream(fd, 1);
    long result = syscall(SYS_CLOSE, fd, 0, 0);
    return error ? error : -result;
}
