#ifndef KUI_3D_H
#define KUI_3D_H
#include <stdint.h>
#include <unistd.h>

/* Triangle lists with directional diffuse lighting and a depth buffer.
   Supply vertices even on reuse, so the kernel can restore evicted meshes.
   Matrices are column-major. Output is top-down XRGB8888. */
enum { KUI_ARRAY, KUI_UPLOAD, KUI_REUSE };
typedef struct {
    float position[3], normal[3];
} kui_vertex;
typedef struct {
    uint32_t width, height, count, mode;
    float mvp[16], normal[16];
} kui_scene;

static inline int kui_draw(const kui_scene *scene, const kui_vertex *vertices, uint32_t *pixels) {
    return syscall(0x4b06, scene, vertices, pixels);
}
#endif
