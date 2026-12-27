#ifndef KUI_GRAPHICS_H
#define KUI_GRAPHICS_H
#include <stdint.h>
#include <unistd.h>

#define KUI_WIDTH 256
#define KUI_HEIGHT 144
#define KUI_SURFACE 0x4b02

/* Four XRGB8888 windows per job. Legacy calls address window zero. Pointers are window-relative.
   A negative coordinate means the pointer is outside the active client area. */
typedef struct { int32_t x, y, buttons, key; } kui_input;
typedef uint32_t kui_frame[KUI_HEIGHT][KUI_WIDTH];

static inline int kui_present(const kui_frame pixels) {
    return syscall(KUI_SURFACE, 0, pixels, sizeof(kui_frame));
}

static inline int kui_poll(kui_input *input) {
    return syscall(KUI_SURFACE, 1, input, sizeof(*input));
}
/* Present also creates or resizes the window buffer. The desktop reports
   its drawable size after painting. Window IDs are local, from 0 to 3. */
static inline int kui_window(unsigned id, const uint32_t *pixels, unsigned w, unsigned h) {
    return syscall(KUI_SURFACE, 2, pixels, id, w, h);
}
static inline int kui_input_for(unsigned id, kui_input *input) {
    return syscall(KUI_SURFACE, 3, input, id);
}
/* Opt in to themed margins and a desktop-aware poll. Press coordinates
   are the left button's origin while held, or negative outside this client.
   Wheel deltas are accumulated signed detents (+up, -down) since the last poll.
   KUI_TEAL identifies the default Compact theme. */
#define KUI_TEAL 1
#define KUI_FOCUSED 2
/* Focused default Compact Files only. Ctrl+A through Ctrl+Z use 1..26. */
#define KUI_FILES_F2 0x10a
#define KUI_FILES_ALT_LEFT 0x110
#define KUI_FILES_ALT_RIGHT 0x111
#define KUI_FILES_ALT_ENTER 0x112
#define KUI_FILES_SHIFT_TAB 0x113
typedef struct { int32_t x, y, buttons, key, flags, press_x, press_y, wheel; } kui_window_input;
static inline int kui_poll_window(unsigned id, kui_window_input *input) {
    return syscall(KUI_SURFACE, 6, input, id);
}
/* Raw keyboard events use PC set-1 scan codes. Bit 8 marks an E0-prefixed
   key and bit 9 marks a press; a clear bit 9 is a release. */
#define KUI_RAW_EXTENDED 0x100
#define KUI_RAW_PRESSED 0x200
typedef struct {
    int32_t x, y, buttons, key, flags, press_x, press_y, raw_key, modifiers, wheel;
} kui_window_raw_input;
typedef kui_window_raw_input kui_raw_input;
static inline int kui_poll_window_raw(unsigned id, kui_window_raw_input *input) {
    return syscall(KUI_SURFACE, 7, input, id);
}
static inline int kui_poll_raw(unsigned id, kui_raw_input *input) {
    return syscall(KUI_SURFACE, 7, input, id);
}
/* Append signed 16-bit, 48 kHz stereo and return the queued frame count.
   Pass zero frames to query the queue. At most one second may be pending. */
static inline int kui_audio_stream(const int16_t *pcm, unsigned frames) {
    return syscall(0x4b08, pcm, frames);
}
static inline int kui_close(unsigned id) {
    return syscall(KUI_SURFACE, 4, 0, id);
}
static inline int kui_viewport(unsigned id, int32_t size[2]) {
    return syscall(KUI_SURFACE, 5, size, id);
}
/* Set a short UTF-8 desktop/taskbar title for an existing surface. */
static inline int kui_window_title(unsigned id, const char *title) {
    return syscall(KUI_SURFACE, 8, title, id);
}
static inline int kui_title(unsigned id, const char *title) {
    return syscall(KUI_SURFACE, 8, title, id);
}
static inline int kui_raise(unsigned id) {
    return syscall(KUI_SURFACE, 9, 0, id);
}
#define KUI_SURFACE_BORDERLESS 1
static inline int kui_surface_flags(unsigned id, unsigned flags) {
    return syscall(KUI_SURFACE, 10, flags, id);
}
#endif
