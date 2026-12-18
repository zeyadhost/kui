// Private, single-call jobs launched by the desktop. None takes an endpoint
// or JSON fragment from the window. Prices here are millionths of one USD.
enum desk_tool { CLI, REDDIT, WEATHER, QUESTIONS, ANSWERS, ISSUES };
static const struct desk_spec {
    const char *flag, *provider, *endpoint, *list;
    unsigned micros;
} tools[] = {
    [REDDIT] = {"--reddit", DEMO_PROVIDER, DEMO_ENDPOINT, "posts", SEARCH_MICROS},
    [WEATHER] = {"--weather", "crawl4ai", "/open-meteo/forecast", "rows", 950},
    [QUESTIONS] = {"--help-search", "litescrape", "/stackoverflow/search", "questions", 150},
    [ANSWERS] = {"--answers", "litescrape", "/stackoverflow/answers", "answers", 150},
    [ISSUES] = {"--issues", "litescrape", "/github/issues", "issues", 150}
};

static int repo_part(const char *s) {
    return isalnum((unsigned char)*s) &&
           !s[strspn(s, "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.")];
}

static int desk_input(enum desk_tool tool, const char *q, ssize_t n, char *out, size_t size) {
    if (tool == REDDIT)
        return reddit_input(q, n, out, size);
    if (n <= 0 || n > 96)
        return 0;
    char escaped[193], *p = escaped;
    for (ssize_t i = 0; i < n; i++) {
        if (q[i] < 32 || q[i] > 126)
            return 0;
        if (q[i] == '"' || q[i] == '\\')
            *p++ = '\\';
        *p++ = q[i];
    }
    *p = 0;
    if (!escaped[strspn(escaped, " ")])
        return 0;
    int len;
    switch (tool) {
    case WEATHER:
        len = snprintf(out, size, "{\"body\":{\"place\":\"%s\",\"days\":7}}", escaped);
        break;
    case QUESTIONS:
        len = snprintf(out, size, "{\"queryParams\":{\"q\":\"%s\",\"limit\":7}}", escaped);
        break;
    case ANSWERS:
        if (escaped[0] == '0' || escaped[strspn(escaped, "0123456789")] ||
            strtoull(escaped, NULL, 10) > UINT32_MAX)
            return 0;
        len = snprintf(out, size, "{\"queryParams\":{\"question_id\":%s,\"limit\":7}}", escaped);
        break;
    case ISSUES: {
        char *repo = strchr(escaped, '/');
        if (!repo)
            return 0;
        *repo++ = 0;
        if (!repo_part(escaped) || !repo_part(repo))
            return 0;
        len = snprintf(out, size, "{\"queryParams\":{\"owner\":\"%s\",\"repo\":\"%s\","
                       "\"state\":\"open\",\"limit\":7}}", escaped, repo);
        break;
    }
    default:
        return 0;
    }
    return len > 0 && (size_t)len < size;
}

// Project provider HTML to a single printable, bounded line. Keep comparisons
// in code readable, drop tags and replace unknown entities with a question mark.
// The receiver treats the result as a literal, never a command or program.
static int desk_text(char out[321], const char *src, const char *secret) {
    if (!src || strstr(src, secret))
        return 0;
    size_t n = 0;
    while (*src && n < 320) {
        unsigned char c = *src++;
        if (c == '<' && (isalpha((unsigned char)*src) || *src == '/' || *src == '!')) {
            const char *end = strchr(src, '>');
            if (!end)
                break;
            src = end + 1;
            c = ' ';
        } else if (c == '&') {
            size_t k = 0;
            while (k < 16 && (isalnum((unsigned char)src[k]) || src[k] == '#'))
                ++k;
            if (k && src[k] == ';') {
                c = '?';
                static const char *const entities[] = {"amp;", "lt;", "gt;", "quot;", "apos;", "#39;", "nbsp;"};
                for (size_t j = 0; j < sizeof entities / sizeof *entities; ++j)
                    if (!strncmp(src, entities[j], k + 1))
                        c = "&<>\"'' "[j];
                src += k + 1;
            }
        } else if (c >= 128) {
            while ((*src & 0xc0) == 0x80)
                ++src;
            c = '?';
        }
        if (c <= ' ' || c == 127) {
            if (!n || out[n - 1] == ' ')
                continue;
            c = ' ';
        }
        out[n++] = c;
    }
    if (n && out[n - 1] == ' ')
        --n;
    out[n] = 0;
    return n && !strstr(out, secret);
}

static int forecast_day(int row, const char *text, char *out, size_t size) {
    const char *date = strfield(row, "date");
    int t = field(row, "temp_max");
    unsigned chance;
    if (!date || strlen(date) != 10 || date[4] != '-' || date[7] != '-' ||
        strspn(date, "0123456789") != 4 || strspn(date + 5, "0123456789") != 2 ||
        strspn(date + 8, "0123456789") != 2 ||
        !number(row, "precipitation_chance", 1, &chance) || chance > 100 || t < 0 ||
        (nodes[t].kind != '-' && !isdigit((unsigned char)nodes[t].kind)))
        return 0;
    double high = strtod(nodes[t].text, NULL);
    if (!(high >= -100 && high <= 100))
        return 0;
    return snprintf(out, size, "%s\t%d\t%u\t%s\n", date, (int)(high + (high < 0 ? -.5 : .5)), chance, text);
}

static int desk_row(enum desk_tool tool, int row, const char *secret, char *out, size_t size) {
    const char *name = tool == WEATHER ? "weather" : tool == ANSWERS ? "body" : "title";
    char text[321];
    if (!desk_text(text, strfield(row, name), secret))
        return 0;
    unsigned id, count;
    int score;
    switch (tool) {
    case WEATHER:
        return forecast_day(row, text, out, size);
    case QUESTIONS:
        if (!number(row, "question_id", 1, &id) || !id || !reddit_score(row, &score) ||
            !number(row, "answer_count", 1, &count))
            return 0;
        return snprintf(out, size, "%u\t%d\t%u\t%s\n", id, score, count, text);
    case ANSWERS: {
        int accepted = field(row, "is_accepted");
        if (!number(row, "answer_id", 1, &id) || !id || !reddit_score(row, &score) ||
            accepted < 0 || (nodes[accepted].kind != 't' && nodes[accepted].kind != 'f'))
            return 0;
        return snprintf(out, size, "%u\t%d\t%d\t%s\n", id, score, nodes[accepted].kind == 't', text);
    }
    case ISSUES: {
        int pr = field(row, "is_pull_request");
        if (pr < 0 || (nodes[pr].kind != 't' && nodes[pr].kind != 'f') ||
            !number(row, "number", 1, &id) || !id || !number(row, "comments", 1, &count) ||
            !(equal(row, "state", "open") || equal(row, "state", "closed")))
            return 0;
        return snprintf(out, size, "%u\t%u\t%s:%s\t%s\n", id, count,
                        nodes[pr].kind == 't' ? "pr" : "issue", strfield(row, "state"), text);
    }
    default:
        return 0;
    }
}

// Validate all rows before emitting a single byte, reusing Reddit's fixed
// scratch space. No partial snapshots or untrusted diagnostic strings.
static enum result desk_rows(enum desk_tool tool, const char *secret, unsigned *count) {
    int list = field(field(0, "output"), tools[tool].list);
    if (list < 0 || nodes[list].kind != '[')
        return MALFORMED;
    *count = 0;
    for (int i = list + 1; i < nodes[list].end && *count < 7; i = nodes[i].end) {
        char *out = rows[*count];
        int n = desk_row(tool, i, secret, out, sizeof rows[0]);
        if (n <= 0 || (size_t)n >= sizeof rows[0] || strstr(out, secret))
            return MALFORMED;
        (*count)++;
    }
    return DONE;
}

static enum result desk_results(enum desk_tool tool, const struct charge *cost, const char *secret) {
    if (tool == REDDIT)
        return reddit_results(cost, secret);
    if (cost->micros > tools[tool].micros)
        return UNEXPECTED_COST;
    unsigned count;
    enum result result = desk_rows(tool, secret, &count);
    if (result != DONE)
        return result;
    printf("%u %u %zu\n", cost->billed, cost->micros, reply.len);
    for (unsigned i = 0; i < count; ++i)
        fputs(rows[i], stdout);
    return DONE;
}
