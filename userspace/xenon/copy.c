#include "user.h"

static int run(const char *args, unsigned long len) {
    char buf[4096];
    return copy_stream(0, 1, buf, sizeof(buf));
}
