/* Shared Compact client primitives. The caller supplies canvas[H][W]. */
#include "files-font.h"

enum {
    INACTIVE = 0x2a2e32, EDGE = 0x0c0e10, SHADOW = 0x212427, FACE = 0x373b3f, LIGHT = 0x53595f,
    HIGHLIGHT = 0x777f85, FIELD = 0x14181b, TEXT = 0xf3f5f6,
    SECONDARY = 0xc1c8cc, DISABLED = 0x9ba3a9, ACCENT = 0x006b68,
    BRIGHT = 0x32d4c2, HOVER = 0x475055, PRESS = 0x303438, CHECKED = 0x27514f,
};

struct bounds { int x, y, w, h; };

static void box(int x, int y, int w, int h, unsigned c) {
    for (int j = y; j < y+h && j < H; j++)
        for (int i = x; i < x+w && i < W; i++)
            canvas[j][i] = c;
}

static void ring(struct bounds r, unsigned top, unsigned bottom) {
    box(r.x,r.y,r.w-1,1,top);
    box(r.x,r.y,1,r.h-1,top);
    box(r.x,r.y+r.h-1,r.w,1,bottom);
    box(r.x+r.w-1,r.y,1,r.h,bottom);
}

static struct bounds inset(struct bounds r) {
    return (struct bounds){r.x+1,r.y+1,r.w-2,r.h-2};
}

static void recess(struct bounds r, int editing) {
    box(r.x,r.y,r.w,r.h,FIELD);
    ring(r,SHADOW,HIGHLIGHT);
    ring(inset(r),editing ? BRIGHT : EDGE,editing ? BRIGHT : LIGHT);
}

static void focus_ring(struct bounds r, unsigned ink) {
    int l=r.x+3, t=r.y+3, b=r.y+r.h-4, right=r.x+r.w-4;
    for (int x=l; x<=right; x+=2) {
        canvas[t][x] = ink;
        if (x+1<=right) canvas[b][x+1] = ink;
    }
    for (int y=t; y<=b; y+=2) {
        canvas[y][l] = ink;
        if (y+1<=b) canvas[y+1][right] = ink;
    }
}

static void raised(struct bounds r, int hover, int shift) {
    box(r.x,r.y,r.w,r.h,shift ? PRESS : hover ? HOVER : FACE);
    ring(r,shift ? EDGE : HIGHLIGHT,shift ? HIGHLIGHT : EDGE);
    ring(inset(r),shift ? SHADOW : LIGHT,shift ? LIGHT : SHADOW);
}
