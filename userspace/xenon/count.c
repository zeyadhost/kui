#include "user.h"

static int run(const char *args, unsigned long len) {
    if (!len)
        return EINVAL;
    unsigned limit = 0;
    for (unsigned long i = 0; i < len; i++) {
        unsigned digit = args[i] - '0';
        if (digit > 9)
            return EINVAL;
        limit = limit * 10 + digit;
        if (limit > 10000)
            return EINVAL;
    }

    // Batch lines because the kernel yields to the shell on each syscall.
    char buf[4096];
    unsigned used = 0;
    for (unsigned i = 1; i <= limit; i++) {
        char digits[5];
        unsigned n = 0;
        for (unsigned value = i; value; value /= 10)
            digits[n++] = '0' + value % 10;
        while (n)
            buf[used++] = digits[--n];
        buf[used++] = '\n';
        if (sizeof(buf) - used < sizeof(digits) + 1) {
            int error = write_all(1, buf, used);
            if (error)
                return error;
            used = 0;
        }
    }
    return write_all(1, buf, used);
}
