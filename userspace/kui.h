#ifndef KUI_GRAPHICS_H
#define KUI_GRAPHICS_H
#include <stdint.h>
#include <unistd.h>

#define KUI_WIDTH 256
#define KUI_HEIGHT 144
#define KUI_SURFACE 0x4b02

/* One XRGB8888 window per local terminal job. Pointers are window-relative.
   A negative coordinate means the pointer is outside the active client area. */
typedef struct { int32_t x, y, buttons, key; } kui_input;
typedef uint32_t kui_frame[KUI_HEIGHT][KUI_WIDTH];

static inline int kui_present(const kui_frame pixels) {
    return syscall(KUI_SURFACE, 0, pixels, sizeof(kui_frame));
}

static inline int kui_poll(kui_input *input) {
    return syscall(KUI_SURFACE, 1, input, sizeof(*input));
}
#endif
