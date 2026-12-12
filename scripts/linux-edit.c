/* A freestanding x86-64 editor. All I/O uses ordinary Linux syscalls. */
#include "linux-entry.h"
#define CAP 32768
static unsigned char text[CAP + 1], out[1024], original[36], raw[36];
static long len, pos, row, col, first, left, rows, cols, used;
static int dirty, confirm, state, seq;
static const char *path, *message;

static long length(const char *s) {
    long n = 0;
    while (s[n])
        n++;
    return n;
}
static int write_bytes(long fd, const void *data, long count) {
    const unsigned char *p = data;
    while (count) {
        long n = call(1, fd, (long)p, count);
        if (n == -4)
            continue;
        if (n <= 0)
            return 0;
        p += n;
        count -= n;
    }
    return 1;
}
static int failed;
static void flush(void) {
    if (!failed && !write_bytes(1, out, used))
        failed = 1;
    used = 0;
}
static void emit(unsigned char c) {
    if (used == sizeof out)
        flush();
    out[used++] = c;
}
static void print(const char *s) {
    while (*s)
        emit(*s++);
}
static void number(long value) {
    if (value >= 10)
        number(value / 10);
    emit('0' + value % 10);
}
static void at(long r, long c) {
    print("\033[");
    number(r);
    emit(';');
    number(c);
    emit('H');
}
static long start(long p) {
    while (p > 0 && text[p - 1] != '\n')
        p--;
    return p;
}
static long end(long p) {
    while (p < len && text[p] != '\n')
        p++;
    return p;
}
static void vertical(int n) {
    long offset = pos - start(pos);
    long p = n > 0 ? end(pos) : start(pos);
    if (n > 0 && p < len)
        p++;
    else if (n < 0 && p > 0)
        p = start(p - 1);
    else
        return;
    long limit = end(p);
    pos = p + offset < limit ? p + offset : limit;
}
static void resize(void) {
    unsigned short size[4];
    if (!call(16, 1, 0x5413, (long)size)) {
        rows = size[0];
        cols = size[1];
        if (rows < 4)
            rows = 4;
        if (cols < 8)
            cols = 8;
        if (rows > 120)
            rows = 120;
        if (cols > 300)
            cols = 300;
    }
}
static void redraw(void) {
    resize();
    row = 0;
    for (long i = 0; i < pos; i++)
        if (text[i] == '\n')
            row++;
    col = pos - start(pos);
    if (row < first)
        first = row;
    if (row >= first + rows - 2)
        first = row - rows + 3;
    if (col < left)
        left = col;
    if (col >= left + cols)
        left = col - cols + 1;
    print("\033[?25l\033[H\033[30;46m\033[2K edit  ");
    for (long i = 0; path[i] && i < cols - 11; i++)
        emit(path[i] >= 32 && path[i] <= 126 ? path[i] : '?');
    if (dirty)
        print(" *");
    print("\033[0m");
    long p = 0;
    for (long r = 0; r < first && p < len; r++)
        p = end(p) + 1;
    for (long r = 0; r < rows - 2; r++) {
        at(r + 2, 1);
        print("\033[2K");
        long limit = end(p);
        for (long i = p + left; i < limit && i < p + left + cols; i++) {
            unsigned char c = text[i];
            emit(c >= 32 && c <= 126 ? c : ' ');
        }
        p = limit + 1;
    }
    at(rows, 1);
    print("\033[30;47m\033[2K ");
    if (message)
        print(message);
    else {
        print("^S Save   ^Q Quit   ");
        number(row + 1);
        emit(':');
        number(col + 1);
    }
    print("\033[0m");
    at(row - first + 2, col - left + 1);
    print("\033[?25h");
    flush();
}
static void save(void) {
    long fd = call(2, (long)path, 1 | 64 | 512, 0644);
    if (fd < 0) {
        message = "Cannot open file for writing";
        return;
    }
    int ok = write_bytes(fd, text, len);
    if (call(3, fd, 0, 0) < 0 || !ok) {
        message = "Write failed - buffer still modified";
        return;
    }
    dirty = 0;
    message = "Saved";
}
static int key(unsigned char c) {
    if (state == 1) {
        state = (c == '[' || c == 'O') ? 2 : 0;
        seq = 0;
        return 1;
    }
    if (state == 2) {
        if (c >= '0' && c <= '9') {
            seq = (seq * 10 + c - '0') % 100;
            return 1;
        }
        state = 0;
        if (c == 'A')
            vertical(-1);
        if (c == 'B')
            vertical(1);
        if (c == 'C' && pos < len)
            pos++;
        if (c == 'D' && pos > 0)
            pos--;
        if (c == 'H')
            pos = start(pos);
        if (c == 'F')
            pos = end(pos);
        if (c == '~' && (seq == 5 || seq == 6))
            for (long i = 0; i < rows - 2; i++)
                vertical(seq == 5 ? -1 : 1);
        if (c == '~' && seq == 3 && pos < len) {
            pos++;
            c = 127;
        } else
            return 1;
    }
    message = 0;
    if (c == 17 || c == 3) {
        if (!dirty || confirm)
            return 0;
        confirm = 1;
        message = "Modified - ^S saves, ^Q again discards";
        return 1;
    }
    confirm = 0;
    if (c == 27) {
        state = 1;
        return 1;
    }
    if (c == 19) {
        save();
        return 1;
    }
    if (c == 1) {
        pos = start(pos);
        return 1;
    }
    if (c == 5) {
        pos = end(pos);
        return 1;
    }
    if (c == 8 || c == 127) {
        if (pos == 0)
            return 1;
        for (long i = pos; i < len; i++)
            text[i - 1] = text[i];
        pos--;
        len--;
        dirty = 1;
        return 1;
    }
    if (c == '\r')
        c = '\n';
    if (c == '\n' || c == '\t' || (c >= 32 && c <= 126)) {
        if (len == CAP) {
            message = "Buffer full";
            return 1;
        }
        for (long i = len; i > pos; i--)
            text[i] = text[i - 1];
        text[pos++] = c;
        len++;
        dirty = 1;
    }
    return 1;
}
static int error(const char *s) {
    write_bytes(2, s, length(s));
    return 1;
}
int program(long argc, char **argv) {
    if (argc != 2)
        return error("usage: edit FILE\n");
    path = argv[1];
    long fd = call(2, (long)path, 0, 0);
    if (fd >= 0) {
        while (len <= CAP) {
            long n = call(0, fd, (long)text + len, CAP + 1 - len);
            if (n < 0)
                return error("edit: read failed\n");
            if (!n)
                break;
            len += n;
        }
        call(3, fd, 0, 0);
        if (len > CAP)
            return error("edit: file exceeds 32 KiB\n");
    } else if (fd != -2)
        return error("edit: cannot open file\n");
    else
        message = "New file  ^S Save   ^Q Quit";
    if (call(16, 0, 0x5401, (long)original) || call(16, 1, 0x5401, (long)raw))
        return error("edit: foreground terminal required\n");
    for (int i = 0; i < 36; i++)
        raw[i] = original[i];
    for (int i = 0; i < 8; i++)
        raw[i] = 0;
    for (int i = 12; i < 16; i++)
        raw[i] = 0;
    raw[22] = 0;
    raw[23] = 1;
    if (call(16, 0, 0x5402, (long)raw))
        return error("edit: cannot set raw mode\n");
    rows = 24;
    cols = 80;
    print("\033[?1049h\033[?7l\033[2J");
    int active = 1;
    while (active && !failed) {
        if (!state)
            redraw();
        unsigned char keys[64];
        long n = call(0, 0, (long)keys, sizeof keys);
        if (n == -4)
            continue;
        if (n <= 0)
            break;
        for (long i = 0; i < n && active; i++)
            active = key(keys[i]);
    }
    print("\033[0m\033[?7h\033[?25h\033[?1049l");
    flush();
    call(16, 0, 0x5402, (long)original);
    return failed;
}
