// Private desktop protocol. User input is a string, never a JSON fragment.
// Successful output is one numeric header and at most 25 literal text rows.
enum { SEARCH_MICROS = 1880, MAX_POSTS = 25 };

static int reddit_input(const char *q, ssize_t n, char *out, size_t size) {
    if (n < 1 || n > 96)
        return 0;
    char escaped[193], *p = escaped;
    int visible = 0;
    for (ssize_t i = 0; i < n; i++) {
        if (q[i] < 32 || q[i] > 126)
            return 0;
        visible |= q[i] != ' ';
        if (q[i] == '"' || q[i] == '\\')
            *p++ = '\\';
        *p++ = q[i];
    }
    *p = 0;
    int len = snprintf(out, size, "{\"queryParams\":{\"query\":\"%s\",\"filter\":\"posts\","
                       "\"sort\":\"relevance\",\"trim\":true}}", escaped);
    return visible && len > 0 && (size_t)len < size;
}

static int reddit_text(char *dst, size_t size, const char *src, const char *secret) {
    if (!src || !*src || strstr(src, secret))
        return 0;
    size_t n = 0;
    while (*src && n < size - 1) {
        unsigned char c = *src++;
        if (c < 32 || c == 127)
            c = ' ';
        if (c >= 128) {
            // The desktop bitmap face covers ASCII. Consume a whole scalar.
            while ((*src & 0xc0) == 0x80)
                src++;
            c = '?';
        }
        dst[n++] = c;
    }
    dst[n] = 0;
    return !strstr(dst, secret);
}

// Scores are signed integers. Reject missing, string and fractional values.
static int reddit_score(int post, int *score) {
    int i = field(post, "score");
    if (i < 0 || (nodes[i].kind != '-' && !isdigit((unsigned char)nodes[i].kind)))
        return 0;
    char *end;
    long value = strtol(nodes[i].text, &end, 10);
    if (value < INT32_MIN || value > INT32_MAX || !*end || !strchr(",} \n\t\r", *end))
        return 0;
    *score = (int)value;
    return 1;
}

static char rows[MAX_POSTS][400];
static enum result reddit_posts(const char *secret, unsigned *count) {
    int list = field(field(0, "output"), "posts");
    if (list < 0 || nodes[list].kind != '[')
        return MALFORMED;
    *count = 0;
    for (int i = list + 1; i < nodes[list].end && *count < MAX_POSTS; i = nodes[i].end) {
        char title[301], community[40], author[40];
        int score;
        if (!reddit_text(title, sizeof title, strfield(i, "title"), secret) ||
            !reddit_text(community, sizeof community, strfield(i, "subreddit"), secret) ||
            !reddit_text(author, sizeof author, strfield(i, "author"), secret) ||
            !reddit_score(i, &score))
            return MALFORMED;
        int n = snprintf(rows[*count], sizeof rows[0], "%d\t%s\t%s\t%s\n",
                         score, community, author, title);
        if (n < 0 || n >= (int)sizeof rows[0])
            return MALFORMED;
        (*count)++;
    }
    return DONE;
}

static enum result reddit_results(const struct charge *cost, const char *secret) {
    if (cost->micros > SEARCH_MICROS)
        return UNEXPECTED_COST;
    unsigned count;
    enum result result = reddit_posts(secret, &count);
    if (result != DONE)
        return result;
    printf("%u %u %zu\n", cost->billed, cost->micros, reply.len);
    for (unsigned i = 0; i < count; i++)
        fputs(rows[i], stdout);
    return DONE;
}
