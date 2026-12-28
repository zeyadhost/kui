// Short writes and EOF have the same meaning on both native ABIs.
#pragma once

#ifdef __x86_64__
#include "../scripts/linux-entry.h"
enum { SYS_READ = 0, SYS_WRITE = 1, SYS_OPEN = 2, SYS_CLOSE = 3, EIO = 5 };
#endif

static inline int write_all(long fd, const char *p, long len) {
    while (len) {
        long n = call(SYS_WRITE, fd, (long)p, len);
        if (n < 0)
            return -n;
        if (n == 0 || n > len)
            return EIO;
        p += n;
        len -= n;
    }
    return 0;
}

static inline int copy_stream(long in, long out, char *buf, long size) {
    for (;;) {
        long n = call(SYS_READ, in, (long)buf, size);
        if (n <= 0)
            return -n;
        int error = write_all(out, buf, n);
        if (error)
            return error;
    }
}
