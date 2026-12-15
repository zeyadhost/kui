// SPDX-License-Identifier: MIT
// One boot CPU, one connection. Same TLS profile and CA format as userspace/https.h.
#include <bearssl.h>
#include <string.h>

struct authority {
    br_x509_decoder_context decoder;
    unsigned char dn[1024];
    size_t len;
};
static struct authority authorities[256];
static br_x509_trust_anchor anchors[256];
static br_ssl_client_context client;
static br_x509_minimal_context verify;
static unsigned char buf[BR_SSL_BUFSIZE_BIDI];
static br_sslio_context io;

static void subject(void *ctx, const void *data, size_t n) {
    struct authority *a = ctx;
    if (n <= sizeof a->dn && a->len <= sizeof a->dn - n)
        memcpy(a->dn + a->len, data, n);
    a->len += n;
}

static void wipe(void *p, size_t n) {
    volatile unsigned char *v = p;
    while (n--) *v++ = 0;
}

extern int lab_receive(void *, unsigned char *, size_t);
extern int lab_send(void *, const unsigned char *, size_t);

// Rust handles HTTP framing and filters the first response line before display.
extern void lab_first_line(void *reader, unsigned char *out);
int lab_request(void *stream, const char *host, const unsigned char *roots, size_t len,
                const unsigned char *seed, uint64_t now, const unsigned char *req, size_t size,
                unsigned char *body) {
    size_t count = 0;
    while (len >= 2 && count < 256) {
        size_t n = roots[0] + 256u * roots[1];
        if (!n || n > len - 2) return -1;
        struct authority *a = &authorities[count];
        a->len = 0;
        br_x509_decoder_init(&a->decoder, subject, a);
        br_x509_decoder_push(&a->decoder, roots + 2, n);
        br_x509_pkey *key = br_x509_decoder_get_pkey(&a->decoder);
        if (key && br_x509_decoder_isCA(&a->decoder) && a->len && a->len <= sizeof a->dn)
            anchors[count++] = (br_x509_trust_anchor){{a->dn,a->len}, BR_X509_TA_CA,*key};
        roots += n + 2;
        len -= n + 2;
    }
    if (!count || len || !now) return -1;
    int result = -2;
    br_ssl_client_init_full(&client,&verify,anchors,count);
    br_ssl_engine_set_versions(&client.eng, BR_TLS12, BR_TLS12);
    br_x509_minimal_set_time(&verify, 719528 + now / 86400, now % 86400);
    br_ssl_engine_set_buffer(&client.eng,buf,sizeof buf,1);
    br_ssl_engine_inject_entropy(&client.eng,seed,32);
    if (!br_ssl_client_reset(&client,host,0)) goto end;
    br_sslio_init(&io,&client.eng,lab_receive,stream,lab_send,stream);
    if (br_sslio_write_all(&io,req,size) < 0 || br_sslio_flush(&io) < 0) goto end;
    unsigned char line[256];
    result = -3;
    for (size_t i=0; i<sizeof line; i++) {
        if (br_sslio_read_all(&io,line+i,1)<0) goto end;
        if (line[i]!='\n') continue;
        if (i<13 || line[i-1]!='\r' || (memcmp(line,"HTTP/1.1 ",9) && memcmp(line,"HTTP/1.0 ",9))
            || (line[12]!=' ' && line[12]!='\r')) goto end;
        int status = 0;
        for (int j=9; j<12; j++) {
            if (line[j]<'0' || line[j]>'9') goto end;
            status=status*10+line[j]-'0';
        }
        if (status>=100 && status<=599) {
            result=status;
            if (body) lab_first_line(&io,body);
        }
        break;
    }
end:
    wipe(line,sizeof line);
    wipe(buf,sizeof buf);
    wipe(&io,sizeof io);
    wipe(&client,sizeof client);
    wipe(&verify,sizeof verify);
    return result;
}
