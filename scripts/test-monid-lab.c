// Test the same freestanding translation unit that the lab kernel links.
#include <assert.h>
#include <string.h>
#include <stdint.h>
extern int monid_decode(int, int, const unsigned char *, size_t, unsigned *);
#define WHO "\"provider\":\"litescrape\",\"endpoint\":\"/github/releases\""
#define PRICE(amount)                                                                              \
    "{" WHO ",\"price\":{\"type\":\"PER_CALL\",\"amount\":{\"currency\":\"USD\",\"value\":" amount \
    "}}}"
#define RESULT(tag)                                                                                \
    "{" WHO ",\"status\":\"COMPLETED\",\"providerResponse\":{\"httpStatus\":200},"                 \
    "\"output\":{\"releases\":[{\"tag_name\":\"" tag "\"}]},"                                      \
    "\"billing\":{\"reportedCost\":{\"currency\":\"USD\",\"unit\":\"MICRO_DOLLAR\",\"value\":124}" \
    "}}"
int main(void) {
    unsigned fields[3];
#define CHECK(op, body) monid_decode(op, 200, (const unsigned char *)body, sizeof(body) - 1, fields)
    assert(!CHECK(1, PRICE("0.002001")));
    assert(CHECK(1, PRICE("0.000150")) && fields[0] == 150);
    assert(CHECK(0, RESULT("v0.2.1")) && fields[0] == 124 && fields[1] && fields[2] == 33);
    assert(CHECK(0, RESULT("v0.2.1\\\" ) FsWrite(")) && fields[2] == 0);
    assert(!CHECK(0, "{\"status\":\"BLOCKED\"}"));
    return 0;
}
