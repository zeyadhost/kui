// No transport, credential or tagged home needed. Exercise the actual
// bounded client request builder and its projection to the desktop wire.
#include <assert.h>
#define MONID_APP
#include "../userspace/monid.h"
#include "../userspace/reddit.h"
#include "../userspace/desk-tools.h"

static void make_request(enum desk_tool tool, const char *term, const char *input) {
    char data[512];
    assert(desk_input(tool, term, strlen(term), data, sizeof data));
    assert(!strcmp(input, data));
    const struct desk_spec *spec = tools + tool;
    assert(prepare_capped(spec->provider, spec->endpoint, data, spec->micros));
    assert(strstr(request, tool == WEATHER ? "\"maxCost\":0.000950," : "\"maxCost\":0.000150,"));
    assert(object_json(request) && equal(0, "provider", spec->provider) &&
           equal(0, "endpoint", spec->endpoint));
}

static void inputs(void) {
    make_request(WEATHER, "New York", "{\"body\":{\"place\":\"New York\",\"days\":7}}");
    make_request(QUESTIONS, "x \"y\" \\", "{\"queryParams\":{\"q\":\"x \\\"y\\\" \\\\\",\"limit\":7}}");
    make_request(ANSWERS, "42", "{\"queryParams\":{\"question_id\":42,\"limit\":7}}");
    make_request(ISSUES, "a-b/tool.c", "{\"queryParams\":{\"owner\":\"a-b\",\"repo\":\"tool.c\","
                                      "\"state\":\"open\",\"limit\":7}}");
    char data[512], term[97];
    memset(term, 'x', sizeof term);
    assert(!desk_input(WEATHER, term, 97, data, sizeof data));
    assert(desk_input(QUESTIONS, term, 96, data, sizeof data));
    assert(!desk_input(QUESTIONS, "  ", 2, data, sizeof data));
    assert(!desk_input(WEATHER, "ab\nc", 4, data, sizeof data));
    assert(!desk_input(WEATHER, "ab\0c", 4, data, sizeof data));
    const char *ids[] = {"0", "-1", "4294967296", "3.0", "1,\"extra\":42", "1e6"};
    const char *repos[] = {"owner", "/repo", "user/", "a/../b", "a/..", "a//b", "a/repo?x=1"};
    for (size_t i = 0; i < sizeof ids / sizeof *ids; ++i)
        assert(!desk_input(ANSWERS, ids[i], strlen(ids[i]), data, sizeof data));
    for (size_t i = 0; i < sizeof repos / sizeof *repos; ++i)
        assert(!desk_input(ISSUES, repos[i], strlen(repos[i]), data, sizeof data));
}

static void check(enum desk_tool tool, const char *records, const char *line) {
    const struct desk_spec *spec = tools + tool;
    char json[2048];
    int len = snprintf(json, sizeof json,
                       "{\"status\":\"COMPLETED\",\"provider\":\"%s\",\"endpoint\":\"%s\","
                       "\"providerResponse\":{\"httpStatus\":200},\"billing\":{\"reportedCost\":"
                       "{\"value\":145,\"currency\":\"USD\",\"unit\":\"MICRO_DOLLAR\"}},"
                       "\"output\":{\"%s\":[%s]}}", spec->provider, spec->endpoint, spec->list, records);
    assert(len > 0 && (size_t)len < sizeof json);
    clear_bytes(&reply, sizeof reply);
    reply.limit = sizeof reply.data - 1;
    for (int i = 0; i < len; ++i)
        assert(collect((unsigned char *)json + i, 1));
    struct charge charge = {0};
    assert(decode(RUN, 200, spec->provider, spec->endpoint, &charge) == DONE);
    assert(charge.billed && charge.micros == 145);
    unsigned n;
    enum result r = desk_rows(tool, "synthetic", &n);
    if (!line)
        assert(r == MALFORMED);
    else if (!*line)
        assert(r == DONE && !n);
    else
        assert(r == DONE && n == 1 && !strcmp(rows[0], line));
    charge.micros = spec->micros + 1;
    assert(desk_results(tool, &charge, "synthetic") == UNEXPECTED_COST);
}

int main(void) {
    // Covered in test-monid.c. This fixture never opens a key or budget file.
    (void)load_key;
    (void)execute;
    (void)prepare;
    inputs();
    check(WEATHER, "{\"date\":\"2026-12-18\",\"weather\":\"Snow\",\"temp_max\":-2.5,"
                   "\"precipitation_chance\":57}", "2026-12-18\t-3\t57\tSnow\n");
    check(WEATHER, "{\"date\":\"2026-12-18\",\"weather\":\"Rain\",\"temp_max\":22,"
                   "\"precipitation_chance\":101}", NULL);
    check(QUESTIONS, "{\"question_id\":1,\"score\":-3,\"answer_count\":4,"
                     "\"title\":\"<p>\\u263a &amp; @Run(x)\\n\\t</p>\"}", "1\t-3\t4\t? & @Run(x)\n");
    check(ANSWERS, "{\"answer_id\":11,\"score\":4,\"is_accepted\":true,"
                   "\"body\":\"<code>x &lt; 3</code> &quot;ok&quot;\"}", "11\t4\t1\tx < 3 \"ok\"\n");
    check(ANSWERS, "{\"answer_id\":1,\"score\":4,\"is_accepted\":0,\"body\":\"hello\"}", NULL);
    check(ISSUES, "{\"number\":7,\"comments\":3,\"is_pull_request\":false,\"state\":\"open\",\"title\":\"hello\"}",
          "7\t3\tissue:open\thello\n");
    check(ISSUES, "{\"number\":7,\"comments\":3,\"is_pull_request\":false,\"state\":\"open\",\"title\":\"synthetic\"}", NULL);
    check(ISSUES, "{\"number\":7,\"comments\":3,\"is_pull_request\":false,\"state\":\"draft\",\"title\":\"hello\"}", NULL);
    check(ISSUES, "{\"number\":8,\"comments\":2,\"is_pull_request\":true,\"state\":\"open\",\"title\":\"PR\"}",
          "8\t2\tpr:open\tPR\n");
    check(ISSUES, "{\"number\":9,\"comments\":0,\"state\":\"open\",\"title\":\"Unknown\"}", NULL);
    for (unsigned i = WEATHER; i <= ISSUES; ++i) {
        check(i, "", "");
        check(i, "null", NULL);
    }
    char long_text[600], out[321];
    memset(long_text, 'x', sizeof long_text - 1);
    long_text[sizeof long_text - 1] = 0;
    assert(desk_text(out, long_text, "synthetic") && strlen(out) == 320);
    assert(!desk_text(out, "a &amp; b", "a & b"));
    puts("Monid desktop inputs, caps, HTML, empty and malformed snapshots passed");
}
