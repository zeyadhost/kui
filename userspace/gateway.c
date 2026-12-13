// The production client has no endpoint or CA override. Only the disposable
// test image can direct a credential to the loopback TLS fixture.
#include "https.h"
#include "pair.h"
#include "gateway-prompt.h"
#include <errno.h>
#include <fcntl.h>
#include <sys/syscall.h>

enum { LOAD = 0x4b10, STORE, FORGET, PERSISTENT, KEYPAIR, CANCELLED };
static int ai;
static int frame(const char *s) {
    char buf[4097];
    size_t len = strlen(s);
    if (len >= sizeof buf || strpbrk(s, "\r\n"))
        return 0;
    memcpy(buf, s, len);
    buf[len++] = '\n';
    for (int i = 0; i < 100; i++) {
        if (write(ai, buf, len) == (ssize_t)len)
            return 1;
        if (errno != EAGAIN)
            return 0;
        usleep(10000);
    }
    return 0;
}
#include "gateway-stream.h"

static char reply[8193];
static size_t length;
static int collect(const byte *p, size_t n) {
    if (n >= sizeof reply - length || memchr(p, 0, n))
        return 0;
    memcpy(reply + length, p, n);
    length += n;
    reply[length] = 0;
    return 1;
}
static int post(const char *path, const char *json, const char *key) {
    const char *host = key ? "api.thesys.dev" : "kernelui.pages.dev";
    int port = 443, status = 0;
    char *server = NULL, *root = NULL;
#ifdef GATEWAY_FIXTURE
    host = "ok.test";
    port = GATEWAY_FIXTURE;
    server = FIXTURE_DNS;
    root = "/home/ca.der";
#endif
    length = 0;
    wipe(reply, sizeof reply);
    char headers[KEY_MAX + 512];
    read_timeout = key ? 60000 : 12000;
    // With no LAN resolver, use the already associated ESP-AT station.
    int radio = !server && access("/etc/resolv.conf", R_OK) != 0;
    const char *err = connect_tls(host, port, server, root, radio);
    if (err) {
        fprintf(stderr, "gateway: %s\n", err);
        goto end;
    }
    int n = snprintf(headers, sizeof headers,
                     "POST %s HTTP/1.1\r\nHost: %s\r\nUser-Agent: kui-gateway/1\r\n"
                     "Content-Type: application/json\r\nAccept: %s\r\n%s%s%s"
                     "Content-Length: %zu\r\nConnection: close\r\n\r\n",
                     path, host, key ? "text/event-stream" : "application/json",
                     key ? "Authorization: Bearer " : "", key ? key : "", key ? "\r\n" : "",
                     strlen(json));
    if (n > 0 && n < (int)sizeof headers && !br_sslio_write_all(&tls, headers, n) &&
        !br_sslio_write_all(&tls, json, strlen(json)) && !br_sslio_flush(&tls))
        status = response(key ? sse : collect);
end:
    if (fd >= 0)
        close(fd);
    if (radio && !err)
        wifi_close();
    fd = -1;
    wipe(headers, sizeof headers);
    wipe(der, sizeof der);
    wipe(buffer, sizeof buffer);
    wipe(&client, sizeof client);
    return status;
}
static void fingerprint(const byte *key, size_t n, char out[9]) {
    byte d[32];
    hash(key, n, d);
    for (int i = 0; i < 4; i++)
        sprintf(out + i * 2, "%02x", d[i]);
    wipe(d, sizeof d);
}
static void notice(const char *msg) {
    char line[144];
    snprintf(line, sizeof line, "STATUS:%s", msg);
    frame(line);
    puts(msg);
    fflush(stdout);
}
static void identify(const byte *key, size_t n, int bare) {
    char fp[9], line[80];
    fingerprint(key, n, fp);
    snprintf(line, sizeof line, "KEY:%s", fp);
    frame(line);
    if (bare)
        puts(fp);
    else
        printf("Gateway key %s (%s)\n", fp,
               syscall(SYS_ioctl, ai, PERSISTENT, 0) == 1 ? "persistent" : "RAM only");
}
// The kernel splits the wrapping key from the versioned authenticated blob.
// Neither file is readable by ordinary jobs. A disk image contains both.
static byte record[32 + NONCE + KEY_MAX + TAG + 1];
static const char domain[] = "kui-vault-v1";
static byte *const plain = record + 32 + NONCE;
static int load(void) {
    long n = syscall(SYS_ioctl, ai, LOAD, record);
    if (n <= 0)
        return (int)n;
    n -= 32 + NONCE + TAG;
    if (n < 1 || n > KEY_MAX || !crypt_box(0, record, record + 32, domain, plain, n))
        return -1;
    plain[n] = 0;
    return n;
}
static int valid_key(const byte *p, size_t n) {
    // Reject injection and embedded NULs before constructing a Bearer header.
    for (size_t i = 0; i < n; i++)
        if (p[i] <= 32 || p[i] == 127)
            return 0;
    return n > 0;
}
static int pair(void) {
    byte secret[64];
    char pub[44], code[9], json[192], msg[100];
    int ok = 0, waiting = 0, cancelled = 0;
    time_t exp = time(NULL) + 300;
    if (syscall(SYS_ioctl, ai, KEYPAIR, secret) != 0)
        goto end;
    identity(secret + 32, pub, code);
    snprintf(json, sizeof json, "{\"code\":\"%s\",\"pub\":\"%s\",\"exp\":%lld}", code, pub,
             (long long)exp);
    int status = post("/api/pair/publish", json, NULL);
    if (status != 200 || !parse(reply))
        goto end;
    const char *token = strfield(0, "token");
    byte check[32];
    if (!token || decode(token, check, 32) != 32)
        goto end;
    wipe(check, sizeof check);
    snprintf(json, sizeof json, "{\"code\":\"%s\",\"token\":\"%s\"}", code, token);
    snprintf(msg, sizeof msg, "kernelui.pages.dev/pair  %.4s-%s", code, code + 4);
    notice(msg);
    waiting = 1;
    for (int i = 0; i < 100 && time(NULL) < exp; i++) {
        sleep(3);
        if (syscall(SYS_ioctl, ai, CANCELLED, 0) != 0) {
            cancelled = 1;
            break;
        }
        status = post("/api/pair/fetch", json, NULL);
        if (status == 204 || status == 503 || !status)
            continue;
        if (status != 200 || !parse(reply))
            break;
        waiting = 0;
        const char *eph = strfield(0, "eph"), *iv = strfield(0, "nonce"), *ct = strfield(0, "ct");
        if (!eph || !iv || !ct)
            break;
        size_t n = unseal(secret, code, eph, iv, ct, plain);
        if (!valid_key(plain, n) || !random_fill(record, 32 + NONCE))
            break;
        byte copy[KEY_MAX];
        memcpy(copy, plain, n);
        ok = crypt_box(1, record, record + 32, domain, plain, n) &&
             syscall(SYS_ioctl, ai, STORE, record, 32 + NONCE + n + TAG) == 0;
        if (ok)
            identify(copy, n, 0);
        wipe(copy, sizeof copy);
        break;
    }
    if (waiting)
        post("/api/pair/cancel", json, NULL);
end:
    wipe(secret, sizeof secret);
    wipe(json, sizeof json);
    wipe(reply, sizeof reply);
    if (cancelled)
        notice("Pairing cancelled");
    else if (!ok)
        notice("Pair failed. Check network and clock, then retry.");
    return ok;
}

static char request[65536];
static size_t posn;
static int append(const char *s) {
    size_t n = strlen(s);
    if (n >= sizeof request - posn)
        return 0;
    memcpy(request + posn, s, n + 1);
    posn += n;
    return 1;
}
static int escape(const char *s) {
    for (; *s; s++) {
        unsigned char c = *s;
        if (c < 32 || c == '"' || c == '\\') {
            char code[7];
            snprintf(code, sizeof code, "\\u%04x", c);
            if (!append(code))
                return 0;
        } else if (posn + 1 < sizeof request)
            request[posn++] = c;
        else
            return 0;
    }
    request[posn] = 0;
    return 1;
}
static int ask(const char *prompt, const char *ctx, int n) {
    if (!frame("KUI_BEGIN"))
        return 0;
    int ok = 0;
    if (!n) {
        const char *example = strstr(prompt, "synth")                                ? demo_synth
                              : strstr(prompt, "plasma") || strstr(prompt, "shader") ? demo_plasma
                              : strstr(prompt, "theme") ? demo_theme
                                                        : demo_inspector;
        ok = content(example) && emit_statement();
    } else if (n > 0 && valid_key(plain, n) && append("{\"model\":\"") && escape(model) &&
               append("\",\"stream\":true,\"temperature\":0.35,\"messages\":[{\"role\":\"system\","
                      "\"content\":\"") &&
               escape(instructions) &&
               append("\"},{\"role\":\"user\",\"content\":\"Current kui kernel state: ") &&
               escape(ctx) && append("\\nUser request: ") && escape(prompt) && append("\"}]}")) {
        int status = post("/v1/chat/completions", request, (char *)plain);
        ok = status == 200 && finish_stream();
        if (!ok)
            fprintf(stderr, "gateway: incomplete response (HTTP %d)\n", status);
    }
    if (!ok)
        frame("KUI_ERR:Gateway request failed or incomplete");
    return frame("KUI_END") && ok;
}
int main(int argc, char **argv) {
    if (argc < 2 || argc > 3) {
        puts("gateway pair | key | forget | status | ask \"prompt\"");
        return 1;
    }
    ai = open("/dev/ai0", O_WRONLY | O_CLOEXEC);
    if (ai < 0) {
        puts("Gateway busy or unavailable");
        return 1;
    }
    int ok = 0;
    if (!strcmp(argv[1], "forget") && argc == 2) {
        ok = syscall(SYS_ioctl, ai, FORGET, 0) == 0;
        if (ok)
            frame("EMPTY");
        notice(ok ? "Key forgotten" : "Could not forget key");
    } else {
        int n = load();
        if (!strcmp(argv[1], "ask") && argc == 3)
            ok = ask(argv[2], "", n);
        else if (!strcmp(argv[1], "desktop") && argc == 2) {
            static char input[16385];
            size_t len = fread(input, 1, sizeof input - 1, stdin);
            char *ctx = memchr(input, '\n', len);
            if (ctx) {
                *ctx++ = 0;
                ok = ask(input, ctx, n);
            }
        } else if (n < 0)
            notice("Vault unavailable or damaged");
        else if (argc == 2 && (!strcmp(argv[1], "key") || !strcmp(argv[1], "status") ||
                               !strcmp(argv[1], "pair"))) {
            if (n) {
                identify(plain, n, !strcmp(argv[1], "key"));
                ok = 1;
            } else if (!strcmp(argv[1], "pair"))
                ok = pair();
            else {
                frame("EMPTY");
                notice("No key. Demo mode");
                ok = !strcmp(argv[1], "status");
            }
        } else
            notice("Unknown gateway command");
    }
    wipe(record, sizeof record);
    close(ai);
    return ok ? 0 : 1;
}
