// SPDX-License-Identifier: GPL-3.0-or-later
// kui port of glmark2 2023.01 SceneBuild, src/scene-build.cpp.
// Copyright 2008 Ben Smith, 2010-2011 Linaro Limited.
// Original authors Ben Smith, Alexandros Frantzis and Jesse Barker.
#include "kui.h"
#include "kui3d.h"
#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { W = 480, H = 270 };
static float center[3], radius;
static kui_scene scene = {.width = W, .height = H};
static kui_vertex *vertices;
static uint32_t *pixels;
static float *depth;

static int load(const char *name) {
    char path[64];
    snprintf(path, sizeof path, "/usr/share/%s.mesh", name);
    FILE *fp = fopen(path, "rb");
    if (!fp)
        return 0;
    uint32_t n;
    if (!fread(&n, 4, 1, fp) || !fread(&scene.count, 4, 1, fp) || !n || n > 65536 || !scene.count ||
        scene.count > 196608 || scene.count % 3)
        return 0;
    kui_vertex *points = malloc(n * sizeof *points);
    vertices = malloc(scene.count * sizeof *vertices);
    if (!points || !vertices || fread(points, sizeof *points, n, fp) != n)
        return 0;
    float sum = 0;
    for (int j = 0; j < 3; j++) {
        float lo = points[0].position[j], hi = lo;
        for (unsigned i = 1; i < n; i++) {
            float v = points[i].position[j];
            if (v < lo)
                lo = v;
            if (v > hi)
                hi = v;
        }
        center[j] = (hi + lo) * .5f;
        sum += (hi - lo) * (hi - lo);
    }
    radius = sqrtf(sum) * .5f;
    for (unsigned i = 0; i < scene.count; i++) {
        uint16_t idx;
        if (!fread(&idx, 2, 1, fp) || idx >= n)
            return 0;
        vertices[i] = points[idx];
    }
    free(points);
    fclose(fp);
    return radius > 0;
}

static void transform(float seconds) {
    float angle = seconds * 0.62831853072f, c = cosf(angle), s = sinf(angle);
    float *r = scene.normal, *m = scene.mvp;
    r[0] = r[10] = c;
    r[2] = -s;
    r[8] = s;
    r[5] = r[15] = 1;
    float d = radius + 2, f = d / radius;
    // Projection near=2, far=2+2*radius, multiplied by translation and rotation.
    for (int i = 0; i < 16; i += 4) {
        float z = r[i + 2] - (center[2] + d) * r[i + 3];
        m[i] = f * H / W * (r[i] - center[0] * r[i + 3]);
        m[i + 1] = f * (r[i + 1] - center[1] * r[i + 3]);
        m[i + 2] = -f * z - 4 * (1 + radius) / radius * r[i + 3];
        m[i + 3] = -z;
    }
}

typedef struct {
    float x, y, iw, light;
} point;
static point project(const kui_vertex *v) {
    const float *p = v->position, *n = v->normal, *m = scene.mvp, *r = scene.normal;
    float x = m[0] * p[0] + m[8] * p[2] + m[12], y = m[5] * p[1] + m[13];
    float iw = 1 / (m[3] * p[0] + m[11] * p[2] + m[15]);
    float dot = (2 * (r[0] * n[0] + r[8] * n[2] + n[1]) + r[2] * n[0] + r[10] * n[2]) / 3;
    return (point){(1 + x * iw) * (W / 2), (1 - y * iw) * (H / 2), iw, dot > 0 ? dot * iw : 0};
}
static float edge(point a, point b, float x, float y) {
    return (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
}
static void software(void) {
    memset(depth, 0, W * H * sizeof *depth);
    memset(pixels, 0, W * H * sizeof *pixels);
    for (unsigned i = 0; i < scene.count; i += 3) {
        point a = project(vertices + i), b = project(vertices + i + 1),
              c = project(vertices + i + 2);
        float area = edge(a, b, c.x, c.y);
        if (fabsf(area) < 1e-6f)
            continue;
        int left = fmaxf(0, fminf(a.x, fminf(b.x, c.x)));
        int right = fminf(W - 1, fmaxf(a.x, fmaxf(b.x, c.x)));
        int top = fmaxf(0, fminf(a.y, fminf(b.y, c.y)));
        int bottom = fminf(H - 1, fmaxf(a.y, fmaxf(b.y, c.y)));
        for (int y = top; y <= bottom; y++)
            for (int x = left; x <= right; x++) {
                float u = edge(b, c, x + .5f, y + .5f) / area,
                      v = edge(c, a, x + .5f, y + .5f) / area, t = 1 - u - v;
                if (u < 0 || v < 0 || t < 0)
                    continue;
                int j = y * W + x;
                float iw = u * a.iw + v * b.iw + t * c.iw;
                if (iw < depth[j])
                    continue;
                depth[j] = iw;
                float shade = (u * a.light + v * b.light + t * c.light) / iw;
                pixels[j] = (unsigned)(255 * shade + .5f) * 0x010101;
            }
    }
}

static double now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t))
        exit(1);
    return t.tv_sec + t.tv_nsec * 1e-9;
}

static int run(const char *name, int buffered, int loop) {
    unsigned frames = 0;
    double start = now(), elapsed = 0;
    int quit = 0;
    scene.mode = buffered ? KUI_UPLOAD : KUI_ARRAY;
    do {
        transform(elapsed);
        if (!depth && kui_draw(&scene, vertices, pixels) < 0) {
            if (errno != ENODEV && errno != EIO) {
                perror("kui_draw");
                return -1;
            }
            puts("GPU unavailable, using software rasterizer");
            depth = malloc(W * H * sizeof *depth);
            if (!depth)
                return -1;
            start = now();
            frames = 0;
        }
        if (depth)
            software();
        if (buffered)
            scene.mode = KUI_REUSE;
        if (kui_window(0, pixels, W, H) < 0)
            return -1;
        kui_input input = {0};
        if (kui_input_for(0, &input) < 0)
            return -1;
        quit = input.key == 27 || input.key == 'q';
        frames++;
        elapsed = now() - start;
    } while (!quit && (loop || elapsed < 5));
    if (elapsed > 0)
        printf("[build] %s %s %u frames %.1f FPS\n", name,
               depth      ? "CPU"
               : buffered ? "GLES VBO"
                          : "GLES array",
               frames, frames / elapsed);
    return quit;
}

int main(int argc, char **argv) {
    const char *name = "horse";
    const char *cmd = strrchr(argv[0], '/');
    int loop = !strcmp(cmd ? cmd + 1 : argv[0], "horse"), mode = loop ? 1 : -1;
    if (argc == 3 && !strcmp(argv[1], "-b")) {
        char *opts = strdup(argv[2]);
        if (!opts)
            return 1;
        char *s = strtok(opts, ":");
        if (!s || strcmp(s, "build"))
            goto usage;
        mode = 1;
        while ((s = strtok(NULL, ":"))) {
            if (!strncmp(s, "model=", 6))
                name = s + 6;
            else if (!strcmp(s, "use-vbo=false"))
                mode = 0;
            else if (strcmp(s, "use-vbo=true"))
                goto usage;
        }
    } else if (argc == 2)
        name = argv[1];
    else if (argc != 1)
        goto usage;
    if (strcmp(name, "horse") && strcmp(name, "cat") && strcmp(name, "cube") &&
        strcmp(name, "asteroid-low"))
        goto usage;
    if (!load(name) || !(pixels = malloc(W * H * sizeof *pixels))) {
        puts("Could not load model or allocate frame");
        return 1;
    }
    printf("glmark2 build / %s / %u triangles / %dx%d\n", name, scene.count / 3, W, H);
    int status = run(name, mode == 1, loop);
    if (!status && mode == -1 && !depth)
        status = run(name, 1, 0);
    kui_close(0);
    return status < 0;
usage:
    puts("glmark2 [horse|cat|cube|asteroid-low]\nglmark2 -b build:model=horse:use-vbo=true");
    return 2;
}
