// Exercise the public SDK entry point without Fetch or Gateway setting up COM2.
#include <assert.h>
#include <unistd.h>

static long radio(int op, void *data, size_t len);
#define syscall(n, op, data, len) radio(op, (void *)(data), len)
#include "../userspace/esp_at.h"
#undef syscall

static const char *commands[] = {
    "AT", "ATE0", "AT+CWSTATE?", "AT+CIPMUX=0", "AT+CIPRECVTYPE=1",
    "AT+CIPSTART=\"TCP\",\"ok.test\",443", "AT+CIPCLOSE"
};
static int claimed;
static size_t step, written;

static long radio(int op, void *data, size_t len) {
    if (op == 0) {
        assert(!claimed);
        claimed = 1;
        return 0;
    }
    assert(claimed);
    const char *cmd = commands[step];
    if (op == 2) {
        const char *expected = written ? "\r\n" : cmd;
        assert(len == strlen(expected) && !memcmp(data, expected, len));
        written++;
        return len;
    }
    assert(op == 1 && written == 2);
    written = 0;
    const char *reply = !strcmp(cmd, "AT+CWSTATE?") ? "+CWSTATE:2,\"test\"\r\n" AT_OK : AT_OK;
    assert(len >= strlen(reply));
    memcpy(data, reply, strlen(reply));
    step = (step + 1) % (sizeof commands / sizeof commands[0]);
    return strlen(reply);
}

int main(void) {
    for (int i = 0; i < 2; ++i) {
        assert(wifi_open("ok.test", 443));
        wifi_close();
        assert(claimed && step == 0);
    }
    puts("Direct SDK wifi_open checked the station twice and claimed COM2 once");
}
