// SPDX-License-Identifier: MIT
// Boot CPU only. Share the phone protocol and SSE reader with /bin/gateway.
// Freestanding equivalent of the few libc predicates used by those headers.
#include <ctype.h>
#include <string.h>
#undef strchr
#undef isspace
#undef isdigit
#undef isxdigit
#undef tolower
static int digit(unsigned c) { return c >= '0' && c <= '9'; }
static int lower(unsigned c) { return c >= 'A' && c <= 'Z' ? c + 32 : c; }
static int hex(unsigned c) {
  return digit(c) || (lower(c) >= 'a' && lower(c) <= 'f');
}
static int blank(unsigned c) { return c == ' ' || (c >= 9 && c <= 13); }
static size_t length(const char *s) {
  size_t n = 0;
  while (s[n])
    n++;
  return n;
}
static const char *find_char(const char *p, int c) {
  while (*p && *p != c)
    p++;
  return *p == c ? p : NULL;
}
static int compare(const char *p, const char *q, size_t n) {
  while (n-- > 0) {
    if (*p != *q)
      return 1;
    if (!*p)
      break;
    p++;
    q++;
  }
  return 0;
}
#define isspace blank
#define isdigit digit
#define isxdigit hex
#define tolower lower
#define strlen length
#define strchr find_char
#define strncmp compare
#define strcmp(p, q) compare(p, q, SIZE_MAX)
#define KUI_LAB
#include "pair.h"

static char result[257];
static int frame(const char *s) {
  size_t n = length(s + 4);
  if (result[0] || !n || n >= sizeof result)
    return 0;
  memcpy(result, s + 4, n + 1);
  return 1;
}
#include "gateway-stream.h"

void lab_identity(const byte pub[32], char encoded[44], char code[9]) {
  identity(pub, encoded, code);
}

int lab_token(char *json, byte out[43]) {
  const char *s = parse(json) ? strfield(0, "token") : NULL;
  byte check[32];
  int ok = s && length(s) == 43 && decode(s, check, 32) == 32;
  wipe(check, sizeof check);
  if (ok)
    memcpy(out, s, 43);
  return ok;
}

size_t lab_open(char *json, const byte secret[32], const char code[9],
                byte *key) {
  if (!parse(json))
    return 0;
  const char *ep = strfield(0, "eph"), *iv = strfield(0, "nonce"),
             *ct = strfield(0, "ct");
  if (!ep || !iv || !ct)
    return 0;
  return unseal(secret, code, ep, iv, ct, key);
}

int lab_sse(byte b) {
  if (!sse(&b, 1))
    return -1;
  return done ? 2 : (emitted || pending > 4);
}

size_t lab_finish(byte out[256]) {
  if (!finish_stream() || emitted != 1)
    return 0;
  size_t n = length(result);
  memcpy(out, result, n);
  return n;
}

void lab_clear(void) {
  wipe(result, sizeof result);
  wipe(statement, sizeof statement);
  wipe(event, sizeof event);
  wipe(row, sizeof row);
  wipe(nodes, sizeof nodes);
  cursor = NULL;
  pending = event_len = row_len = 0;
  used = done = stopped = saw_cr = emitted = 0;
}
