// The production client has no endpoint or CA override. Only the disposable
// test image can direct a credential to the loopback TLS fixture.
#define _GNU_SOURCE
#include "https.h"
#include "pair.h"
#include <errno.h>
#include <fcntl.h>
#include <sys/syscall.h>

enum { LOAD = 0x4b10, STORE, FORGET, PERSISTENT, KEYPAIR, CANCELLED, NET_STATE, NET_INTERFACE, WAT_SESSION };
static int ai, nebius, wat;
// No caller-provided host. A paired credential only ever goes to Thesys.
static const char nebius_model[] = "deepseek-ai/DeepSeek-V4.1-Flash-1017";
static char adapter[32];
static const char *route;
static void select_route(void) {
    long n = syscall(SYS_ioctl, ai, NET_INTERFACE, adapter);
    if (n > 0 && n < (long)sizeof adapter)
        adapter[n] = 0;
    else
        adapter[0] = 0;
    route = adapter[0] ? adapter : "Unavailable";
}
static int frame(const char *s) {
    // Wat accepts only its private card protocol, never Gateway telemetry.
    if (wat && (!strncmp(s, "STAGE:", 6) || !strncmp(s, "HTTP:", 5)))
        return 1;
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
// NET_STATE reports the actual probe, link and DHCP state, not the
// presence of a resolver file. A configured static fallback may still work.
enum { NO_DEVICE = 1, NO_LINK, NO_LEASE, INIT_FAILED, NO_DNS };
static const char *network_error(const char *fallback, int explicit_dns) {
    // Consult the primary NIC for socket failures or absent COM2.
    // An ESP-AT station failure and local TLS setup errors stand on their own.
    if (fallback != no_radio && fallback != dns_failure && fallback != tcp_failure)
        return fallback;
    long state = syscall(SYS_ioctl, ai, NET_STATE, 0);
    if (state == NO_DNS && (explicit_dns || fallback == tcp_failure))
        return fallback;
    switch (state) {
    case NO_DEVICE: return "No supported network device. Check the adapter.";
    case NO_LINK:
        return !strcmp(adapter, "Intel 8260") ? "Wi-Fi link down. Check F1 and reboot."
                                               : "No Ethernet link. Check the cable.";
    case NO_LEASE: return "No DHCP lease. Check router DHCP and reboot.";
    case INIT_FAILED: return "I219 setup failed. Check the i219 boot message.";
    case NO_DNS: return "No DNS server. Check router DHCP settings.";
    default: return fallback;
    }
}

static const char *tls_error(int error) {
    switch (error) {
    case BR_ERR_X509_TIME_UNKNOWN:
        return "UTC unavailable. Check System > Clock.";
    case BR_ERR_X509_EXPIRED:
        // BearSSL uses one code for both ends of the validity interval.
        return "TLS date mismatch. Check System > Clock or certificate.";
    default:
        return "TLS failed. Check server trust and TLS 1.2 support.";
    }
}

// A valid certificate may span months while the relay accepts only a
// short-lived publish. Inspect its authenticated Date on HTTP 400 only.
// Never set the clock from the network or retry without verification.
static int relay_skew(void) {
    char header[512];
    for (int i = 0; i < 64 && line(header, sizeof header) && *header; i++) {
        if (strncasecmp(header, "Date: ", 6))
            continue;
        struct tm tm = {0};
        char *end = strptime(header + 6, "%a, %d %b %Y %H:%M:%S GMT", &tm);
        if (!end || *end)
            return 0;
        time_t delta = timegm(&tm) - time(NULL);
        return delta >= 300 || delta < -300;
    }
    return 0;
}

enum { STREAM_IDLE_MS = 60000, NEBIUS_FIRST_CHUNK_MS = 120000 };

static int stream_chunk(const unsigned char *data, size_t len) {
    read_timeout = STREAM_IDLE_MS;
    return sse(data, len);
}

static const char *failure;
static int post(const char *path, const char *json, const char *key) {
    const char *host = !key ? "kernelui.pages.dev" :
                       nebius ? "api.tokenfactory.nebius.com" : "api.thesys.dev";
    int port = 443, status = 0;
    char *server = NULL, *root = NULL;
#ifdef GATEWAY_FIXTURE
    if (!nebius)
        host = "ok.test";
    port = GATEWAY_FIXTURE;
    server = FIXTURE_DNS;
    root = "/home/ca.der";
#endif
    length = 0;
    wipe(reply, sizeof reply);
    char headers[KEY_MAX + 512];
    read_timeout = key ? STREAM_IDLE_MS : 12000;
    // With no LAN resolver, use the already associated ESP-AT station.
    select_route();
    int radio = strcmp(adapter, "Intel 8260") && !server && access("/etc/resolv.conf", R_OK) != 0;
    failure = NULL;
    read_timed_out = 0;
    // Try the selected transport first. Link state can change during DNS,
    // and an explicit resolver does not need the DHCP nameserver.
    if (key) frame("STAGE:DNS/TCP");
    const char *err = connect_tls(host, port, server, root, radio);
    if (radio && err != no_radio)
        route = "ESP-AT COM2";
    if (err) {
        if (key && err == dns_failure) frame("STAGE:DNS");
        if (key && err == tcp_failure) frame("STAGE:TCP");
        failure = network_error(err, server != NULL);
        goto end;
    }
    if (key) frame("STAGE:TLS");
    int n = snprintf(headers, sizeof headers,
                     "POST %s HTTP/1.1\r\nHost: %s\r\nUser-Agent: kui-gateway/1\r\n"
                     "Content-Type: application/json\r\nAccept: %s\r\n%s%s%s"
                     "Content-Length: %zu\r\nConnection: close\r\n\r\n",
                     path, host, key ? "text/event-stream" : "application/json",
                     key ? "Authorization: Bearer " : "", key ? key : "", key ? "\r\n" : "",
                     strlen(json));
    if (n <= 0 || n >= (int)sizeof headers) {
        failure = "Request too large. Check the key length.";
    } else if (br_sslio_write_all(&tls, headers, n) ||
               br_sslio_write_all(&tls, json, strlen(json)) || br_sslio_flush(&tls)) {
        failure = tls_error(br_ssl_engine_last_error(&client.eng));
    } else {
        // A long first generation can exceed the normal idle wait. Keep the
        // original handshake and inter-chunk timeouts and never replay a POST.
        if (key && nebius)
            read_timeout = NEBIUS_FIRST_CHUNK_MS;
        if (key) frame("STAGE:connected");
        status = response(key ? stream_chunk : collect);
        if (key && !status && read_timed_out) frame("STAGE:reply timeout");
        if (key && status >= 100 && status <= 599) {
            char result[16];
            snprintf(result, sizeof result, "HTTP:%d", status);
            frame(result);
        }
        if (status == 400 && !key && relay_skew())
            failure = "Clock skew. Correct UTC in System > Clock.";
        else if (!status)
            failure = read_timed_out ? "Timed out waiting for HTTPS reply."
                                     : "Incomplete HTTPS reply. Retry the connection.";
    }
end:
    if (key) frame("STAGE:closing");
    if (fd >= 0)
        close(fd);
    if (radio && !err)
        wifi_close();
    fd = -1;
    if (key) frame("STAGE:wiping");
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
    const char *problem = "Key generation failed. Enable RDRAND and retry.";
    // The relay needs a Unix expiry. Local polling uses CLOCK_MONOTONIC
    // so an edit in System > Clock cannot shorten or extend the session.
    const int lifetime = 300;
    const long long deadline = millis() + lifetime * 1000LL;
    time_t exp = time(NULL) + lifetime;
    if (!strcmp(adapter, "Intel 8260") && syscall(SYS_ioctl, ai, PERSISTENT, 0) != 1) {
        problem = "Missing tagged /home. Attach it and reboot.";
        goto end;
    }
    if (syscall(SYS_ioctl, ai, KEYPAIR, secret) != 0)
        goto end;
    identity(secret + 32, pub, code);
    snprintf(json, sizeof json, "{\"code\":\"%s\",\"pub\":\"%s\",\"exp\":%lld}", code, pub,
             (long long)exp);
    int status = post("/api/pair/publish", json, NULL);
    problem = failure ? failure : "Relay rejected pairing. Request a new code.";
    if (status != 200 || !parse(reply))
        goto end;
    problem = "Invalid relay response. Retry pairing.";
    const char *token = strfield(0, "token");
    byte check[32];
    if (!token || decode(token, check, 32) != 32)
        goto end;
    wipe(check, sizeof check);
    snprintf(json, sizeof json, "{\"code\":\"%s\",\"token\":\"%s\"}", code, token);
#ifdef GATEWAY_FIXTURE
    // The offline relay already has the code. Keep it out of test captures.
    snprintf(msg, sizeof msg, "kernelui.pages.dev/pair  ****-****");
#else
    snprintf(msg, sizeof msg, "kernelui.pages.dev/pair  %.4s-%s", code, code + 4);
#endif
    notice(msg);
    problem = "Code expired. Request a new code.";
    waiting = 1;
    const char *retry = NULL;
    for (int i = 0; i < 100 && millis() < deadline; i++) {
        sleep(3);
        if (syscall(SYS_ioctl, ai, CANCELLED, 0) != 0) {
            cancelled = 1;
            break;
        }
        if (millis() >= deadline)
            break;
        status = post("/api/pair/fetch", json, NULL);
        if (status == 204 || status == 503 || !status) {
            problem = failure ? failure : status == 204 ? "Code expired. Request a new code."
                                                       : "Relay busy. Retry pairing later.";
            // The same code and token remain valid during a transient failure.
            const char *next = status == 204 ? NULL : problem;
            if (next != retry) {
                char line[144];
                // Reserve manual recovery instructions for the final failure.
                const char *reason = next ? next : "";
                const char *end = strstr(reason, ". ");
                int len = end ? (int)(end - reason + 1) : (int)strlen(reason);
                snprintf(line, sizeof line, "RETRY:%.*s", len, reason);
                frame(line);
                if (next)
                    fprintf(stderr, "gateway: %.*s Retrying.\n", len, reason);
                retry = next;
            }
            continue;
        }
        if (status != 200 || !parse(reply)) {
            problem = failure ? failure : "Relay session ended. Request a new code.";
            break;
        }
        problem = "Invalid sealed key. Pair again from your phone.";
        waiting = 0;
        const char *eph = strfield(0, "eph"), *iv = strfield(0, "nonce"), *ct = strfield(0, "ct");
        if (!eph || !iv || !ct)
            break;
        size_t n = unseal(secret, code, eph, iv, ct, plain);
        if (!valid_key(plain, n) || !random_fill(record, 32 + NONCE))
            break;
        problem = "Cannot save key. Check the home disk and retry.";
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
    else if (!ok) {
        char diagnostic[132];
        if (!strcmp(route, "Unavailable"))
            snprintf(diagnostic, sizeof diagnostic, "%s", problem);
        else
            snprintf(diagnostic, sizeof diagnostic, "%s: %s", route, problem);
        notice(diagnostic);
    }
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
// Keep edits tied to the revision the desktop supplied for this request.
static int demo_revision(const char *ctx, const char *registry, const char *id) {
    const char *entry = strstr(ctx, registry);
    if (entry) {
        entry += strlen(registry);
        while (*entry && *entry != ']') {
            if (!strncmp(entry, id, strlen(id))) {
                const char *digits = entry + strlen(id);
                size_t n = strspn(digits, "0123456789");
                char revision[21];
                if (!n || n >= sizeof revision || (digits[n] != ',' && digits[n] != ']'))
                    return 0;
                memcpy(revision, digits, n);
                revision[n] = 0;
                return content(revision);
            }
            entry += strcspn(entry, ",]");
            if (*entry == ',')
                entry++;
        }
    }
    return content("0");
}
#include "gateway-prompt.h"

// The desktop accepts only this small Wat dialect. The host supplies the
// command and the exact target, neither of which belongs in this request.
static const char wat_instructions[] =
    "Explain one kui Terminal failure in Wat OpenUI Lang. Return only these lines, no fences. "
    "Replace the three quoted descriptions with concise printable ASCII. Title max 34 chars, "
    "cause max 122, tip max 100. Do not invent facts, paths, commands, or tools. "
    "mkdir_and_rerun means a missing folder was verified. correct_builtin means a known typo. "
    "Replace TOOL with the exact allowed tool. If none, replace [button] with [] and omit the last two lines.\n"
    "root = Screen([card])\n"
    "card = FixCard(\"Short title\", \"What went wrong\", [tip], [button])\n"
    "tip = Text(\"A lesson for next time\")\n"
    "change = Mutation(\"TOOL\")\n"
    "button = ActionButton(@Run(change))";

static int ask(const char *prompt, const char *ctx, int n) {
    if (!frame("KUI_BEGIN"))
        return 0;
    int ok = 0;
    if (!n && !wat) {
        int command = demo_command(prompt + (*prompt == '/'), ctx);
        if (command < 0) {
            const char *example = strcasestr(prompt, "synth") ? demo_synth
                                : strcasestr(prompt, "plasma") || strcasestr(prompt, "shader") ? demo_plasma
                                : strcasestr(prompt, "theme") ? demo_theme : demo_inspector;
            command = content(example);
        }
        ok = command && emit_statement();
    } else if (n > 0 && valid_key(plain, n) && append("{\"model\":\"") && escape(nebius ? nebius_model : model) &&
               append("\",\"stream\":true,\"temperature\":0.35,\"messages\":[{\"role\":\"system\","
                      "\"content\":\"") &&
               escape(wat ? wat_instructions : instructions) &&
               append("\"},{\"role\":\"user\",\"content\":\"") &&
               (wat || (append("Current kui kernel state: ") && escape(ctx) && append("\\nUser request: "))) &&
               escape(prompt) && append("\"}]}")) {
        int status = post("/v1/chat/completions", request, (char *)plain);
        frame("STAGE:finish");
        ok = status == 200 && finish_stream();
        if (!ok && !failure) {
            static char why[80];
            snprintf(why, sizeof why, "%s incomplete response (HTTP %d)",
                     nebius ? "Nebius" : "Gateway", status);
            failure = why;
        }
    }
    if (!ok) {
        if (n > 0) frame("STAGE:error");
        if (failure)
            fprintf(stderr, "gateway: %s via %s\n", failure, route);
        char line[144];
        snprintf(line, sizeof line, "KUI_ERR:%s: %s", route,
                 failure ? failure : "Gateway request failed or incomplete");
        frame(line);
    }
    if (n > 0) frame("STAGE:end");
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
    wat = argc == 2 && (!strcmp(argv[1], "wat") || !strcmp(argv[1], "wat-nebius"));
    // A normal shell exec cannot supply arbitrary stdin to a Wat session.
    if (wat && syscall(SYS_ioctl, ai, WAT_SESSION, 0) != 1) {
        puts("Wat requires a desktop failure snapshot.");
        return 1;
    }
    frame(!strcmp(argv[1], "pair") ? "STAGE:pairing" : "STAGE:credentials");
    select_route();
    int ok = 0;
    if (!strcmp(argv[1], "forget") && argc == 2) {
        ok = syscall(SYS_ioctl, ai, FORGET, 0) == 0;
        if (ok)
            frame("EMPTY");
        notice(ok ? "Key forgotten" : "Could not forget key");
    } else {
        nebius = argc == 2 && (!strcmp(argv[1], "nebius") || !strcmp(argv[1], "wat-nebius"));
        int n = nebius ? (int)syscall(0x4b07, plain, KEY_MAX - 1) : load();
        if (nebius) {
            if (n <= 0 || n >= KEY_MAX) {
                n = -1;  // no demo or fallback to a different provider
                failure = "Nebius key unavailable. Open /keys in Run.";
            } else {
                plain[n] = 0;
            }
        }
        if (!strcmp(argv[1], "ask") && argc == 3)
            ok = ask(argv[2], "", n);
        else if (wat || nebius || (!strcmp(argv[1], "desktop") && argc == 2)) {
            static char input[16385];
            frame("STAGE:input");
            size_t len = 0;
            while (len < sizeof input - 1) {
                ssize_t nr = read(STDIN_FILENO, input + len, sizeof input - 1 - len);
                if (nr < 0 && errno == EINTR)
                    continue;
                if (nr <= 0) {
                    if (nr < 0) len = 0;
                    break;
                }
                len += (size_t)nr;
            }
            char *ctx = memchr(input, '\n', len);
            if (wat) {
                ok = ask(input, "", n);
            } else if (ctx) {
                *ctx++ = 0;
                ok = ask(input, ctx, n);
            } else {
                frame("KUI_ERR:Gateway input missing or unreadable");
                frame("KUI_END");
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
