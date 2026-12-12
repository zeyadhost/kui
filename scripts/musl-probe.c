/* Verify libc startup and filesystem behavior through the public Linux ABI. */
#include <errno.h>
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
    CHECK(fcntl(other, F_SETFL, O_APPEND) == 0);
    CHECK((fcntl(fd, F_GETFL) & (O_APPEND | O_ACCMODE)) == (O_APPEND | O_RDWR));
    CHECK(write(fd, "z", 1) == 1 && lseek(other, 0, SEEK_CUR) == 4);
    CHECK(fcntl(fd, F_GETFD) == 0 && fcntl(other, F_GETFD) == FD_CLOEXEC);
    CHECK(close(other) == 0 && close(fd) == 0 && close(dir) == 0);
    int ends[2];
    CHECK(pipe(ends) == 0);
    int copy = dup(ends[0]);
    CHECK(copy >= 0 && fcntl(copy, F_SETFL, O_NONBLOCK) == 0);
    CHECK((fcntl(ends[0], F_GETFL) & O_NONBLOCK) && !(fcntl(ends[1], F_GETFL) & O_NONBLOCK));
    CHECK(read(ends[0], buf, 1) == -1 && errno == EAGAIN);
    CHECK(fcntl(ends[0], F_SETFL, 0) == 0 && !(fcntl(copy, F_GETFL) & O_NONBLOCK));
    CHECK(close(ends[0]) == 0 && close(ends[1]) == 0 && close(copy) == 0);
    return 0;
}
