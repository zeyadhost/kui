/* Verify libc startup and filesystem behavior through the public Linux ABI. */
#include <fcntl.h>
#include <sys/auxv.h>
#include <sys/stat.h>
#include <unistd.h>
#include <string.h>

#define CHECK(test) do { if (!(test)) return __LINE__; } while (0)
static _Thread_local volatile unsigned initialized = 37;
static _Thread_local volatile unsigned empty;
int main(void) {
    CHECK(getauxval(AT_PHDR) && getauxval(AT_PHNUM) && getauxval(AT_PHENT) == 56);
    CHECK(initialized == 37 && !empty);
    empty = 42;
    CHECK(empty == 42);
    int dir = open("/tmp", O_DIRECTORY | O_RDONLY);
    CHECK(dir >= 0);
    int fd = openat(dir, "test", O_CREAT | O_RDWR | O_TRUNC, 0600);
    CHECK(fd >= 0);
    CHECK(write(fd, "abc", 3) == 3);
    int other = fcntl(fd, F_DUPFD_CLOEXEC, 9);
    CHECK(other == 9 && fcntl(other, F_GETFD) == FD_CLOEXEC);
    CHECK(lseek(other, 0, SEEK_SET) == 0);
    CHECK(pwrite(fd, "x", 1, 1) == 1);
    char buf[3];
    CHECK(read(fd, buf, 2) == 2 && !memcmp(buf, "ax", 2));
    CHECK(lseek(other, 0, SEEK_CUR) == 2);
    CHECK(unlinkat(dir, "test", 0) == 0);
    CHECK(pread(other, buf, 3, 0) == 3 && !memcmp(buf, "axc", 3));
    CHECK(close(other) == 0 && close(fd) == 0 && close(dir) == 0);
    return 0;
}
