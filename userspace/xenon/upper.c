#include "user.h"

static int run(const char *args, unsigned long len) {
    // Interactive mode reads one canonical PTY line. A pipe supplies "-".
    if (len && (len != 1 || args[0] != '-'))
        return EINVAL;
    char buf[1024];
    do {
        long n = syscall(SYS_READ, 0, (long)buf, sizeof(buf));
        if (n <= 0)
            return -n;
        for (long i = 0; i < n; i++) {
            if (buf[i] >= 'a' && buf[i] <= 'z')
                buf[i] -= 'a' - 'A';
        }
        int error = write_all(1, buf, n);
        if (error)
            return error;
    } while (len);
    return 0;
}
