/* Small HTTPS client for kui. Default DNS uses musl and DHCP. A private
 * resolver and/or a single DER CA may be selected for local services. */
#include "https.h"

static int output(const unsigned char *data, size_t size) {
    return fwrite(data, 1, size, stdout) == size;
}

static int fail(const char *why) {
    fprintf(stderr, "fetch: %s\n", why);
    return 1;
}

int main(int argc, char **argv) {
    char *root = NULL, *server = NULL;
    int opt, wifi = 0;
    while ((opt = getopt(argc, argv, "wc:r:")) != -1) {
        if (opt == 'w')
            wifi = 1;
        else if (opt == 'c')
            root = optarg;
        else if (opt == 'r')
            server = optarg;
        else
            return 1;
    }
    if (wifi && server)
        return fail("radio uses station DNS");
    if (wifi && (argc == optind || !strcmp(argv[optind], "reconnect"))) {
        if (!station(argc != optind))
            return fail("station unavailable");
        puts("Wi-Fi station online");
        return 0;
    }
    if (argc - optind != 1 || strncmp(argv[optind], "https://", 8))
        return fail("use fetch [-w] [-c ca.der] [-r dns:port] https://host/path");
    char *host = argv[optind] + 8;
    for (char *p = host; *p; ++p)
        if (*p < 33 || *p > 126)
            return fail("invalid URL");
    char *path = strchr(host, '/');
    if (path)
        *path++ = 0;
    else
        path = "";
    char authority[262];
    if (strlen(host) >= sizeof authority)
        return fail("invalid host");
    strcpy(authority, host);
    int port = port_of(host, 443);
    if (!port || !*host || strlen(host) > 253)
        return fail("invalid host");
    for (char *p = host; *p; ++p)
        if (!isalnum(*p) && *p != '-' && *p != '.')
            return fail("invalid name");
    const char *error = connect_tls(host, port, server, root, wifi);
    if (error)
        return fail(error);
    if (wifi)
        atexit(wifi_close);
    int n = snprintf((char *)der, sizeof der,
                     "GET /%s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\n\r\n", path, authority);
    if (n < 0 || n >= (int)sizeof der || br_sslio_write_all(&tls, der, n) < 0 ||
        br_sslio_flush(&tls) < 0) {
        fprintf(stderr, "fetch: TLS failed %d\n", br_ssl_engine_last_error(&client.eng));
        return 1;
    }
    int ok = response(output) == 200 && !fflush(stdout);
    if (fd >= 0)
        close(fd);
    return ok ? 0 : fail("invalid or incomplete HTTP response");
}
