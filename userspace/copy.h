#ifndef KUI_COPY_H
#define KUI_COPY_H

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

/* Publish a complete file by same-directory rename. Preserve the old file on
   short writes or failed sync. The caller owns the directory permissions. */
static int copy_file(const char *source, const char *target, int executable) {
    char temp[256];
    if (snprintf(temp, sizeof temp, "%s.%ld.tmp", target, (long)getpid()) >= (int)sizeof temp) {
        errno = ENAMETOOLONG;
        return -1;
    }
    int in = open(source, O_RDONLY);
    if (in < 0) return -1;
    int out = open(temp, O_CREAT | O_EXCL | O_WRONLY, 0600);
    if (out < 0) {
        int error = errno;
        close(in);
        errno = error;
        return -1;
    }
#ifdef KUI_PACKAGE
    br_sha256_context hash;
    br_sha256_init(&hash);
#endif
    unsigned char data[4096];
    long total = 0;
    for (;;) {
        ssize_t n = read(in, data, sizeof data);
        if (n < 0) goto error;
        if (executable && !total && (n < 64 || data[0] != 127 || data[1] != 'E' ||
            data[2] != 'L' || data[3] != 'F' || data[4] != 2 || data[5] != 1 ||
            (data[16] != 2 && data[16] != 3) || data[17] || data[18] != 62 || data[19])) {
            errno = ENOEXEC;
            goto error;
        }
        if (!n) break;
        for (ssize_t off = 0; off < n;) {
            ssize_t m = write(out, data + off, n - off);
            if (m <= 0) goto error;
            off += m;
        }
#ifdef KUI_PACKAGE
        br_sha256_update(&hash, data, n);
#endif
        total += n;
    }
#ifdef KUI_PACKAGE
    if (!verified(&hash, expected)) goto error;
#endif
    if (fchmod(out, executable ? 0755 : 0644) || fsync(out)) goto error;
    close(in);
    in = -1;
    int status = close(out);
    out = -1;
    if (!status && !rename(temp, target)) return 0;
error: {
        int error = errno;
        if (in >= 0) close(in);
        if (out >= 0) close(out);
        unlink(temp);
        errno = error;
        return -1;
    }
}
#endif
