// Bounded, in-place JSON reader for the relay objects and chat completion
// deltas. Keep subtree boundaries so nested fields cannot shadow top-level ones.
#include <ctype.h>
#include <stdint.h>
#include <string.h>
typedef struct {
    char kind;
    char *text;
    int end;
} Token;
#ifndef JSON_NODES
#define JSON_NODES 512
#endif
static Token nodes[JSON_NODES];
static int used;
static char *cursor;
static void space(void) {
    while (*cursor && strchr(" \t\r\n", *cursor))
        cursor++;
}
static int hex4(void) {
    int v = 0;
    for (int i = 0; i < 4; i++) {
        unsigned c = (unsigned char)*cursor;
        if (!isxdigit(c))
            return -1;
        v = v * 16 + (isdigit(c) ? (int)c - '0' : tolower(c) - 'a' + 10);
        cursor++;
    }
    return v;
}
static int string_value(void) {
    char *p = ++cursor;
    while (*cursor != '"') {
        if ((unsigned char)*cursor < 32)
            return 0;
        if (*cursor != '\\') {
            *p++ = *cursor++;
            continue;
        }
        cursor++;
        if (!*cursor)
            return 0;
        const char *esc = "\"\\/bfnrt", *at = strchr(esc, *cursor++);
        if (at) {
            *p++ = "\"\\/\b\f\n\r\t"[at - esc];
            continue;
        }
        if (cursor[-1] != 'u')
            return 0;
        int cp = hex4();
        if (cp >= 0xd800 && cp <= 0xdbff) {
            if (strncmp(cursor, "\\u", 2))
                return 0;
            cursor += 2;
            int low = hex4();
            if (low < 0xdc00 || low > 0xdfff)
                return 0;
            cp = 0x10000 + ((cp - 0xd800) << 10) + low - 0xdc00;
        }
        if (cp <= 0 || (cp >= 0xdc00 && cp <= 0xdfff))
            return 0;
        if (cp < 128)
            *p++ = cp;
        else {
            if (cp > 0xffff) {
                *p++ = 0xf0 | (cp >> 18);
                *p++ = 0x80 | ((cp >> 12) & 63);
            } else if (cp >= 2048)
                *p++ = 0xe0 | (cp >> 12);
            else
                *p++ = 0xc0 | (cp >> 6);
            if (cp >= 2048)
                *p++ = 0x80 | ((cp >> 6) & 63);
            *p++ = 0x80 | (cp & 63);
        }
    }
    *p = 0;
    cursor++;
    return 1;
}
static int value(int depth) {
    space();
    if (!*cursor || depth > 20 || used == JSON_NODES)
        return 0;
    Token *t = nodes + used++;
    t->kind = *cursor;
    t->text = cursor;
    if (*cursor == '"') {
        t->text++;
        if (!string_value())
            return 0;
    } else if (*cursor == '{' || *cursor == '[') {
        int obj = *cursor++ == '{';
        char end = obj ? '}' : ']';
        space();
        if (*cursor != end)
            for (;;) {
                if (obj) {
                    if (*cursor != '"' || !value(depth + 1))
                        return 0;
                    space();
                    if (*cursor++ != ':')
                        return 0;
                }
                if (!value(depth + 1))
                    return 0;
                space();
                if (*cursor != ',')
                    break;
                cursor++;
                space();
            }
        if (*cursor++ != end)
            return 0;
    } else if (!strncmp(cursor, "true", 4) || !strncmp(cursor, "null", 4))
        cursor += 4;
    else if (!strncmp(cursor, "false", 5))
        cursor += 5;
    else {
        if (*cursor == '-')
            cursor++;
        if (!isdigit((unsigned char)*cursor))
            return 0;
        if (*cursor == '0')
            cursor++;
        else
            while (isdigit((unsigned char)*cursor))
                cursor++;
        if (*cursor == '.') {
            cursor++;
            if (!isdigit((unsigned char)*cursor))
                return 0;
            while (isdigit((unsigned char)*cursor))
                cursor++;
        }
        if (*cursor == 'e' || *cursor == 'E') {
            cursor++;
            if (*cursor == '+' || *cursor == '-')
                cursor++;
            if (!isdigit((unsigned char)*cursor))
                return 0;
            while (isdigit((unsigned char)*cursor))
                cursor++;
        }
    }
    t->end = used;
    return 1;
}
static int parse(char *s) {
    used = 0;
    cursor = s;
    if (!value(0) || nodes[0].kind != '{')
        return 0;
    space();
    return !*cursor;
}
static int field(int root, const char *name) {
    if (root < 0 || nodes[root].kind != '{')
        return -1;
    for (int i = root + 1; i < nodes[root].end; i = nodes[i + 1].end)
        if (!strcmp(nodes[i].text, name))
            return i + 1;
    return -1;
}
static const char *strfield(int root, const char *name) {
    int i = field(root, name);
    return i >= 0 && nodes[i].kind == '"' ? nodes[i].text : NULL;
}
