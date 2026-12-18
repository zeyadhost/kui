// All descriptors belong to this unprivileged Terminal job. One deadline
// includes connect, short TCP writes, and every fragment of the response.
#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static int64_t millis(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) return -1;
    return t.tv_sec * 1000LL + t.tv_nsec / 1000000;
}

static int64_t deadline;

static int wait_ready(int fd, short events) {
    int64_t now = millis();
    if (now < 0 || now >= deadline) return -ETIMEDOUT;
    struct pollfd p = {.fd = fd, .events = events};
    int n = poll(&p, 1, deadline - now);
    return n < 0 ? -errno : n == 0 ? -ETIMEDOUT : 0;
}

static int send_request(int fd, struct sockaddr_in *dest, const uint8_t *data, size_t size) {
    if (connect(fd, (void *)dest, sizeof *dest)) {
        if (errno != EINPROGRESS) return -errno;
        int rc = wait_ready(fd, POLLOUT);
        if (rc) return rc;
        int error;
        socklen_t len = sizeof error;
        if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &len)) return -errno;
        if (error) return -error;
    }
    while (size) {
        int rc = wait_ready(fd, POLLOUT);
        if (rc) return rc;
        ssize_t n = write(fd, data, size);
        if (n <= 0) return n ? -errno : -EPIPE;
        data += n;
        size -= n;
    }
    return 0;
}

int ipp_post(uint32_t ip, uint16_t port, const uint8_t *data, size_t size, int timeout_ms) {
    struct sockaddr_in dest = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(ip),
                               .sin_port = htons(port)};
    deadline = millis() + timeout_ms;
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
    if (fd < 0) return -errno;
    int rc = send_request(fd, &dest, data, size);
    if (rc) close(fd);
    return rc ? rc : fd;
}

ssize_t ipp_read(int fd, uint8_t *data, size_t size) {
    int rc = wait_ready(fd, POLLIN);
    if (rc) return rc;
    ssize_t n = read(fd, data, size);
    return n < 0 ? -errno : n;
}
