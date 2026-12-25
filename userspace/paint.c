/* A userspace drawing client. The document and palette are independent of
   the window manager and scanout. RGB samples are persisted in a PPM file. */
#include <stdio.h>
#include <string.h>
#include "kui.h"

#define TOP 16
#define PAPER 0xfaf6e9
static const unsigned int ink[] = {
    0x1a2738, 0x53678b, 0x3e74df, 0x75bfeb, 0x187164, 0x6ac49c, 0xbace6a, 0xf5c650,
    0xe2873c, 0xce4f54, 0xe77998, 0xa45394, 0x7751c2, 0x804635, 0xaba394, PAPER
};
static kui_frame paper, frame;
static unsigned char rgb[(KUI_HEIGHT - TOP) * KUI_WIDTH * 3];
static const char header[] = "P6\n256 128\n255\n";
static const char path[] = "/home/sketch.ppm";
static int selected;
static unsigned int bar = 0x192633;

static int save(void) {
    unsigned char *p = rgb;
    for (int y = TOP; y < KUI_HEIGHT; y++)
        for (int x = 0; x < KUI_WIDTH; x++) {
            unsigned int c = paper[y][x];
            *p++ = c >> 16;
            *p++ = c >> 8;
            *p++ = c;
        }
    char tmp[64];
    snprintf(tmp, sizeof tmp, "/home/.sketch.%ld", (long)getpid());
    FILE *f = fopen(tmp, "wbx");
    if (!f) return -1;
    int ok = fwrite(header, 1, sizeof header-1, f) == sizeof header-1 &&
             fwrite(rgb, 1, sizeof rgb, f) == sizeof rgb;
    if (!fclose(f) && ok && !rename(tmp, path)) return 0;
    unlink(tmp);
    return -1;
}

static void load(void) {
    FILE *f = fopen(path, "rb");
    if (!f) return;
    char magic[sizeof header-1];
    if (fread(magic, 1, sizeof magic, f) == sizeof magic && !memcmp(magic, header, sizeof magic)
        && fread(rgb, 1, sizeof rgb, f) == sizeof rgb) {
        unsigned char *p = rgb;
        for (int y = TOP; y < KUI_HEIGHT; y++)
            for (int x = 0; x < KUI_WIDTH; x++, p+=3)
                paper[y][x] = (p[0]<<16) | (p[1]<<8) | p[2];
    }
    fclose(f);
}

static void dot(int x, int y, unsigned int color) {
    for (int j = y-2; j <= y+2; j++)
        for (int i = x-2; i <= x+2; i++)
            if (i >= 0 && i < KUI_WIDTH && j >= TOP && j < KUI_HEIGHT &&
                (x-i)*(x-i)+(y-j)*(y-j) <= 5) paper[j][i] = color;
}

static int redraw(void) {
    memcpy(frame, paper, sizeof frame);
    for (int y = 0; y < TOP; y++)
        for (int x = 0; x < KUI_WIDTH; x++) {
            int index = x/16, dx = x%16;
            int inset = index == selected ? 1 : 3;
            frame[y][x] = dx >= inset && dx < 16-inset && y >= inset && y < TOP-inset
                ? ink[index] : bar;
        }
    return kui_present(frame);
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1],"check")) {
        int32_t size[2];
        kui_input event;
        if (kui_present(frame) || kui_window(1, frame[0], 120, 72) ||
            kui_window(1, frame[0], 180, 90) || kui_input_for(1,&event) ||
            !kui_window(4, frame[0], 1, 1) || !kui_window(2,frame[0],1921,1)) return 1;
        for (int i=0; i<100; i++) {
            if (kui_viewport(1,size)) return 1;
            if (size[0]>0 && size[1]>0) break;
            usleep(25000);
        }
        if (!size[0] || kui_close(1) || !kui_input_for(1,&event) || kui_poll(&event) || kui_close(0)) return 1;
        puts("Window checks passed");
        return 0;
    }
    for (int y = TOP; y < KUI_HEIGHT; y++)
        for (int x = 0; x < KUI_WIDTH; x++) paper[y][x] = PAPER;
    load();
    if (redraw()) return 1;
    kui_input prev = {-1,-1,0,0}, ev;
    while (!kui_poll(&ev)) {
        if (ev.key == 'q' || ev.key == 27) return 0;
        int dirty = 0;
        if (ev.key == 's') {
            bar = save() ? 0xaf3030 : 0x118253;
            dirty = 1;
        }
        if (ev.buttons && ev.x >= 0 && (prev.x != ev.x || prev.y != ev.y || prev.buttons != ev.buttons)) {
            if (ev.y < TOP) selected = ev.x/16;
            else {
                unsigned color = ev.buttons & 2 ? PAPER : ink[selected];
                int n = 1;
                int dx = ev.x - prev.x, dy = ev.y - prev.y;
                if (prev.buttons == ev.buttons && prev.y >= TOP)
                    n += (dx<0 ? -dx : dx) + (dy<0 ? -dy : dy);
                for (int i = 0; i < n; i++) dot(ev.x - dx*i/n, ev.y - dy*i/n, color);
            }
            bar = 0x192633;
            dirty = 1;
        }
        if (dirty && redraw()) return 1;
        prev = ev;
        usleep(20000);
    }
    return 1;
}
