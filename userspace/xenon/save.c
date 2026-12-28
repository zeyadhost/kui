#include "user.h"

static int run(const char *path, unsigned long len) {
    if (!len)
        return EINVAL;
    long fd = call(SYS_OPEN, (long)path, 0xc1, 0); // WRONLY | CREAT | EXCL
    if (fd < 0)
        return -fd;
    char buf[4096];
    int error = copy_stream(0, fd, buf, sizeof(buf));
    // Close commits the file. Exit without closing on any transfer error.
    if (error)
        return error;
    return -call(SYS_CLOSE, fd, 0, 0);
}
