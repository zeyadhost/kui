// One synchronous Monid call. No retries or model-selected tools.
#ifndef MONID_HOST
#define MONID_APP
#endif
#include "https.h"
#include "monid.h"
#include "reddit.h"
#include "desk-tools.h"
#include <signal.h>
#include <sys/wait.h>

static char key[513];
static int radio, summary_only;
static enum desk_tool desktop;
static const char host[] = "api.monid.ai";

static enum result post(enum operation op, const char *json, const char *provider,
                        const char *endpoint, struct charge *cost) {
    const char *path = op == DISCOVER  ? "/v1/discover/endpoints"
                       : op == INSPECT ? "/v1/inspect"
                       : summary_only  ? "/v1/run?output=omit"
                                       : "/v1/run";
    memset(&reply, 0, sizeof reply);
#ifdef MONID_APP
    if (desktop && op == RUN)
        reply.limit = sizeof reply.data - 1;
#endif
    char header[1024];
    read_timeout = 10000;
    read_timed_out = 0;
#ifdef MONID_FIXTURE
    const char *error = connect_tls(host, MONID_FIXTURE, FIXTURE_DNS, NULL, radio);
#else
    const char *error = connect_tls(host, 443, NULL, NULL, radio);
#endif
    enum result result = CONNECT_FAILED;
    if (!error) {
        int n = snprintf(header, sizeof header,
                         "POST %s HTTP/1.1\r\nHost: %s\r\nAuthorization: Bearer %s\r\n"
                         "Content-Type: application/json\r\nAccept: application/json\r\n"
                         "Content-Length: %zu\r\nConnection: close\r\n\r\n",
                         path, host, key, strlen(json));
        if (n <= 0 || n >= (int)sizeof header)
            result = INVALID_INPUT;
        else if (br_sslio_write_all(&tls, header, n) ||
                 br_sslio_write_all(&tls, json, strlen(json)) || br_sslio_flush(&tls))
            result = TLS_FAILED;
        else {
            int status = response_body(collect, 1);
            if (!desktop && status > 0)
                printf("Monid %s HTTP %d\n", op == RUN ? "run" : op == INSPECT ? "inspect" : "discovery", status);
            if (reply.error)
                result = reply.error;
            else if (!status)
                result = br_ssl_engine_last_error(&client.eng) ? TLS_FAILED : HTTP_ERROR;
            else
                result = decode(op, status, provider, endpoint, cost);
            if (desktop && result == DONE) {
                if (op == INSPECT && cost->micros != tools[desktop].micros)
                    result = BLOCKED;
                if (op == RUN)
                    result = desk_results(desktop, cost, key);
            }
        }
        if (radio)
            wifi_close();
    } else if (!radio && error != dns_failure && error != tcp_failure)
        result = TLS_FAILED;
    if (fd >= 0)
        close(fd);
    fd = -1;
    clear_bytes(header, sizeof header);
    clear_bytes(der, sizeof der);
    clear_bytes(buffer, sizeof buffer);
    clear_bytes(&client, sizeof client);
    clear_bytes(&reply, sizeof reply);
    return desktop >= WEATHER && read_timed_out ? TIMED_OUT : result;
}

static enum result run(const char *provider, const char *endpoint, const char *input,
                       struct charge *cost) {
    if (!(desktop ? prepare_capped(provider, endpoint, input, tools[desktop].micros)
                  : prepare(provider, endpoint, input)))
        return INVALID_INPUT;
#ifdef MONID_HOST
    char path[4096];
    const char *home = getenv("HOME");
    int n = snprintf(path, sizeof path, "%s/.config/kui/monid.env", home ? home : "");
    if (!getenv("MONID_API_KEY") && (!home || home[0] != '/' || n < 0 || n >= (int)sizeof path))
        return NO_KEY;
    if (!load_key(key, sizeof key, path))
        return NO_KEY;
    enum result result =
        post(DISCOVER, "{\"q\":\"search Reddit posts\",\"limit\":1}", provider, endpoint, cost);
    if (result != DONE)
        return result;
    puts("Discovery OK");
    const char *dir = NULL;
#else
    // The kernel grants this only to the immutable client. Zero means
    // there is no desktop credential. Never mask a damaged private record.
    long n = syscall(0x4b07, key, sizeof key - 1);
    if (n < 0 || n >= (long)sizeof key)
        return NO_KEY;
    if (n)
        key[n] = 0;
    else if (desktop || !load_key(key, sizeof key, "/home/monid.env"))
        return NO_KEY;
    const char *dir = "/tmp";
#endif
    return execute(provider, endpoint, dir, cost, post);
}

static int fail(enum result result) {
    if (desktop) {
        const char *reason = result == NO_KEY ? "Save a Monid key in Run /keys first." :
                             result == BLOCKED ? "Price changed or blocked. Check Monid." :
                             result == TOO_BIG ? "Result too large. Check Monid runs." : message[result];
        fprintf(stderr, "%s\n", reason);
    } else
        fprintf(stderr, "monid: %s\n", message[result]);
    return 1;
}

static int worker(int argc, char **argv) {
    const char *provider = DEMO_PROVIDER, *endpoint = DEMO_ENDPOINT, *input = DEMO_INPUT;
    // The default search only displays the receipt. Its inline output can
    // exceed MAX_REPLY after billing. Keep full error checks for custom tools.
    summary_only = !desktop && argc == 0;
    static char data[4097];
    if (desktop) {
        char query[97];
        ssize_t n = read(0, query, sizeof query);
        provider = tools[desktop].provider;
        endpoint = tools[desktop].endpoint;
        if (!desk_input(desktop, query, n, data, sizeof data))
            return fail(INVALID_INPUT);
        input = data;
    } else if (argc == 3) {
        provider = argv[0];
        endpoint = argv[1];
        FILE *f = fopen(argv[2], "rb");
        if (!f)
            return fail(INVALID_INPUT);
        size_t n = fread(data, 1, sizeof data, f);
        int ok = feof(f) && !ferror(f) && n < sizeof data && !memchr(data, 0, n);
        fclose(f);
        if (!ok)
            return fail(INVALID_INPUT);
        data[n] = 0;
        input = data;
    }
    struct charge cost = {0};
    enum result result = run(provider, endpoint, input, &cost);
    clear_bytes(key, sizeof key);
    if (result != DONE)
        return fail(result);
    if (desktop)
        return 0;
    // Print only locally formatted numeric data, never arbitrary output,
    // upstream error text, headers, credentials or request parameters.
    printf("COMPLETED %s USD %u.%06u\n", cost.billed ? "charged" : "listed price",
           cost.micros / 1000000, cost.micros % 1000000);
    return 0;
}

int main(int argc, char **argv) {
    --argc;
    ++argv;
#ifdef MONID_HOST
    if (argc)
        return fail(INVALID_INPUT);
#else
    // The desktop owns and times out this captured task directly. No
    // descendant may outlive the job or bypass its private output buffer.
    if (argc == 1) {
        for (unsigned i = REDDIT; i <= ISSUES; ++i) {
            if (!strcmp(*argv, tools[i].flag)) {
                desktop = i;
                return worker(0, NULL);
            }
        }
    }
    if (argc && !strcmp(*argv, "-w")) {
        radio = 1;
        --argc;
        ++argv;
    }
    if (argc && argc != 3) {
        fputs("usage: monid [-w] [provider endpoint input.json]\n", stderr);
        return 1;
    }
#endif
    // Bound DNS, COM2, TLS and even a trickling peer together. kui has
    // wait4(WNOHANG) and SIGKILL for a child, but no interval timers.
    long long deadline = millis() + 45000;
    pid_t child = fork();
    if (child < 0)
        return fail(CONNECT_FAILED);
    if (!child)
        return worker(argc, argv);
    while (millis() < deadline) {
        int status;
        pid_t done = waitpid(child, &status, WNOHANG);
        if (done == child)
            return WIFEXITED(status) ? WEXITSTATUS(status) : fail(CONNECT_FAILED);
        if (done < 0 && errno != EINTR)
            break;
        usleep(20000);
    }
    kill(child, SIGKILL);
    waitpid(child, NULL, WNOHANG);
    return fail(TIMED_OUT);
}
