#include "linux-entry.h"

static int print(const char *text, long size) {
    while (size > 0) {
        long n = call(1, 1, (long)text, size);
        if (n <= 0) return 0;
        text += n;
        size -= n;
    }
    return 1;
}

/* Keep whole lines around the gap when possible. Long records still get
   a bounded preview, even if the file contains no newline. */
static int preview(long fd) {
    char buf[128];
    long size = call(8, fd, 0, 2);
    if (size < 0 || call(8, fd, 0, 0) != 0) return 0;
    long n = call(0, fd, (long)buf, sizeof(buf));
    if (n < 0) return 0;
    if (size <= 256) {
        if (!print(buf, n)) return 0;
        n = call(0, fd, (long)buf, sizeof(buf));
        return n >= 0 && print(buf, n);
    }
    long end = n;
    while (end && buf[end - 1] != '\n') end--;
    if (!print(buf, end ? end : n) || !print("\n...\n", 5)) return 0;
    if (call(8, fd, -128, 2) < 0) return 0;
    n = call(0, fd, (long)buf, sizeof(buf));
    if (n < 0) return 0;
    long start = 0;
    while (start < n && buf[start] != '\n') start++;
    if (start + 1 < n) start++;
    else start = 0;
    return print(buf + start, n - start);
}

int program(long argc, char **argv) {
    if (argc == 1) {
        static const char message[] = "Hello from a Linux ELF\n";
        return call(39, 0, 0, 0) <= 0 || !print(message, sizeof(message) - 1);
    }
    if (argc != 2) return 1;
    long fd = call(2, (long)argv[1], 0, 0);
    if (fd < 0) return 1;
    int ok = preview(fd);
    return call(3, fd, 0, 0) != 0 || !ok;
}
