#include "user.h"

static int run(const char *args, unsigned long len) {
    int error = write_all(1, args, len);
    return error ? error : write_all(1, "\n", 1);
}
