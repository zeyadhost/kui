// SPDX-License-Identifier: MIT
// Same bounded JSON, fixed-price and billing checks as /bin/monid. The lab
// has no libc, locale, filesystem or processes. Only the boot CPU calls this.
#include <ctype.h>
#include <stdint.h>
#include <string.h>
static int compare(const char *a, const char *b, size_t n) {
    while (n--) {
        if (*a != *b)
            return 1;
        if (!*a++)
            break;
        ++b;
    }
    return 0;
}
static const char *find_char(const char *s, int c) {
    do {
        if (*s == c)
            return s;
    } while (*s++);
    return NULL;
}
#undef strchr
#undef memchr
#undef isdigit
#undef isxdigit
#undef tolower
#define isdigit(c) ((unsigned)(c) - '0' < 10u)
#define tolower(c) ((int)(c) | 32)
#define isxdigit(c) (isdigit(c) || (unsigned)tolower(c) - 'a' < 6u)
#define strcmp(a, b) compare(a, b, SIZE_MAX)
#define strncmp compare
#define strchr find_char
static const void *find_zero(const void *data, int c, size_t len) {
    const unsigned char *p = data;
    for (size_t i = 0; i < len; ++i)
        if (p[i] == c)
            return p + i;
    return NULL;
}
#define memchr find_zero
#define MONID_LAB
#include "../../../userspace/monid.h"
_Static_assert(CALL_USD_MICRO == 2000 && BOOT_USD_MICRO == 10000, "review lab reservations");

static unsigned version(void) {
    int output = field(0, "output");
    int releases = field(output, "releases");
    if (releases < 0)
        releases = field(field(output, "data"), "releases");
    if (releases < 0 || nodes[releases].kind != '[' || nodes[releases].end <= releases + 1)
        return 0;
    const char *tag = strfield(releases + 1, "tag_name");
    if (!tag || strncmp(tag, "v0.", 3))
        return 0;
    tag += 3;
    unsigned value = 0;
    for (int i = 0; i < 2; ++i) {
        if (!isdigit(*tag))
            return 0;
        unsigned n = *tag++ - '0';
        if (isdigit(*tag)) {
            if (!n)
                return 0;
            n = n * 10 + (*tag++ - '0');
        }
        if (n > 15 || *tag++ != (i ? 0 : '.'))
            return 0;
        value = 16 * value + n;
    }
    return value;
}

int monid_decode(int inspect, int status, const unsigned char *data, size_t len, unsigned *out) {
    struct charge cost = {0};
    // collect() rejects NUL. Its memcpy and this wipe never need libc.
    reply.len = 0;
    reply.error = DONE;
    int ok = collect(data, len) && decode(inspect ? INSPECT : RUN, status, "litescrape",
                                          "/github/releases", &cost) == DONE;
    if (ok) {
        out[0] = cost.micros;
        out[1] = cost.billed;
        out[2] = inspect ? 0 : version();
    }
    volatile char *p = reply.data;
    for (size_t i = 0; i < reply.len; ++i)
        p[i] = 0;
    return ok;
}
