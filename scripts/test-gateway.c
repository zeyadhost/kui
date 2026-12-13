// RFC 7748 Alice and the synthetic vector in kui-website/scripts/check-pair.mjs.
#include <assert.h>
#include <stdio.h>
#include <unistd.h>
#include "../userspace/pair.h"
static int lines;
static int frame(const char *s) {
    assert(!strcmp(s, lines++ ? "OUI:second" : "OUI:first"));
    return 1;
}
#include "../userspace/gateway-stream.h"
int main(void) {
    byte alice[32], out[KEY_MAX + TAG];
    const char *hex = "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a";
    for (int i = 0; i < 32; i++)
        assert(sscanf(hex + 2 * i, "%2hhx", &alice[i]) == 1);
    char code[9], pub[44];
    byte raw[32];
    assert(br_ec_c25519_m31.mulgen(raw, alice, 32, BR_EC_curve25519) == 32);
    identity(raw, pub, code);
    assert(!strcmp(pub, "hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo"));
    assert(!strcmp(code, "6069S5G3"));
    const char *ep = "3p7bfXt9wbTTW2HC7OQ1Nz-DQ8hbeGdNrfx-FG-IK08";
    const char *iv = "AAECAwQFBgcICQoL";
    char ct[] = "GTvDGDaa6UKLHF2lgIgCJ3vGtBzcK5dDG04P6nqPj9WnxQ";
    const char *text = "kui-pair-test-only";
    assert(unseal(alice, code, ep, iv, ct, out) == strlen(text) &&
           !memcmp(text, out, strlen(text)));
    assert(!unseal(alice, "6069S5G2", ep, iv, ct, out));
    assert(!unseal(alice, code, ep, "AAECAwQFBgcICQo", ct, out));
    assert(!unseal(alice, code, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", iv, ct, out));
    ct[42] ^= 1;
    assert(!unseal(alice, code, ep, iv, ct, out));
    for (size_t i = 0; i < strlen(text); i++)
        assert(!out[i]);
    const char *stream = ": ping\r\n\r\ndata: "
                         "{\"choices\":[{\"delta\":{\"content\":\"fi\\u0072st\\nsec\"}}]}\r\n\r\n"
                         "data: "
                         "{\"choices\":[{\"delta\":{\"content\":\"ond\"},\"finish_reason\":"
                         "\"stop\"}]}\n\ndata: [DONE]\n\n";
    for (; *stream; stream++)
        assert(sse((const byte *)stream, 1));
    assert(lines == 1 && finish_stream() && lines == 2);
    assert(!sse((const byte *)"data: {}\n\n", 10));
    done = stopped = 0;
    assert(!finish_stream());
    strcpy(event, "{\"choices\":[{\"finish_reason\":\"length\"}]}");
    event_len = strlen(event);
    assert(!dispatch());
    assert(!content("bad\rKUI_END\n"));
    puts("RFC 7748, phone vector, negative authentication and fragmented SSE passed");
}
