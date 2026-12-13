// HTTP chunks, SSE records, JSON strings and OpenUI lines have independent
// boundaries. Only emit complete statements, never raw response bytes.
#include "gateway-json.h"
static char statement[4097], event[32768], row[32768];
static size_t pending, event_len, row_len;
static int done, stopped, saw_cr, emitted;
static int emit_statement(void) {
    while (pending && statement[pending - 1] == '\r')
        pending--;
    statement[pending] = 0;
    const char *p = statement + 4;
    while (isspace((unsigned char)*p))
        p++;
    if (strchr(p, '\r'))
        return 0;
    if (*p && strncmp(p, "```", 3)) {
        if (!frame(statement))
            return 0;
        emitted++;
    }
    pending = 4;
    return 1;
}
static int content(const char *s) {
    if (!pending) {
        memcpy(statement, "OUI:", 4);
        pending = 4;
    }
    for (; *s; s++) {
        if (*s == '\n') {
            if (!emit_statement())
                return 0;
        } else if (pending < sizeof statement - 1)
            statement[pending++] = *s;
        else
            return 0;
    }
    return 1;
}
static int dispatch(void) {
    if (!event_len)
        return 1;
    event[event_len] = 0;
    event_len = 0;
    if (done)
        return 0;
    if (!strcmp(event, "[DONE]")) {
        done = 1;
        return 1;
    }
    if (!parse(event) || field(0, "error") >= 0)
        return 0;
    int a = field(0, "choices");
    if (a < 0 || nodes[a].kind != '[')
        return 0;
    if (nodes[a].end == a + 1)
        return 1; // usage only
    int d = field(a + 1, "delta"), f = field(a + 1, "finish_reason");
    const char *text = strfield(d, "content");
    if (text && (*text && stopped))
        return 0;
    if (f >= 0 && nodes[f].kind != 'n') {
        if (nodes[f].kind != '"' || strcmp(nodes[f].text, "stop"))
            return 0;
        stopped = 1;
    }
    return !text || content(text);
}
static int sse(const unsigned char *p, size_t n) {
    for (size_t i = 0; i < n; i++) {
        unsigned char ch = p[i];
        if (!ch)
            return 0;
        if (saw_cr && ch == '\n') {
            saw_cr = 0;
            continue;
        }
        saw_cr = ch == '\r';
        if (ch != '\r' && ch != '\n') {
            if (row_len == sizeof row - 1)
                return 0;
            row[row_len++] = ch;
            continue;
        }
        row[row_len] = 0;
        if (!row_len) {
            if (!dispatch())
                return 0;
        } else if (!strncmp(row, "data:", 5)) {
            char *s = row + 5;
            if (*s == ' ')
                s++;
            size_t len = strlen(s);
            if (event_len + len + 1 >= sizeof event)
                return 0;
            if (event_len)
                event[event_len++] = '\n';
            memcpy(event + event_len, s, len);
            event_len += len;
        }
        row_len = 0;
    }
    return 1;
}
static int finish_stream(void) {
    return !row_len && !event_len && (done || stopped) && (!pending || emit_statement()) && emitted;
}
