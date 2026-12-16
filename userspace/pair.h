// Raw little-endian X25519 keys and unpadded base64url, as in the phone's
// pair-protocol.js. Only the human-readable display gets a dash.
#include <bearssl.h>
#include <stdint.h>
#include <string.h>
#ifndef KUI_LAB
#include <sys/random.h>
#endif
enum { KEY_MAX = 4096, TAG = 16, NONCE = 12 };
typedef unsigned char byte;
static void wipe(void *ptr, size_t n) {
    volatile byte *p = ptr;
    while (n--)
        *p++ = 0;
}
#ifndef KUI_LAB
static int random_fill(byte *p, size_t n) { return getrandom(p, n, 0) == (ssize_t)n; }
#endif
static void hash(const void *p, size_t n, byte out[32]) {
    br_sha256_context h;
    br_sha256_init(&h);
    br_sha256_update(&h, p, n);
    br_sha256_out(&h, out);
    wipe(&h, sizeof h);
}
static const char b64[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
static void encode32(const byte p[32], char out[44]) {
    unsigned acc = 0, bits = 0;
    for (int i = 0; i < 32; i++) {
        acc = acc << 8 | p[i];
        bits += 8;
        while (bits >= 6) {
            bits -= 6;
            *out++ = b64[acc >> bits & 63];
        }
    }
    *out++ = b64[acc << (6 - bits) & 63];
    *out = 0;
}
static size_t decode(const char *s, byte *out, size_t max) {
    unsigned acc = 0, bits = 0;
    size_t n = 0;
    while (*s) {
        const char *v = strchr(b64, *s++);
        if (!v)
            return 0;
        acc = acc << 6 | (unsigned)(v - b64);
        bits += 6;
        if (bits >= 8) {
            if (n >= max)
                return 0;
            bits -= 8;
            out[n++] = acc >> bits;
        }
    }
    return bits < 6 && !(acc & ((1u << bits) - 1)) ? n : 0;
}
static void identity(const byte p[32], char pub[44], char code[9]) {
    byte digest[32];
    encode32(p, pub);
    hash(p, 32, digest);
    uint64_t v = 0;
    for (int i = 0; i < 5; i++)
        v = v << 8 | digest[i];
    for (int i = 7; i >= 0; i--, v >>= 5)
        code[i] = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"[v & 31];
    code[8] = 0;
}
// Authenticate before releasing any plaintext. Encrypt appends the tag.
static int crypt_box(int enc, const byte key[32], const byte *iv, const char *aad, byte *p,
                     size_t n) {
    br_aes_ct64_ctr_keys aes;
    br_gcm_context g;
    br_aes_ct64_ctr_init(&aes, key, 32);
    br_gcm_init(&g, &aes.vtable, br_ghash_ctmul64);
    br_gcm_reset(&g, iv, NONCE);
    br_gcm_aad_inject(&g, aad, strlen(aad));
    br_gcm_flip(&g);
    br_gcm_run(&g, enc, p, n);
    int ok = 1;
    if (enc)
        br_gcm_get_tag(&g, p + n);
    else if (!br_gcm_check_tag(&g, p + n)) {
        wipe(p, n);
        ok = 0;
    }
    wipe(&aes, sizeof aes);
    wipe(&g, sizeof g);
    return ok;
}
static size_t unseal(const byte secret[32], const char code[9], const char *eph, const char *nonce,
                     const char *ct, byte *out) {
    byte shared[32], salt[32], key[32], iv[NONCE];
    size_t n = decode(ct, out, KEY_MAX + TAG);
    if (n <= TAG || decode(nonce, iv, sizeof iv) != sizeof iv || decode(eph, shared, 32) != 32)
        return 0;
    int valid = br_ec_c25519_m31.mul(shared, 32, secret, 32, BR_EC_curve25519);
    unsigned any = 0;
    for (int i = 0; i < 32; i++)
        any |= shared[i];
    if (!valid || !any) {
        wipe(shared, 32);
        return 0;
    }
    hash(code, 8, salt);
    static const char info[] = "kui-openui-key-v1";
    br_hkdf_context hk;
    br_hkdf_init(&hk, &br_sha256_vtable, salt, 32);
    br_hkdf_inject(&hk, shared, 32);
    br_hkdf_flip(&hk);
    int ok = br_hkdf_produce(&hk, info, sizeof info - 1, key, 32) == 32 &&
             crypt_box(0, key, iv, code, out, n - TAG);
    wipe(&hk, sizeof hk);
    wipe(shared, 32);
    wipe(key, 32);
    return ok ? n - TAG : 0;
}
