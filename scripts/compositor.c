/* Desktop service. All coordinates are signed 32-bit screen pixels.
 * Split at window edges, then merge adjacent spans with the same owner.
 * No framebuffer, kernel addresses or other clients' pixels cross the ABI. */
#include "linux-entry.h"
#define MAX 64
#define CAP 4096
struct rect { int x, y, w, h; };
static struct {
    int width, height, mx, my, count;
    struct rect windows[MAX];
} scene;
static struct {
    int target, active;
    struct span { int owner, x, y, w, h; } spans[CAP];
} reply;

static void insert(int *edges, int *n, int v) {
    if (v <= 0 || v >= edges[*n-1]) return;
    int i = 1;
    while (edges[i] < v) i++;
    if (edges[i] == v) return;
    for (int j = (*n)++; j > i; j--) edges[j] = edges[j-1];
    edges[i] = v;
}

static int owner(int x, int y) {
    for (int i = scene.count-1; i >= 0; --i) {
        struct rect r = scene.windows[i];
        if (x >= r.x && x < r.x+r.w && y >= r.y && y < r.y+r.h) return i;
    }
    return -1;
}

static int clamp(int v, int lo, int hi) {
    return v < lo ? lo : (v > hi ? hi : v);
}

static int compose(void) {
    if (scene.count == -1) {
        struct rect bounds = scene.windows[0];
        reply.target = clamp(scene.mx+bounds.w,bounds.x,scene.width);
        reply.active = clamp(scene.my+bounds.h,bounds.y,scene.height);
        return 0;
    }
    int xs[2+2*MAX] = {0,scene.width}, ys[2+2*MAX] = {0,scene.height};
    int nx = 2, ny = 2, count = 0;
    reply.active = -1;
    reply.target = owner(scene.mx, scene.my);
    for (int i = 0; i < scene.count; ++i) {
        struct rect r = scene.windows[i];
        if (!r.w || !r.h) continue;
        reply.active = i;
        insert(xs,&nx,r.x);
        insert(xs,&nx,r.x+r.w);
        insert(ys,&ny,r.y);
        insert(ys,&ny,r.y+r.h);
    }
    for (int j = 0; j < ny-1; ++j) {
        for (int i = 0; i < nx-1;) {
            int id = owner(xs[i],ys[j]), start = xs[i++];
            while (i < nx-1 && owner(xs[i],ys[j]) == id) i++;
            if (id < 0) continue;
            if (count == CAP) return -1;
            reply.spans[count++] = (struct span){id,start,ys[j],xs[i]-start,ys[j+1]-ys[j]};
        }
    }
    return count;
}

int program(void) {
    for (;;) {
        if (call(0x4b03,0,(long)&scene,sizeof scene) < 0) return 1;
        int count = compose();
        if (count < 0 || call(0x4b03,1,(long)&reply,8+20*count) < 0) return 2;
    }
}
