/* ESP-AT station adapter on COM2, 115200 8N1. The radio stores its own
 * station profile. Passive receive keeps TLS records binary-safe. */
#ifndef KUI_ESP_AT_H
#define KUI_ESP_AT_H
#include <errno.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <time.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <arpa/inet.h>

static unsigned char rx[512];
static size_t pos, available;
static char answer[1024];

static long long millis(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000LL + ts.tv_nsec / 1000000;
}

static int serial_send(const void *buf, size_t n) {
    const unsigned char *p = buf;
    long long end = millis() + 4000;
    while (n) {
        long k = syscall(0x4b04, 2, p, n);
        if (k < 0 || millis() >= end)
            return 0;
        if (!k)
            usleep(1000);
        p += k;
        n -= k;
    }
    return 1;
}

static int next_byte(long long end) {
    while (pos == available) {
        long k = syscall(0x4b04, 1, rx, sizeof rx);
        if (k < 0 || millis() >= end)
            return -1;
        if (!k)
            usleep(1000);
        pos = 0;
        available = k;
    }
    return rx[pos++];
}

static int until(const char *marker, int ms) {
    long long end = millis() + ms;
    size_t len = strlen(marker);
    for (size_t i = 0; i < sizeof answer - 1;) {
        int c = next_byte(end);
        if (c <= 0)
            return 0;
        answer[i++] = c;
        answer[i] = 0;
        if (i >= len && !memcmp(answer + i - len, marker, len))
            return 1;
        if (strstr(answer, "\r\nERROR\r\n") || strstr(answer, "\r\nFAIL\r\n"))
            return 0;
    }
    return 0;
}

static int at(const char *cmd, const char *marker, int ms) {
    return serial_send(cmd, strlen(cmd)) && serial_send("\r\n", 2) && until(marker, ms);
}

#define AT_OK "\r\nOK\r\n"
static const char no_radio[] = "ESP-AT unavailable. Check COM2.";
static const char *station_error(int reconnect) {
    // COM2 is owned until process exit. A pair session opens several TLS
    // connections and cannot claim the same UART again on every poll.
    static int claimed;
    if (!claimed) {
        if (syscall(0x4b04, 0, 0, 0) < 0)
            return errno == ENODEV ? no_radio : "Cannot open COM2. Check fetch -w.";
        claimed = 1;
    }
    if (!at("AT", AT_OK, 1500) || !at("ATE0", AT_OK, 1500))
        return "ESP-AT not responding. Check COM2.";
    if (reconnect && !at("AT+CWJAP", AT_OK, 30000))
        return "ESP-AT reconnect failed. Check the saved profile.";
    if (!at("AT+CWSTATE?", AT_OK, 2000))
        return "Station check failed. Run fetch -w.";
    if (!strstr(answer, "+CWSTATE:2,"))
        return "ESP-AT offline. Run fetch -w reconnect";
    return NULL;
}

static int station(int reconnect) {
    return station_error(reconnect) == NULL;
}

static int wifi_lookup(const char *host, char ip[INET_ADDRSTRLEN]) {
    char cmd[300];
    if (!*host || strlen(host)>253 || strspn(host,"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-")!=strlen(host)) return 0;
    snprintf(cmd,sizeof cmd,"AT+CIPDOMAIN=\"%s\"",host);
    if (!station(0) || !at(cmd,AT_OK,8000)) return 0;
    char *p=strstr(answer,"+CIPDOMAIN:");
    if (!p) return 0;
    p+=strlen("+CIPDOMAIN:");
    size_t n=strcspn(p,"\r\n");
    if (!n || n>=INET_ADDRSTRLEN) return 0;
    memcpy(ip,p,n);
    ip[n]=0;
    struct in_addr addr;
    return inet_pton(AF_INET,ip,&addr)==1;
}

static void wifi_close(void) { at("AT+CIPCLOSE", AT_OK, 1500); }

static const char *wifi_open_error(const char *host, int port) {
    const char *error = station_error(0);
    if (error)
        return error;
    char cmd[320];
    snprintf(cmd, sizeof cmd, "AT+CIPSTART=\"TCP\",\"%s\",%d", host, port);
    if (!at("AT+CIPMUX=0", AT_OK, 1500) || !at("AT+CIPRECVTYPE=1", AT_OK, 1500) ||
        !at(cmd, AT_OK, 15000))
        return "Radio connection failed. Check ESP-AT with fetch -w.";
    return NULL;
}

// Keep the SDK's boolean API for callers that open TCP directly.
static int wifi_open(const char *host, int port) {
    return wifi_open_error(host, port) == NULL;
}

static int wifi_write(void *ctx, const unsigned char *p, size_t n) {
    (void)ctx;
    if (n > 1024)
        n = 1024;
    char cmd[40];
    snprintf(cmd, sizeof cmd, "AT+CIPSEND=%zu", n);
    if (!at(cmd, ">", 2500) || !serial_send(p, n) || !until("SEND OK\r\n", 6000))
        return -1;
    return (int)n;
}

static int wifi_read(void *ctx, unsigned char *p, size_t n) {
    (void)ctx;
    long long end = millis() + 8000;
    if (n > 512)
        n = 512;
    char cmd[48];
    snprintf(cmd, sizeof cmd, "AT+CIPRECVDATA=%zu", n);
    while (!at(cmd, "+CIPRECVDATA:", 1200)) {
        if (millis() >= end)
            return -1;
        usleep(20000);
    }
    int len = 0;
    for (;;) {
        int c = next_byte(end);
        if (c == ',')
            break;
        if (c < '0' || c > '9' || (len = len * 10 + c - '0') > (int)n)
            return -1;
    }
    for (int i = 0; i < len; i++) {
        int c = next_byte(end);
        if (c < 0)
            return -1;
        p[i] = c;
    }
    return len && until(AT_OK, 1500) ? len : -1;
}
#endif
