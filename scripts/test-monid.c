// Reduced, synthetic HTTP responses from the Monid OpenAPI schema.
// No credential, network, BearSSL installation or live bill required.
#include <assert.h>
#include <sys/wait.h>
#define MONID_APP
#include "../userspace/monid.h"
#include "../userspace/reddit.h"

#define WHO "\"provider\":\"scrapecreators\",\"endpoint\":\"/reddit/search\""
#define PRICE(value)                                                                               \
    "\"price\":{\"type\":\"PER_CALL\",\"amount\":{\"value\":" value ",\"currency\":\"USD\"}}"
#define COMPLETE "{" WHO ",\"status\":\"COMPLETED\",\"providerResponse\":{\"httpStatus\":200},"
#define CHARGE(value)                                                                              \
    "\"billing\":{\"reportedCost\":{\"unit\":\"MICRO_DOLLAR\",\"currency\":\"USD\","               \
    "\"value\":" value "}}}"
static const struct fixture {
    enum operation op;
    int http;
    enum result expected;
    const char *body;
} records[] = {
    {DISCOVER, 200, DONE, "{\"items\":[],\"total\":0}"},
    {DISCOVER, 200, MALFORMED, "{\"items\":null}"},
    {INSPECT, 200, DONE, "{" WHO "," PRICE("0.002") "}"},
    {INSPECT, 200, BLOCKED, "{" WHO "," PRICE("0.002001") "}"},
    {INSPECT, 200, NOT_FIXED, "{" WHO ",\"price\":{\"type\":\"PER_RESULT\"}}"},
    {INSPECT, 200, NOT_FIXED,
     "{" WHO ",\"price\":{\"type\":\"PER_CALL\",\"amount\":{\"currency\":\"USD\",\"value\":0},"
     "\"tiers\":[]}}"},
    {INSPECT, 200, MALFORMED, "{" WHO "," PRICE("0.0000001") "}"},
    {INSPECT, 200, MALFORMED, "{" WHO "," PRICE("1e-3") "}"},
    {INSPECT, 200, MALFORMED, "{" WHO "," PRICE("0") "," PRICE("2") "}"},
    {RUN, 200, DONE, COMPLETE "\"output\":{\"status\":\"BLOCKED\"}," CHARGE("1880")},
    {RUN, 200, DONE, COMPLETE "\"output\":null," PRICE("0.00188") "}"},
    {RUN, 200, MALFORMED, COMPLETE "\"output\":\"\xff\"," CHARGE("1880")},
    {RUN, 200, PROVIDER, COMPLETE "\"output\":{\"error\":\"provider failure\"}}"},
    {RUN, 200, UNEXPECTED_COST, COMPLETE CHARGE("2001")},
    {RUN, 200, PROVIDER, COMPLETE "\"output\":{\"success\":false}}"},
    {RUN, 200, PROVIDER, "{\"status\":\"COMPLETED\",\"providerResponse\":{\"httpStatus\":500}}"},
    {RUN, 200, PROVIDER,
     "{\"status\":\"COMPLETED\",\"providerResponse\":{\"httpStatus\":200,\"error\":{}}}"},
    {RUN, 200, PROVIDER, "{\"status\":\"FAILED\"}"},
    {RUN, 200, MALFORMED,
     "{\"status\":\"COMPLETED\",\"output\":{\"providerResponse\":{\"httpStatus\":200}}}"},
    {RUN, 200, MALFORMED, "{\"status\":\"COMPLETED\""},
    {RUN, 200, MALFORMED, "{\"status\":\"BLOCKED\",\"st\\u0061tus\":\"COMPLETED\"}"},
    {RUN, 200, BLOCKED, "{\"status\":\"BLOCKED\"}"},
    {RUN, 400, BLOCKED, "{\"errorCode\":\"MAX_COST_EXCEEDED\"}"},
    {RUN, 400, INVALID_INPUT, "{}"},
    {RUN, 401, AUTH, "{}"},
    {RUN, 402, WALLET, "{}"},
    {RUN, 404, MISSING, "{}"},
    {RUN, 429, RATE, "{}"},
    {RUN, 502, PROVIDER, "{}"},
    {RUN, 503, HTTP_ERROR, "{}"},
    {RUN, 202, INCOMPLETE, "{}"},
    {RUN, 408, TIMED_OUT, "{}"}};

static void responses(void) {
    for (size_t i = 0; i < sizeof records / sizeof *records; i++) {
        const struct fixture *f = records + i;
        const unsigned char *body = (const unsigned char *)f->body;
        for (size_t chunk = 1; chunk <= 128; chunk *= 2) {
            struct charge cost = {0};
            memset(&reply, 0, sizeof reply);
            for (size_t j = 0, n = strlen(f->body); j < n; j += chunk)
                assert(collect(body + j, n - j < chunk ? n - j : chunk));
            assert(decode(f->op, f->http, DEMO_PROVIDER, DEMO_ENDPOINT, &cost) == f->expected);
            if (f->op == RUN && f->expected == DONE) {
                assert(cost.micros == 1880);
                assert(cost.billed == (strstr(f->body, "billing") != NULL));
            }
        }
    }
    memset(&reply, 0, sizeof reply);
    unsigned char block[1024];
    memset(block, ' ', sizeof block);
    for (int i = 0; i < 64; i++)
        assert(collect(block, sizeof block));
    assert(!collect(block, 1) && reply.error == TOO_BIG);
    memset(&reply, 0, sizeof reply);
    assert(!collect((const unsigned char *)"{}\0", 3) && reply.error == MALFORMED);
    for (int i = 0; i <= UNEXPECTED_COST; i++) {
        assert(message[i] && *message[i]);
        // The default Terminal shows 38 columns and "monid: " takes seven.
        assert(strcspn(message[i], "\n") <= 31);
        const char *second = strchr(message[i], '\n');
        assert(!second || strlen(second + 1) <= 38);
        for (int j = 0; j < i; j++)
            assert(strcmp(message[i], message[j]));
    }
}

static int calls;
static enum result outcome;
static enum result mock(enum operation op, const char *data, const char *p, const char *e,
                        struct charge *cost) {
    (void)cost;
    assert(!strcmp(p, DEMO_PROVIDER) && !strcmp(e, DEMO_ENDPOINT));
    ++calls;
    if (op == INSPECT) {
        assert(data == inspection);
        return outcome;
    }
    assert(op == RUN && data == request && strstr(data, "\"maxCost\":0.002000,"));
    return DONE;
}

static void budget(const char *dir) {
    struct charge cost = {0};
    assert(!prepare("bad\"name", DEMO_ENDPOINT, "{}"));
    assert(!prepare(DEMO_PROVIDER, DEMO_ENDPOINT, "{},\"maxCost\":99"));
    assert(!prepare(DEMO_PROVIDER, DEMO_ENDPOINT, "{\"maxCost\":0}"));
    assert(prepare(DEMO_PROVIDER, DEMO_ENDPOINT, DEMO_INPUT));
    outcome = TLS_FAILED;
    assert(execute(DEMO_PROVIDER, DEMO_ENDPOINT, dir, &cost, mock) == TLS_FAILED && calls == 1);
    outcome = BLOCKED;
    assert(execute(DEMO_PROVIDER, DEMO_ENDPOINT, dir, &cost, mock) == BLOCKED && calls == 2);
    outcome = DONE;
    for (int i = 0; i < 8; i++) {
        pid_t child = fork();
        assert(child >= 0);
        if (!child) {
            enum result r = execute(DEMO_PROVIDER, DEMO_ENDPOINT, dir, &cost, mock);
            assert((r == DONE && calls == 4) || (r == BUDGET && calls == 2));
            _exit(r == DONE);
        }
    }
    int completed = 0;
    for (int i = 0; i < 8; i++) {
        int status;
        assert(wait(&status) > 0 && WIFEXITED(status));
        completed += WEXITSTATUS(status);
    }
    assert(completed == 3);
    assert(execute(DEMO_PROVIDER, DEMO_ENDPOINT, dir, &cost, mock) == BUDGET && calls == 2);
    for (int i = 0; i < 5; i++) {
        char path[128];
        snprintf(path, sizeof path, "%s/.monid-call-%d", dir, i);
        assert(!unlink(path));
    }
}

static void reddit(void) {
    char input[512], term[97];
    memset(term, 'x', sizeof term);
    assert(!reddit_input(term, 97, input, sizeof input));
    assert(reddit_input(term, 96, input, sizeof input));
    assert(!reddit_input("  ", 2, input, sizeof input));
    assert(!reddit_input("a\nb", 3, input, sizeof input));
    assert(reddit_input("\"x\\", 3, input, sizeof input));
    assert(prepare_capped(DEMO_PROVIDER, DEMO_ENDPOINT, input, SEARCH_MICROS));
    assert(strstr(request, "\"maxCost\":0.001880,"));
    assert(object_json(request));
    int params = field(field(0, "input"), "queryParams");
    assert(equal(params, "query", "\"x\\") && equal(params, "filter", "posts"));
    assert(!prepare_capped(DEMO_PROVIDER, DEMO_ENDPOINT, input, 0));
    assert(!prepare_capped(DEMO_PROVIDER, DEMO_ENDPOINT, input, CALL_USD_MICRO + 1));

    unsigned n;
    char response[] = "{\"output\":{\"posts\":[{\"score\":-35,\"subreddit\":\"test\","
                      "\"author\":\"user\",\"title\":\"@Run(x)\\n\\t\\u263a\"}]}}";
    assert(object_json(response) && reddit_posts("synthetic", &n) == DONE && n == 1);
    assert(!strcmp(rows[0], "-35\ttest\tuser\t@Run(x)  ?\n"));
    assert(reddit_posts("user", &n) == MALFORMED);
    assert(reddit_results(&(struct charge){SEARCH_MICROS + 1, 1}, "synthetic") == UNEXPECTED_COST);
    char malformed[] = "{\"output\":{\"posts\":[{\"title\":\"missing fields\"}]}}";
    assert(object_json(malformed) && reddit_posts("synthetic", &n) == MALFORMED);
    memset(&reply, 0, sizeof reply);
    reply.limit = sizeof reply.data - 1;
    unsigned char chunk[1024];
    memset(chunk, ' ', sizeof chunk);
    for (int i = 0; i < 256; i++)
        assert(collect(chunk, sizeof chunk));
    assert(!collect(chunk, 1) && reply.error == TOO_BIG);
    memset(&reply, 0, sizeof reply);
    puts("Reddit search request, charge, text isolation and response cap passed");
}

int main(void) {
    char dir[] = "/tmp/monid-test-XXXXXX", path[128], buf[513];
    assert(mkdtemp(dir));
    snprintf(path, sizeof path, "%s/file", dir);
    unsetenv("MONID_API_KEY");
    assert(!load_key(buf, sizeof buf, path));
    FILE *f = fopen(path, "w");
    assert(f && fprintf(f, "MONID_API_KEY=%ld\n", (long)getpid()) > 0 && !fclose(f));
    assert(!chmod(path, 0644) && !load_key(buf, sizeof buf, path));
    assert(!chmod(path, 0600) && load_key(buf, sizeof buf, path));
    assert(!setenv("MONID_API_KEY", "invalid\r\nheader", 1) && !load_key(buf, sizeof buf, path));
    clear_bytes(buf, sizeof buf);
    assert(!buf[0] && !unlink(path));
    reddit();
    responses();
    budget(dir);
    assert(!rmdir(dir));
    puts("Monid response, key handling and concurrent boot budget tests passed");
}
