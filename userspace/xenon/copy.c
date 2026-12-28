#include "user.h"

static int run(const char *args, unsigned long len) {
    return copy_stream(0, 1);
}
