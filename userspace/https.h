// Shared fetch and Gateway TLS 1.2 transport. One connection at a time.
#include <arpa/inet.h>
#include <bearssl.h>
#include <ctype.h>
#include <netdb.h>
#include <poll.h>
#include <resolv.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include "esp_at.h"

static br_ssl_client_context client;
static br_x509_minimal_context verify;
static br_sslio_context tls;
static unsigned char buffer[BR_SSL_BUFSIZE_BIDI], der[8192];
static br_x509_trust_anchor roots[256];
static size_t count;

struct authority {
    br_x509_decoder_context decoder;
    unsigned char dn[1024];
    size_t len;
};

static void subject(void *ctx, const void *data, size_t n) {
    struct authority *a = ctx;
    if (a->len + n <= sizeof a->dn)
        memcpy(a->dn + a->len, data, n);
    a->len += n;
}

static int load_roots(const char *path) {
#ifdef MONID_HOST
    FILE *f = fopen("roots.der", "rb");
#else
    FILE *f = fopen(path ? path : "/usr/share/roots.der", "rb");
#endif
    if (!f)
        return 0;
    while (count < 256) {
        size_t len;
        if (path) {
            len = fread(der, 1, sizeof der, f);
            if (!len || len == sizeof der)
                return 0;
        } else {
            int lo = fgetc(f);
            if (lo == EOF)
                break;
            int hi = fgetc(f);
            if (hi < 0)
                return 0;
            len = lo + 256 * hi;
            if (!len || len > sizeof der || fread(der, 1, len, f) != len)
                return 0;
        }
        struct authority *a = calloc(1, sizeof *a);
        if (!a)
            return 0;
        br_x509_decoder_init(&a->decoder, subject, a);
        br_x509_decoder_push(&a->decoder, der, len);
        br_x509_pkey *key = br_x509_decoder_get_pkey(&a->decoder);
        if (key && br_x509_decoder_isCA(&a->decoder) && a->len && a->len <= sizeof a->dn) {
            roots[count++] = (br_x509_trust_anchor){{a->dn, a->len}, BR_X509_TA_CA, *key};
        } else
            free(a);
        if (path)
            break;
    }
    int ok = !ferror(f) && count;
    fclose(f);
    return ok;
}

static int port_of(char *s, int def) {
    char *p = strchr(s, ':');
    if (!p)
        return def;
    *p++ = 0;
    char *end;
    long n = strtol(p, &end, 10);
    return !*end && n > 0 && n <= 65535 ? n : 0;
}

static int resolve(const char *host, char *server, struct in_addr *out) {
    if (!server) {
        struct addrinfo *result, hints = {.ai_family = AF_INET, .ai_socktype = SOCK_STREAM};
        if (getaddrinfo(host, NULL, &hints, &result))
            return 0;
        *out = ((struct sockaddr_in *)result->ai_addr)->sin_addr;
        freeaddrinfo(result);
        return 1;
    }
    char ns[64];
    if (strlen(server) >= sizeof ns)
        return 0;
    strcpy(ns, server);
    server = ns;
    int port = port_of(server, 53);
    struct sockaddr_in dns = {.sin_family = AF_INET, .sin_port = htons(port)};
    if (!port || inet_pton(AF_INET, server, &dns.sin_addr) != 1)
        return 0;
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    unsigned char q[280], b[1472];
    int n = res_mkquery(0, host, 1, 1, NULL, 0, NULL, q, sizeof q);
    if (fd < 0) return 0;
    if (n < 0 || getrandom(q, 2, 0) != 2 || connect(fd, (void *)&dns, sizeof dns) ||
        write(fd, q, n) != n) {
        close(fd);
        return 0;
    }
    struct pollfd p = {fd, POLLIN, 0};
    struct iovec io = {b, sizeof b};
    struct msghdr msg = {.msg_iov = &io, .msg_iovlen = 1};
    if (poll(&p, 1, 4000) != 1) {
        close(fd);
        return 0;
    }
    int len = recvmsg(fd, &msg, 0);
    close(fd);
    if (len < n || memcmp(q, b, 2) || (b[2] & 0xfa) != 0x80 || (b[3] & 15) || b[4] || b[5] != 1 ||
        memcmp(q + 12, b + 12, n - 12))
        return 0;
    for (int left = b[6] * 256 + b[7]; left > 0 && n < len; --left) {
        char name[256];
        int used = dn_expand(b, b + len, b + n, name, sizeof name);
        if (used <= 0 || (n += used) + 10 > len)
            return 0;
        int size = b[n + 8] * 256 + b[n + 9];
        if (n + 10 + size > len)
            return 0;
        if (!strcasecmp(name, host) && !memcmp(b + n, "\0\1\0\1", 4) && size == 4) {
            memcpy(out, b + n + 10, 4);
            return 1;
        }
        n += 10 + size;
    }
    return 0;
}

// Blocking guest reads time out after four seconds. Allow extra thinking
// time before the first token without busy-waiting or repeating a POST.
static int read_timeout, read_timed_out;
static int receive(void *ctx, unsigned char *data, size_t len) {
    struct pollfd wait = {*(int *)ctx, POLLIN, 0};
    if (read_timeout) {
        int ready = poll(&wait, 1, read_timeout);
        if (ready != 1) {
            read_timed_out = ready == 0;
            return -1;
        }
    }
    int n = read(*(int *)ctx, data, len);
    return n > 0 ? n : -1;
}
static int transmit(void *ctx, const unsigned char *data, size_t len) {
    int n = write(*(int *)ctx, data, len);
    return n > 0 ? n : -1;
}

static int line(char *s, size_t cap) {
    size_t n = 0;
    while (n < cap - 1) {
        if (br_sslio_read_all(&tls, s + n, 1) < 0 || !s[n])
            return 0;
        if (s[n++] == '\n') {
            if (n < 2 || s[n - 2] != '\r')
                return 0;
            s[n - 2] = 0;
            return 1;
        }
    }
    return 0;
}

typedef int (*sink)(const unsigned char *, size_t);
static int body(size_t length, sink consume) {
    while (length) {
        int n = br_sslio_read(&tls, der, length > sizeof der ? sizeof der : length);
        if (n <= 0 || !consume(der, n))
            return 0;
        length -= n;
    }
    return 1;
}

// Monid carries the cost refusal in a JSON body on HTTP 400. Other
// callers still get non-200 status immediately (Gateway reads Date).
static int response_body(sink consume, int read_bad_request) {
    static char header[4096];
    if (!line(header, sizeof header) || strlen(header) < 13 ||
        (strncmp(header, "HTTP/1.1 ", 9) && strncmp(header, "HTTP/1.0 ", 9)) ||
        strspn(header + 9, "0123456789") != 3 || header[12] != ' ')
        return 0;
    int status = atoi(header + 9);
    if (status != 200 && !(read_bad_request && status == 400))
        return status;
    size_t length = 0;
    int known = 0, chunks = 0;
    for (int i = 0; i < 128; ++i) {
        if (!line(header, sizeof header))
            return 0;
        if (!*header) {
            if (!chunks)
                return known && body(length, consume) ? status : 0;
            if (known)
                return 0;
            for (;;) {
                if (!line(header, sizeof header) || !isxdigit(header[0]))
                    return 0;
                char *end;
                size_t n = strtoul(header, &end, 16);
                if (*end && *end != ';')
                    return 0;
                if (!n)
                    return line(header, sizeof header) && !header[0] ? status : 0;
                if (!body(n, consume) || !line(header, sizeof header) || *header)
                    return 0;
            }
        }
        if (!strncasecmp(header, "Content-Length:", 15)) {
            char *s = header + 15, *end;
            while (*s == ' ')
                s++;
            if (known++ || !isdigit(*s))
                return 0;
            length = strtoul(s, &end, 10);
            if (*end)
                return 0;
        } else if (!strncasecmp(header, "Transfer-Encoding:", 18)) {
            if (chunks++ || strcasecmp(header + 18, " chunked"))
                return 0;
        }
    }
    return 0;
}

static int response(sink consume) { return response_body(consume, 0); }

// BearSSL stores pointers to the I/O context until the session ends.
static int fd = -1;
static const char dns_failure[] = "DNS failed. Check your router's DNS settings.";
static const char tcp_failure[] = "TCP connection failed. Check the route and server port.";
static const char *connect_tls(const char *host, int port, char *server, char *root, int wifi) {
    unsigned char seed[48];
    time_t now = time(NULL);
    if (now < 1)
        return "Invalid clock. Check the firmware date and time.";
    if (getrandom(seed, sizeof seed, 0) != sizeof seed)
        return "Random source unavailable. Enable RDRAND.";
    if (!count && !load_roots(root))
        return "No trusted CAs. Check the system image.";
    struct sockaddr_in dest = {.sin_family = AF_INET, .sin_port = htons(port)};
    fd = -1;
    if (wifi) {
        const char *error = wifi_open_error(host, port);
        if (error)
            return error;
    } else {
        if (!resolve(host, server, &dest.sin_addr))
            return dns_failure;
        fd = socket(AF_INET, SOCK_STREAM, 0);
        if (fd < 0 || connect(fd, (void *)&dest, sizeof dest))
            return tcp_failure;
    }
    br_ssl_client_init_full(&client, &verify, roots, count);
    br_ssl_engine_set_versions(&client.eng, BR_TLS12, BR_TLS12);
    br_x509_minimal_set_time(&verify, 719528 + now / 86400, now % 86400);
    br_ssl_engine_set_buffer(&client.eng, buffer, sizeof buffer, 1);
    br_ssl_engine_inject_entropy(&client.eng, seed, sizeof seed);
    for (size_t i = 0; i < sizeof seed; i++)
        ((volatile unsigned char *)seed)[i] = 0;
    if (!br_ssl_client_reset(&client, host, 0))
        return "TLS initialization failed. Check the system image.";
    br_sslio_init(&tls, &client.eng, wifi ? wifi_read : receive, &fd, wifi ? wifi_write : transmit,
                  &fd);
    return NULL;
}
