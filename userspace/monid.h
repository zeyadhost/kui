// Phase 1. Keep all requests and decoded responses bounded, including
// nested provider output. No provider text is suitable for diagnostics.
#ifndef MONID_LAB
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>
#endif
#ifdef MONID_APP
#define JSON_NODES 8192
#else
#define JSON_NODES 4096
#endif
#include "gateway-json.h"

enum { CALL_USD_MICRO = 2000, BOOT_USD_MICRO = 10000, MAX_REPLY = 65536 };
enum result {
    DONE,
    NO_KEY,
    INVALID_INPUT,
    BUDGET,
    STORE,
    BLOCKED,
    WALLET,
    MISSING,
    RATE,
    AUTH,
    TLS_FAILED,
    CONNECT_FAILED,
    TIMED_OUT,
    MALFORMED,
    TOO_BIG,
    PROVIDER,
    HTTP_ERROR,
    NOT_FIXED,
    INCOMPLETE,
    UNEXPECTED_COST
};

#ifndef MONID_LAB
static const char *const message[] = {
    [DONE] = "COMPLETED",
    [NO_KEY] = "Check MONID_API_KEY or file.\nUse a private mode-600 key file.",
    [INVALID_INPUT] = "Check provider and endpoint.\nUse a JSON object up to 4096 bytes.",
    [BUDGET] = "Boot budget exhausted.\nNo request sent. Wait for next boot.",
    [STORE] = "Cannot reserve a call in /tmp.\nCheck available space.",
    [BLOCKED] = "BLOCKED. Check cost cap and\nworkspace controls.",
    [WALLET] = "402: insufficient credit.\nCheck the Monid wallet.",
    [MISSING] = "404: check provider, endpoint\nand resource.",
    [RATE] = "429: rate limited. Retry later.",
    [AUTH] = "Check key and permissions.",
    [TLS_FAILED] = "TLS failed. Check time and CAs.",
    [CONNECT_FAILED] = "Check DNS and network access.",
    [TIMED_OUT] = "Timed out. Check Monid runs\nbefore retrying.",
    [MALFORMED] = "Malformed JSON or reply.\nCheck the Monid run record.",
    [TOO_BIG] = "Reply exceeds 64 KiB.\nNarrow the query.",
    [PROVIDER] = "Provider error. Check input\nand status in Monid runs.",
    [HTTP_ERROR] = "Unexpected HTTP reply.\nCheck Monid runs before retrying.",
    [NOT_FIXED] = "Choose a fixed-price USD tool.",
    [INCOMPLETE] = "Run incomplete. Check Monid\nruns before retrying.",
    [UNEXPECTED_COST] = "Charge exceeds cap.\nCheck Monid billing."};

#endif
static struct {
#ifdef MONID_APP
    char data[256 * 1024 + 1];
    size_t limit;
#else
    char data[MAX_REPLY + 1];
#endif
    size_t len;
    enum result error;
} reply;

static int collect(const unsigned char *p, size_t n) {
    size_t limit = MAX_REPLY;
#ifdef MONID_APP
    if (reply.limit)
        limit = reply.limit;
#endif
    if (n > limit - reply.len)
        reply.error = TOO_BIG;
    else if (memchr(p, 0, n))
        reply.error = MALFORMED;
    if (reply.error)
        return 0;
    memcpy(reply.data + reply.len, p, n);
    reply.len += n;
    reply.data[reply.len] = 0;
    return 1;
}

// The shared reader preserves raw non-ASCII bytes. Require well-formed
// UTF-8 on the wire before it unescapes any JSON strings.
static int utf8(const unsigned char *p) {
    while (*p) {
        unsigned c = *p++;
        if (c < 128)
            continue;
        if (c < 0xc2 || c > 0xf4)
            return 0;
        if ((c == 0xe0 && *p < 0xa0) || (c == 0xed && *p >= 0xa0) || (c == 0xf0 && *p < 0x90) ||
            (c == 0xf4 && *p >= 0x90))
            return 0;
        for (int i = c < 0xe0 ? 1 : c < 0xf0 ? 2 : 3; i; i--)
            if ((*p++ & 0xc0) != 0x80)
                return 0;
    }
    return 1;
}

// Reject ambiguous object keys after unescaping, including nested prices.
static int object_json(char *s) {
    if (!utf8((const unsigned char *)s) || !parse(s))
        return 0;
#ifdef MONID_APP
    // Only desktop runs use the expanded parser budget. Keep the old
    // limit for CLI replies, free inspections and user-supplied JSON.
    if (!reply.limit && used > 4096)
        return 0;
#endif
    for (int root = 0; root < used; root++) {
        if (nodes[root].kind != '{')
            continue;
        for (int k = root + 1; k < nodes[root].end; k = nodes[k + 1].end)
            if (field(root, nodes[k].text) != k + 1)
                return 0;
    }
    return 1;
}

static int equal(int root, const char *name, const char *wanted) {
    const char *s = strfield(root, name);
    return s && !strcmp(s, wanted);
}

// Tokens for numbers are spans into the in-place parse, not C strings.
// Only accept exact nonnegative decimal amounts, never round a price down.
static int number(int root, const char *name, unsigned scale, unsigned *out) {
    int i = field(root, name);
    if (i < 0 || !isdigit((unsigned char)nodes[i].kind))
        return 0;
    const char *p = nodes[i].text;
    unsigned long long v = 0;
    while (isdigit((unsigned char)*p)) {
        v = v * 10 + (*p++ - '0');
        if (v > UINT32_MAX)
            return 0;
    }
    v *= scale;
    if (*p == '.') {
        p++;
        while (isdigit((unsigned char)*p)) {
            if (scale == 1)
                return 0;
            scale /= 10;
            v += (*p++ - '0') * scale;
        }
    }
    if (v > UINT32_MAX || !*p || !strchr(" \t\r\n,}", *p))
        return 0;
    *out = (unsigned)v;
    return 1;
}

static enum result fixed_price(unsigned *micros) {
    int price = field(0, "price"), amount = field(price, "amount");
    if (!equal(price, "type", "PER_CALL") || !equal(amount, "currency", "USD"))
        return NOT_FIXED;
    // Refuse composite or unfamiliar price shapes even if the base fee is low.
    for (int i = price + 1; i < nodes[price].end; i = nodes[i + 1].end) {
        const char *k = nodes[i].text;
        if (strcmp(k, "type") && strcmp(k, "amount") && strcmp(k, "notes"))
            return NOT_FIXED;
    }
    if (!number(amount, "value", 1000000, micros))
        return MALFORMED;
    return *micros > CALL_USD_MICRO ? BLOCKED : DONE;
}

enum operation { DISCOVER, INSPECT, RUN };
struct charge {
    unsigned micros;
    int billed;
};

static enum result http_error(int status) {
    switch (status) {
    case 401:
    case 403:
        return AUTH;
    case 402:
        return WALLET;
    case 404:
        return MISSING;
    case 502: // Monid maps provider-side payment failures here, separate from our wallet.
        return PROVIDER;
    case 408:
        return TIMED_OUT;
    case 429:
        return RATE;
    case 202:
        return INCOMPLETE;
    default:
        return HTTP_ERROR;
    }
}

static enum result decode(enum operation op, int status, const char *provider, const char *endpoint,
                          struct charge *cost) {
    if (reply.error)
        return reply.error;
    if (status != 200 && status != 400)
        return http_error(status);
    if (!object_json(reply.data))
        return MALFORMED;
    if (equal(0, "errorCode", "MAX_COST_EXCEEDED") || equal(0, "status", "BLOCKED"))
        return BLOCKED;
    if (status == 400)
        return INVALID_INPUT;
    if (op == DISCOVER) {
        int items = field(0, "items");
        return items >= 0 && nodes[items].kind == '[' ? DONE : MALFORMED;
    }
    if (op == INSPECT) {
        if (!equal(0, "provider", provider) || !equal(0, "endpoint", endpoint))
            return MALFORMED;
        return fixed_price(&cost->micros);
    }
    unsigned code;
    int upstream = field(0, "providerResponse");
    if (!strfield(0, "status"))
        return MALFORMED;
    if (!equal(0, "status", "COMPLETED"))
        return equal(0, "status", "FAILED") ? PROVIDER : INCOMPLETE;
    if (!number(upstream, "httpStatus", 1, &code) || code < 100 || code > 599)
        return MALFORMED;
    if (code == 404 || code == 429)
        return http_error(code);
    int error = field(upstream, "error");
    int output = field(0, "output");
    int success = field(output, "success");
    int failure = field(output, "error");
    if (code < 200 || code >= 300 || (error >= 0 && nodes[error].kind != 'n') ||
        (failure >= 0 && nodes[failure].kind != 'n' && nodes[failure].kind != 'f') ||
        (success >= 0 && nodes[success].kind == 'f') || strfield(0, "errorCode"))
        return PROVIDER;
    if (!equal(0, "provider", provider) || !equal(0, "endpoint", endpoint))
        return MALFORMED;
    int billing = field(0, "billing");
    cost->billed = billing >= 0;
    if (!cost->billed)
        return fixed_price(&cost->micros);
    int amount = field(billing, "reportedCost");
    unsigned scale = equal(amount, "unit", "MICRO_DOLLAR") ? 1
                     : equal(amount, "unit", "CENT")       ? 10000
                     : equal(amount, "unit", "DOLLAR")     ? 1000000
                                                           : 0;
    if (!scale || !equal(amount, "currency", "USD") || !number(amount, "value", 1, &cost->micros))
        return MALFORMED;
    if (cost->micros > CALL_USD_MICRO / scale)
        return UNEXPECTED_COST;
    cost->micros *= scale;
    return DONE;
}

#ifndef MONID_LAB
// O_EXCL is atomic in kui's RAM-only /tmp. Claim the full cap once,
// without a refund on timeout, crash or an ambiguous provider response.
static enum result reserve(const char *dir) {
    for (int i = 0; i < BOOT_USD_MICRO / CALL_USD_MICRO; ++i) {
        char path[512];
        int n = snprintf(path, sizeof path, "%s/.monid-call-%d", dir, i);
        if (n < 0 || n >= (int)sizeof path)
            return STORE;
        int slot = open(path, O_CREAT | O_EXCL | O_WRONLY, 0600);
        if (slot >= 0) {
            close(slot);
            return DONE;
        }
        if (errno != EEXIST)
            return STORE;
    }
    return BUDGET;
}

static void clear_bytes(void *ptr, size_t n) {
    volatile unsigned char *p = ptr;
    while (n--)
        *p++ = 0;
}

// Read a single line from a private runtime file, never shell-source it.
static int load_key(char *key, size_t cap, const char *path) {
    const char *env = getenv("MONID_API_KEY");
    if (env) {
        size_t n = strnlen(env, cap);
        if (!n || n == cap)
            return 0;
        memcpy(key, env, n + 1);
    } else {
        int file = open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
        if (file < 0)
            return 0;
        struct stat st;
        char raw[544] = {0};
        static const char prefix[] = "MONID_API_KEY=";
        int ok = !fstat(file, &st) && S_ISREG(st.st_mode) && (st.st_mode & 07777) == 0600 &&
                 st.st_uid == geteuid() && st.st_size > 0 && st.st_size < (off_t)sizeof raw;
        ssize_t n = ok ? read(file, raw, sizeof raw) : -1;
        close(file);
        ok = ok && n == st.st_size && n < (ssize_t)sizeof raw && !memchr(raw, 0, n) &&
             !strncmp(raw, prefix, sizeof prefix - 1);
        if (ok) {
            if (raw[n - 1] == '\n')
                raw[--n] = 0;
            const char *v = raw + sizeof prefix - 1;
            ok = strlen(v) < cap;
            if (ok)
                strcpy(key, v);
        }
        clear_bytes(raw, sizeof raw);
        if (!ok)
            return 0;
    }
    for (const unsigned char *p = (unsigned char *)key; *p; ++p)
        if (*p < 33 || *p > 126)
            return 0;
    return key[0] != 0;
}

#define DEMO_PROVIDER "scrapecreators"
#define DEMO_ENDPOINT "/reddit/search"
#define DEMO_INPUT                                                                                 \
    "{\"queryParams\":{\"query\":\"kui x86-64 OpenUI "                                             \
    "buildathon\",\"filter\":\"posts\",\"sort\":\"relevance\"}}"

static char inspection[512], request[4608];
static int prepare_capped(const char *provider, const char *endpoint, const char *input, unsigned cap) {
    if (!cap || cap > CALL_USD_MICRO)
        return 0;
    static const char alphabet[] =
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-.";
    if (!provider[0] || !endpoint[0] || strlen(provider) > 64 || strlen(endpoint) > 192 ||
        provider[strspn(provider, alphabet)] ||
        endpoint[strspn(endpoint,
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-./{}:")] ||
        strlen(input) > 4096)
        return 0;
    // The parser decodes strings in place. Validate a copy so the original
    // JSON remains a single, escaped input object inside the run envelope.
    strcpy(reply.data, input);
    if (!object_json(reply.data))
        return 0;
    for (int i = 1; i < nodes[0].end; i = nodes[i + 1].end) {
        const char *name = nodes[i].text;
        if ((strcmp(name, "queryParams") && strcmp(name, "pathParams") && strcmp(name, "body")) ||
            nodes[i + 1].kind != '{')
            return 0;
    }
    int n = snprintf(inspection, sizeof inspection, "{\"provider\":\"%s\",\"endpoint\":\"%s\"}",
                     provider, endpoint);
    int m = snprintf(request, sizeof request,
                     "{\"provider\":\"%s\",\"endpoint\":\"%s\",\"maxCost\":0.%06u,\"input\":%s}",
                     provider, endpoint, cap, input);
    return n > 0 && n < (int)sizeof inspection && m > 0 && m < (int)sizeof request;
}

static int prepare(const char *provider, const char *endpoint, const char *input) {
    return prepare_capped(provider, endpoint, input, CALL_USD_MICRO);
}

typedef enum result (*post_fn)(enum operation, const char *, const char *, const char *,
                               struct charge *);

// Only the standalone host smoke skips the guest's boot-scoped reservations.
static enum result execute(const char *provider, const char *endpoint, const char *dir,
                           struct charge *cost, post_fn post) {
    if (dir) {
        enum result slot = reserve(dir);
        if (slot != DONE)
            return slot;
    }
    // maxCost bounds estimates only. Avoid metered tools entirely.
    enum result result = post(INSPECT, inspection, provider, endpoint, cost);
    if (result != DONE)
        return result;
    return post(RUN, request, provider, endpoint, cost);
}
#endif
