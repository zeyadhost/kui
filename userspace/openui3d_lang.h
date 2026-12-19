/* OpenUI 3D Lang: a bounded native C subset using OpenUI Lang's statement,
   expression, variable and action syntax. Parsed once; evaluated without
   allocation in the animation loop. */
#ifndef OPENUI3D_LANG_H
#define OPENUI3D_LANG_H

#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef enum {
    O3T_EOF, O3T_IDENT, O3T_VAR, O3T_ACTION, O3T_STR, O3T_NUM,
    O3T_TRUE, O3T_FALSE, O3T_NULL,
    O3T_LP, O3T_RP, O3T_LB, O3T_RB, O3T_LC, O3T_RC,
    O3T_COMMA, O3T_COLON, O3T_DOT, O3T_QUESTION, O3T_EQ,
    O3T_EQEQ, O3T_NE, O3T_LT, O3T_LE, O3T_GT, O3T_GE,
    O3T_PLUS, O3T_MINUS, O3T_STAR, O3T_SLASH, O3T_PERCENT,
    O3T_BANG, O3T_AND, O3T_OR
} O3TokType;

typedef struct {
    O3TokType type;
    char *text;
    double num;
} O3Tok;

typedef enum {
    O3E_NULL, O3E_BOOL, O3E_NUM, O3E_STR, O3E_IDENT, O3E_VAR,
    O3E_ARRAY, O3E_OBJECT, O3E_CALL, O3E_ACTION, O3E_MEMBER,
    O3E_INDEX, O3E_UNARY, O3E_BINARY, O3E_TERNARY
} O3ExprType;

typedef struct O3Expr O3Expr;
struct O3Expr {
    O3ExprType type;
    char *name;
    double num;
    int boolean;
    int op;
    O3Expr **args;
    char **keys;
    int argc;
    O3Expr *a, *b, *c;
};

typedef struct {
    char *name;
    int is_var;
    O3Expr *expr;
} O3Stmt;

typedef struct {
    O3Stmt *items;
    int count, cap;
    char error[160];
    int error_pos;
} O3Program;

typedef enum { O3V_NULL, O3V_NUM, O3V_STR, O3V_BOOL, O3V_EXPR } O3ValueType;
typedef struct {
    O3ValueType type;
    double num;
    const char *str;
    int boolean;
    const O3Expr *expr;
} O3Value;

typedef struct {
    const char *name;
    O3Value value, initial;
    const O3Expr *default_expr;
    int present;
} O3Var;

typedef struct {
    O3Program *program;
    O3Var *vars;
    int var_count;
    int depth;
    const char *err;
} O3Eval;

static void *o3xmalloc(size_t n) {
    void *p = malloc(n ? n : 1);
    if (!p) {
        fputs("openui3d: out of memory\n", stderr);
        exit(1);
    }
    return p;
}
static char *o3xstrndup(const char *s, size_t n) {
    char *p = o3xmalloc(n + 1);
    memcpy(p, s, n);
    p[n] = 0;
    return p;
}
static char *o3xstrdup(const char *s) { return o3xstrndup(s, strlen(s)); }

static void o3t_free(O3Tok *t, int n) {
    for (int i = 0; i < n; i++) free(t[i].text);
    free(t);
}

static int o3lex(const char *s, O3Tok **out, char *err, size_t errcap) {
    int cap = 64, n = 0;
    O3Tok *t = o3xmalloc(cap * sizeof *t);
#define PUSH(TYPEV, TEXTV, NUMV) do { \
        if (n == cap) { cap *= 2; t = realloc(t, cap * sizeof *t); if (!t) exit(1); } \
        t[n].type = (TYPEV); t[n].text = (TEXTV); t[n].num = (NUMV); n++; \
    } while (0)
    for (size_t i = 0;;) {
        unsigned char c = (unsigned char)s[i];
        if (isspace(c)) { i++; continue; }
        if (!c) break;
        if ((c == '/' && s[i+1] == '/') || c == '#') {
            while (s[i] && s[i] != '\n') i++;
            continue;
        }
        if (c == '"' || c == '\'') {
            char quote = c;
            i++;
            size_t mcap = 32, m = 0;
            char *buf = o3xmalloc(mcap);
            while (s[i] && s[i] != quote) {
                char ch = s[i++];
                if (ch == '\\' && s[i]) {
                    ch = s[i++];
                    if (ch == 'n') ch = '\n';
                    else if (ch == 'r') ch = '\r';
                    else if (ch == 't') ch = '\t';
                }
                if (m + 2 >= mcap) { mcap *= 2; buf = realloc(buf, mcap); if (!buf) exit(1); }
                buf[m++] = ch;
            }
            if (s[i] != quote) {
                snprintf(err, errcap, "unterminated string");
                free(buf); o3t_free(t, n); return -1;
            }
            i++;
            buf[m] = 0;
            PUSH(O3T_STR, buf, 0);
            continue;
        }
        if (isdigit(c) || (c == '.' && isdigit((unsigned char)s[i+1]))) {
            char *end = 0;
            double v = strtod(s + i, &end);
            if (end == s + i) {
                snprintf(err, errcap, "invalid number");
                o3t_free(t, n); return -1;
            }
            i = (size_t)(end - s);
            PUSH(O3T_NUM, 0, v);
            continue;
        }
        if (isalpha(c) || c == '_') {
            size_t start = i;
            while (isalnum((unsigned char)s[i]) || s[i] == '_') i++;
            char *word = o3xstrndup(s + start, i - start);
            if (!strcmp(word, "true")) PUSH(O3T_TRUE, word, 1);
            else if (!strcmp(word, "false")) PUSH(O3T_FALSE, word, 0);
            else if (!strcmp(word, "null")) PUSH(O3T_NULL, word, 0);
            else PUSH(O3T_IDENT, word, 0);
            continue;
        }
        if (c == '$' || c == '@') {
            int action = c == '@';
            i++;
            size_t start = i;
            while (isalnum((unsigned char)s[i]) || s[i] == '_') i++;
            if (i == start) {
                snprintf(err, errcap, "expected name after %c", action ? '@' : '$');
                o3t_free(t, n); return -1;
            }
            PUSH(action ? O3T_ACTION : O3T_VAR, o3xstrndup(s + start, i - start), 0);
            continue;
        }
#define TWO(a,b,type) if (c==(a) && s[i+1]==(b)) { PUSH(type,0,0); i+=2; continue; }
        TWO('=','=',O3T_EQEQ) TWO('!','=',O3T_NE) TWO('<','=',O3T_LE) TWO('>','=',O3T_GE)
        TWO('&','&',O3T_AND) TWO('|','|',O3T_OR)
#undef TWO
        i++;
        switch (c) {
        case '(': PUSH(O3T_LP,0,0); break;
        case ')': PUSH(O3T_RP,0,0); break;
        case '[': PUSH(O3T_LB,0,0); break;
        case ']': PUSH(O3T_RB,0,0); break;
        case '{': PUSH(O3T_LC,0,0); break;
        case '}': PUSH(O3T_RC,0,0); break;
        case ',': PUSH(O3T_COMMA,0,0); break;
        case ':': PUSH(O3T_COLON,0,0); break;
        case '.': PUSH(O3T_DOT,0,0); break;
        case '?': PUSH(O3T_QUESTION,0,0); break;
        case '=': PUSH(O3T_EQ,0,0); break;
        case '<': PUSH(O3T_LT,0,0); break;
        case '>': PUSH(O3T_GT,0,0); break;
        case '+': PUSH(O3T_PLUS,0,0); break;
        case '-': PUSH(O3T_MINUS,0,0); break;
        case '*': PUSH(O3T_STAR,0,0); break;
        case '/': PUSH(O3T_SLASH,0,0); break;
        case '%': PUSH(O3T_PERCENT,0,0); break;
        case '!': PUSH(O3T_BANG,0,0); break;
        case ';': break;
        default:
            snprintf(err, errcap, "unexpected character '%c'", c);
            o3t_free(t, n); return -1;
        }
    }
    PUSH(O3T_EOF,0,0);
    *out = t;
    return n;
#undef PUSH
}

typedef struct {
    O3Tok *t;
    int n, pos;
    char error[160];
} O3Parser;

static O3Tok *o3peek(O3Parser *p) { return &p->t[p->pos < p->n ? p->pos : p->n - 1]; }
static int o3is(O3Parser *p, O3TokType type) { return o3peek(p)->type == type; }
static O3Tok o3take(O3Parser *p) { O3Tok t = *o3peek(p); if (p->pos < p->n - 1) p->pos++; return t; }
static int o3accept(O3Parser *p, O3TokType type) {
    if (!o3is(p, type)) return 0;
    p->pos++;
    return 1;
}
static int o3expect(O3Parser *p, O3TokType type, const char *what) {
    if (o3accept(p, type)) return 1;
    snprintf(p->error, sizeof p->error, "expected %s", what);
    return 0;
}
static O3Expr *o3enode(O3ExprType type) {
    O3Expr *e = calloc(1, sizeof *e);
    if (!e) exit(1);
    e->type = type;
    return e;
}
static O3Expr *o3parse_expr(O3Parser *p);

static int o3parse_args(O3Parser *p, O3Expr *e, O3TokType close) {
    int cap = 4;
    e->args = o3xmalloc(cap * sizeof *e->args);
    if (!o3expect(p, O3T_LP, "'('")) return 0;
    while (!o3is(p, O3T_RP) && !o3is(p, O3T_EOF)) {
        if (e->argc == cap) {
            cap *= 2;
            e->args = realloc(e->args, cap * sizeof *e->args);
            if (!e->args) exit(1);
        }
        e->args[e->argc++] = o3parse_expr(p);
        if (p->error[0]) return 0;
        if (!o3accept(p, O3T_COMMA)) break;
    }
    (void)close;
    return o3expect(p, O3T_RP, "')'");
}

static O3Expr *o3parse_primary(O3Parser *p) {
    O3Tok t = o3take(p);
    O3Expr *e = 0;
    switch (t.type) {
    case O3T_NUM: e = o3enode(O3E_NUM); e->num = t.num; break;
    case O3T_STR: e = o3enode(O3E_STR); e->name = o3xstrdup(t.text); break;
    case O3T_TRUE: case O3T_FALSE:
        e = o3enode(O3E_BOOL); e->boolean = t.type == O3T_TRUE; e->num = e->boolean; break;
    case O3T_NULL: e = o3enode(O3E_NULL); break;
    case O3T_VAR: e = o3enode(O3E_VAR); e->name = o3xstrdup(t.text); break;
    case O3T_ACTION:
        e = o3enode(O3E_ACTION); e->name = o3xstrdup(t.text);
        if (o3is(p, O3T_LP) && !o3parse_args(p, e, O3T_RP)) return e;
        break;
    case O3T_IDENT:
        e = o3enode(O3E_IDENT); e->name = o3xstrdup(t.text);
        if (o3is(p, O3T_LP)) {
            e->type = O3E_CALL;
            if (!o3parse_args(p, e, O3T_RP)) return e;
        }
        break;
    case O3T_LP:
        e = o3parse_expr(p);
        if (!p->error[0]) o3expect(p, O3T_RP, "')'");
        break;
    case O3T_LB: {
        e = o3enode(O3E_ARRAY);
        int cap = 4;
        e->args = o3xmalloc(cap * sizeof *e->args);
        while (!o3is(p, O3T_RB) && !o3is(p, O3T_EOF)) {
            if (e->argc == cap) {
                cap *= 2;
                e->args = realloc(e->args, cap * sizeof *e->args);
                if (!e->args) exit(1);
            }
            e->args[e->argc++] = o3parse_expr(p);
            if (p->error[0]) return e;
            if (!o3accept(p, O3T_COMMA)) break;
        }
        o3expect(p, O3T_RB, "']'");
        break;
    }
    case O3T_LC: {
        e = o3enode(O3E_OBJECT);
        int cap = 4;
        e->args = o3xmalloc(cap * sizeof *e->args);
        e->keys = o3xmalloc(cap * sizeof *e->keys);
        while (!o3is(p, O3T_RC) && !o3is(p, O3T_EOF)) {
            O3Tok key = o3take(p);
            if (key.type != O3T_IDENT && key.type != O3T_STR) {
                snprintf(p->error, sizeof p->error, "expected object key");
                return e;
            }
            if (!o3expect(p, O3T_COLON, "':'")) return e;
            if (e->argc == cap) {
                cap *= 2;
                e->args = realloc(e->args, cap * sizeof *e->args);
                e->keys = realloc(e->keys, cap * sizeof *e->keys);
                if (!e->args || !e->keys) exit(1);
            }
            e->keys[e->argc] = o3xstrdup(key.text);
            e->args[e->argc++] = o3parse_expr(p);
            if (p->error[0]) return e;
            if (!o3accept(p, O3T_COMMA)) break;
        }
        o3expect(p, O3T_RC, "'}'");
        break;
    }
    default:
        e = o3enode(O3E_NULL);
        snprintf(p->error, sizeof p->error, "unexpected token in expression");
        return e;
    }

    while (!p->error[0]) {
        if (o3accept(p, O3T_DOT)) {
            O3Tok field = o3take(p);
            if (field.type != O3T_IDENT) {
                snprintf(p->error, sizeof p->error, "expected field name");
                break;
            }
            O3Expr *m = o3enode(O3E_MEMBER);
            m->a = e;
            m->name = o3xstrdup(field.text);
            e = m;
        } else if (o3accept(p, O3T_LB)) {
            O3Expr *m = o3enode(O3E_INDEX);
            m->a = e;
            m->b = o3parse_expr(p);
            o3expect(p, O3T_RB, "']'");
            e = m;
        } else break;
    }
    return e;
}

static O3Expr *o3bin(O3ExprType type, int op, O3Expr *a, O3Expr *b) {
    O3Expr *e = o3enode(type);
    e->op = op;
    e->a = a;
    e->b = b;
    return e;
}
static O3Expr *o3parse_unary(O3Parser *p) {
    if (o3accept(p, O3T_MINUS)) return o3bin(O3E_UNARY, '-', o3parse_unary(p), 0);
    if (o3accept(p, O3T_BANG)) return o3bin(O3E_UNARY, '!', o3parse_unary(p), 0);
    return o3parse_primary(p);
}
static O3Expr *o3parse_factor(O3Parser *p) {
    O3Expr *a = o3parse_unary(p);
    while (!p->error[0]) {
        int op = 0;
        if (o3accept(p, O3T_STAR)) op = '*';
        else if (o3accept(p, O3T_SLASH)) op = '/';
        else if (o3accept(p, O3T_PERCENT)) op = '%';
        else break;
        a = o3bin(O3E_BINARY, op, a, o3parse_unary(p));
    }
    return a;
}
static O3Expr *o3parse_term(O3Parser *p) {
    O3Expr *a = o3parse_factor(p);
    while (!p->error[0]) {
        int op = 0;
        if (o3accept(p, O3T_PLUS)) op = '+';
        else if (o3accept(p, O3T_MINUS)) op = '-';
        else break;
        a = o3bin(O3E_BINARY, op, a, o3parse_factor(p));
    }
    return a;
}
static O3Expr *o3parse_cmp(O3Parser *p) {
    O3Expr *a = o3parse_term(p);
    while (!p->error[0]) {
        int op = 0;
        if (o3accept(p, O3T_LT)) op = O3T_LT;
        else if (o3accept(p, O3T_LE)) op = O3T_LE;
        else if (o3accept(p, O3T_GT)) op = O3T_GT;
        else if (o3accept(p, O3T_GE)) op = O3T_GE;
        else break;
        a = o3bin(O3E_BINARY, op, a, o3parse_term(p));
    }
    return a;
}
static O3Expr *o3parse_eq(O3Parser *p) {
    O3Expr *a = o3parse_cmp(p);
    while (!p->error[0]) {
        int op = 0;
        if (o3accept(p, O3T_EQEQ)) op = O3T_EQEQ;
        else if (o3accept(p, O3T_NE)) op = O3T_NE;
        else break;
        a = o3bin(O3E_BINARY, op, a, o3parse_cmp(p));
    }
    return a;
}
static O3Expr *o3parse_and(O3Parser *p) {
    O3Expr *a = o3parse_eq(p);
    while (!p->error[0] && o3accept(p, O3T_AND))
        a = o3bin(O3E_BINARY, O3T_AND, a, o3parse_eq(p));
    return a;
}
static O3Expr *o3parse_or(O3Parser *p) {
    O3Expr *a = o3parse_and(p);
    while (!p->error[0] && o3accept(p, O3T_OR))
        a = o3bin(O3E_BINARY, O3T_OR, a, o3parse_and(p));
    return a;
}
static O3Expr *o3parse_expr(O3Parser *p) {
    O3Expr *a = o3parse_or(p);
    if (!p->error[0] && o3accept(p, O3T_QUESTION)) {
        O3Expr *e = o3enode(O3E_TERNARY);
        e->a = a;
        e->b = o3parse_expr(p);
        if (!o3expect(p, O3T_COLON, "':'")) return e;
        e->c = o3parse_expr(p);
        return e;
    }
    return a;
}

static void o3program_init(O3Program *p) { memset(p, 0, sizeof *p); }
static int o3program_add(O3Program *p, const char *name, int is_var, O3Expr *expr) {
    if (p->count == p->cap) {
        p->cap = p->cap ? p->cap * 2 : 16;
        p->items = realloc(p->items, p->cap * sizeof *p->items);
        if (!p->items) exit(1);
    }
    p->items[p->count++] = (O3Stmt){o3xstrdup(name), is_var, expr};
    return 0;
}

static int o3parse_program(const char *source, O3Program *program) {
    o3program_init(program);
    O3Tok *tokens = 0;
    char error[160] = {0};
    int n = o3lex(source, &tokens, error, sizeof error);
    if (n < 0) {
        snprintf(program->error, sizeof program->error, "%s", error);
        return -1;
    }
    O3Parser p = {tokens, n, 0, {0}};
    while (!o3is(&p, O3T_EOF) && !p.error[0]) {
        O3Tok first = o3take(&p);
        if (first.type != O3T_IDENT && first.type != O3T_VAR) {
            snprintf(p.error, sizeof p.error, "expected identifier or $variable at statement start");
            break;
        }
        if (!o3expect(&p, O3T_EQ, "'=' after statement name")) break;
        O3Expr *expr = o3parse_expr(&p);
        if (!p.error[0]) o3program_add(program, first.text, first.type == O3T_VAR, expr);
    }
    if (p.error[0]) {
        snprintf(program->error, sizeof program->error, "%s", p.error);
        program->error_pos = p.pos;
        o3t_free(tokens, n);
        return -1;
    }
    o3t_free(tokens, n);
    return program->count ? 0 : -1;
}

static O3Value o3null(void) { O3Value v; memset(&v, 0, sizeof v); return v; }
static O3Value o3num(double x) { O3Value v = o3null(); v.type = O3V_NUM; v.num = x; return v; }
static O3Value o3boolv(int x) { O3Value v = o3null(); v.type = O3V_BOOL; v.boolean = !!x; v.num = v.boolean; return v; }
static O3Value o3strv(const char *s) { O3Value v = o3null(); v.type = O3V_STR; v.str = s; return v; }
static O3Value o3exprv(const O3Expr *e) { O3Value v = o3null(); v.type = O3V_EXPR; v.expr = e; return v; }
static double o3tonum(O3Value v) {
    if (v.type == O3V_NUM) return v.num;
    if (v.type == O3V_BOOL) return v.boolean;
    return 0;
}
static int o3truthy(O3Value v) {
    if (v.type == O3V_BOOL) return v.boolean;
    if (v.type == O3V_NUM) return v.num != 0;
    if (v.type == O3V_STR) return v.str && *v.str;
    if (v.type == O3V_EXPR) return 1;
    return 0;
}

static const O3Stmt *o3find_stmt(O3Program *p, const char *name) {
    for (int i = p->count - 1; i >= 0; i--)
        if (!p->items[i].is_var && !strcmp(p->items[i].name, name)) return &p->items[i];
    return 0;
}
static O3Var *o3find_var(O3Eval *ev, const char *name) {
    for (int i = 0; i < ev->var_count; i++)
        if (!strcmp(ev->vars[i].name, name)) return &ev->vars[i];
    return 0;
}

static const O3Expr *o3object_field_expr(const O3Expr *obj, const char *key) {
    if (!obj || obj->type != O3E_OBJECT) return 0;
    for (int i = 0; i < obj->argc; i++)
        if (!strcmp(obj->keys[i], key)) return obj->args[i];
    return 0;
}

static O3Value o3eval(O3Eval *ev, const O3Expr *e) {
    if (!e || ev->depth > 64) return o3null();
    ev->depth++;
    O3Value out = o3null();
    switch (e->type) {
    case O3E_NULL: break;
    case O3E_BOOL: out = o3boolv(e->boolean); break;
    case O3E_NUM: out = o3num(e->num); break;
    case O3E_STR: out = o3strv(e->name); break;
    case O3E_VAR: {
        O3Var *v = o3find_var(ev, e->name);
        if (v) out = v->value;
        break;
    }
    case O3E_IDENT: {
        const O3Stmt *s = o3find_stmt(ev->program, e->name);
        if (s) out = o3eval(ev, s->expr);
        break;
    }
    case O3E_ARRAY: case O3E_OBJECT: case O3E_CALL: case O3E_ACTION:
        if (e->type == O3E_CALL) {
            const char *fn = e->name;
            double x = e->argc ? o3tonum(o3eval(ev, e->args[0])) : 0;
            double y = e->argc > 1 ? o3tonum(o3eval(ev, e->args[1])) : 0;
            if (!strcmp(fn, "sin")) out = o3num(sin(x));
            else if (!strcmp(fn, "cos")) out = o3num(cos(x));
            else if (!strcmp(fn, "abs")) out = o3num(fabs(x));
            else if (!strcmp(fn, "floor")) out = o3num(floor(x));
            else if (!strcmp(fn, "ceil")) out = o3num(ceil(x));
            else if (!strcmp(fn, "min")) out = o3num(x < y ? x : y);
            else if (!strcmp(fn, "max")) out = o3num(x > y ? x : y);
            else out = o3exprv(e);
        } else out = o3exprv(e);
        break;
    case O3E_MEMBER: {
        O3Value obj = o3eval(ev, e->a);
        const O3Expr *oe = obj.type == O3V_EXPR ? obj.expr : e->a;
        const O3Expr *field = o3object_field_expr(oe, e->name);
        if (field) out = o3eval(ev, field);
        break;
    }
    case O3E_INDEX: {
        O3Value obj = o3eval(ev, e->a);
        int index = (int)o3tonum(o3eval(ev, e->b));
        const O3Expr *arr = obj.type == O3V_EXPR ? obj.expr : e->a;
        if (arr && arr->type == O3E_ARRAY && index >= 0 && index < arr->argc)
            out = o3eval(ev, arr->args[index]);
        break;
    }
    case O3E_UNARY: {
        O3Value a = o3eval(ev, e->a);
        out = e->op == '!' ? o3boolv(!o3truthy(a)) : o3num(-o3tonum(a));
        break;
    }
    case O3E_BINARY: {
        if (e->op == O3T_AND) {
            out = o3boolv(o3truthy(o3eval(ev, e->a)) && o3truthy(o3eval(ev, e->b)));
            break;
        }
        if (e->op == O3T_OR) {
            out = o3boolv(o3truthy(o3eval(ev, e->a)) || o3truthy(o3eval(ev, e->b)));
            break;
        }
        O3Value a = o3eval(ev, e->a), b = o3eval(ev, e->b);
        double x = o3tonum(a), y = o3tonum(b);
        switch (e->op) {
        case '+': out = o3num(x + y); break;
        case '-': out = o3num(x - y); break;
        case '*': out = o3num(x * y); break;
        case '/': out = o3num(y ? x / y : 0); break;
        case '%': out = o3num(y ? fmod(x, y) : 0); break;
        case O3T_EQEQ:
            if (a.type == O3V_STR && b.type == O3V_STR) out = o3boolv(!strcmp(a.str ? a.str : "", b.str ? b.str : ""));
            else out = o3boolv(x == y);
            break;
        case O3T_NE:
            if (a.type == O3V_STR && b.type == O3V_STR) out = o3boolv(strcmp(a.str ? a.str : "", b.str ? b.str : "") != 0);
            else out = o3boolv(x != y);
            break;
        case O3T_LT: out = o3boolv(x < y); break;
        case O3T_LE: out = o3boolv(x <= y); break;
        case O3T_GT: out = o3boolv(x > y); break;
        case O3T_GE: out = o3boolv(x >= y); break;
        }
        break;
    }
    case O3E_TERNARY:
        out = o3truthy(o3eval(ev, e->a)) ? o3eval(ev, e->b) : o3eval(ev, e->c);
        break;
    }
    ev->depth--;
    return out;
}

static int o3eval_prepare(O3Eval *ev, O3Program *program) {
    memset(ev, 0, sizeof *ev);
    ev->program = program;
    for (int i = 0; i < program->count; i++) if (program->items[i].is_var) ev->var_count++;
    ev->vars = calloc(ev->var_count ? ev->var_count : 1, sizeof *ev->vars);
    if (!ev->vars) exit(1);
    int n = 0;
    for (int i = 0; i < program->count; i++) {
        if (!program->items[i].is_var) continue;
        ev->vars[n].name = program->items[i].name;
        ev->vars[n].default_expr = program->items[i].expr;
        ev->vars[n].present = 1;
        n++;
    }
    for (int i = 0; i < ev->var_count; i++) {
        ev->vars[i].value = o3eval(ev, ev->vars[i].default_expr);
        ev->vars[i].initial = ev->vars[i].value;
    }
    return 0;
}

static void o3set_var(O3Eval *ev, const char *name, O3Value value) {
    O3Var *v = o3find_var(ev, name);
    if (!v) {
        ev->vars = realloc(ev->vars, (ev->var_count + 1) * sizeof *ev->vars);
        if (!ev->vars) exit(1);
        v = &ev->vars[ev->var_count++];
        memset(v, 0, sizeof *v);
        v->name = strdup(name);
        v->present = 1;
    }
    v->value = value;
}

static void o3exec_action(O3Eval *ev, const O3Expr *e) {
    if (!e) return;
    if (e->type == O3E_CALL && !strcmp(e->name, "Action") && e->argc) {
        o3exec_action(ev, e->args[0]);
        return;
    }
    if (e->type == O3E_ARRAY) {
        for (int i = 0; i < e->argc; i++) o3exec_action(ev, e->args[i]);
        return;
    }
    if (e->type != O3E_ACTION) return;
    if (!strcmp(e->name, "Set") && e->argc >= 2 && e->args[0]->type == O3E_VAR) {
        o3set_var(ev, e->args[0]->name, o3eval(ev, e->args[1]));
    } else if (!strcmp(e->name, "Reset")) {
        if (!e->argc) {
            for (int i = 0; i < ev->var_count; i++) ev->vars[i].value = ev->vars[i].initial;
        } else for (int i = 0; i < e->argc; i++) {
            if (e->args[i]->type != O3E_VAR) continue;
            O3Var *v = o3find_var(ev, e->args[i]->name);
            if (v) v->value = v->initial;
        }
    }
}

static double o3prop_num(O3Eval *ev, const O3Expr *object, const char *key, double fallback) {
    const O3Expr *field = o3object_field_expr(object, key);
    return field ? o3tonum(o3eval(ev, field)) : fallback;
}
static int o3prop_bool(O3Eval *ev, const O3Expr *object, const char *key, int fallback) {
    const O3Expr *field = o3object_field_expr(object, key);
    return field ? o3truthy(o3eval(ev, field)) : fallback;
}
static const char *o3prop_str(O3Eval *ev, const O3Expr *object, const char *key, const char *fallback) {
    const O3Expr *field = o3object_field_expr(object, key);
    if (!field) return fallback;
    O3Value v = o3eval(ev, field);
    return v.type == O3V_STR ? v.str : fallback;
}

static double o3num_arg(O3Eval *ev, const O3Expr *call, int index, double fallback) {
    return index < call->argc ? o3tonum(o3eval(ev, call->args[index])) : fallback;
}
static const char *o3str_arg(O3Eval *ev, const O3Expr *call, int index, const char *fallback) {
    if (index >= call->argc) return fallback;
    O3Value v = o3eval(ev, call->args[index]);
    if (v.type == O3V_STR) return v.str;
    return fallback;
}
static const O3Expr *o3expr_arg(const O3Expr *call, int index) {
    return index < call->argc ? call->args[index] : 0;
}
static const O3Expr *o3resolve_expr(O3Eval *ev, const O3Expr *e) {
    if (e && e->type == O3E_IDENT) {
        const O3Stmt *s = o3find_stmt(ev->program, e->name);
        if (s) return s->expr;
    }
    return e;
}
static int o3vec(O3Eval *ev, const O3Expr *e, double out[3], double x, double y, double z) {
    out[0] = x; out[1] = y; out[2] = z;
    e = o3resolve_expr(ev, e);
    if (!e) return 0;
    O3Value v = o3eval(ev, e);
    const O3Expr *arr = v.type == O3V_EXPR ? v.expr : e;
    if (!arr || arr->type != O3E_ARRAY || !arr->argc) {
        if (v.type == O3V_NUM) {
            out[0] = out[1] = out[2] = v.num;
            return 1;
        }
        return 0;
    }
    for (int i = 0; i < 3 && i < arr->argc; i++) out[i] = o3tonum(o3eval(ev, arr->args[i]));
    return 1;
}

#endif
