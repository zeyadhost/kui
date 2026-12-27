/* The same Compact regular atlas and metrics as kernel/src/gfx/typography.rs.
   The first 95 records are printable ASCII, followed by 12 UI symbols. */
enum { GLYPHS = 107, RECORD = 9, PIXELS = 4 + GLYPHS * RECORD };
static unsigned char regular_atlas[16384];
static unsigned char *atlas = regular_atlas;

static unsigned word_le(const unsigned char *p) {
    return p[0] | (p[1] << 8);
}

static int load_atlas(const char *path) {
    FILE *f = fopen(path, "rb");
    if (!f) return -1;
    size_t n = fread(atlas, 1, sizeof regular_atlas, f);
    fclose(f);
    if (n < PIXELS || n == sizeof regular_atlas || word_le(atlas) != GLYPHS ||
        atlas[2] != 12 || atlas[3] != 16) return -1;
    for (int i=0; i<GLYPHS; i++) {
        const unsigned char *g = atlas + 4 + i * RECORD;
        if (PIXELS + word_le(g+2) + g[4]*g[5] > n || !g[8]) return -1;
    }
    return 0;
}

static const unsigned char *glyph(unsigned code) {
    if (code >= 32 && code <= 126) return atlas + 4 + (code-32)*RECORD;
    for (int i=95; i<GLYPHS; i++) {
        const unsigned char *g = atlas + 4 + i*RECORD;
        if (word_le(g) == code) return g;
    }
    return atlas + 4 + ('?'-32)*RECORD;
}

/* Consume a whole UTF-8 code point, including unsupported user content. */
static const unsigned char *next_glyph(const char **s) {
    unsigned c = (unsigned char)*(*s)++;
    if (c < 128) return glyph(c);
    if (c < 0xc2 || c > 0xf4) return glyph('?');
    int n = c < 0xe0 ? 1 : c < 0xf0 ? 2 : 3;
    c &= 0x3f >> n;
    for (int i=0; i<n; i++) {
        unsigned b = (unsigned char)**s;
        if ((b & 0xc0) != 0x80) return glyph('?');
        (*s)++;
        c = (c << 6) | (b & 63);
    }
    if ((n == 2 && c < 0x800) || n == 3) return glyph('?');
    return glyph(c);
}

static int measure(const char *s) {
    int width = 0;
    while (*s) width += next_glyph(&s)[8];
    return width;
}

static void paint_glyph(int x, int y, const unsigned char *g, unsigned ink,
                        int left, int right) {
    const unsigned char *p = atlas + PIXELS + word_le(g+2);
    x += (int8_t)g[6];
    y += atlas[2] + (int8_t)g[7];
    for (int j=0; j<g[5]; j++)
        for (int i=0; i<g[4]; i++)
            if (*p++ && x+i >= left && x+i < right &&
                (unsigned)(x+i) < (unsigned)W && (unsigned)(y+j) < (unsigned)H)
                canvas[y+j][x+i] = ink;
}

static void text_label(int x, int y, int width, const char *s, unsigned ink) {
    int left=x, right=x+width;
    const unsigned char *dots = measure(s) > width ? glyph(0x2026) : NULL;
    if (dots) width -= dots[8];
    if (width < 0) return;
    while (*s) {
        const unsigned char *g = next_glyph(&s);
        if (g[8] > width) break;
        paint_glyph(x,y,g,ink,left,right);
        width -= g[8];
        x += g[8];
    }
    if (dots) paint_glyph(x,y,dots,ink,left,right);
}
