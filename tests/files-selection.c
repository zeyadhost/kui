/* Paint the real Files client in memory. Never start its event loop. */
#define main files_main
#include "../userspace/files.c"
#undef main

int main(void) {
    count = 2;
    for (selected = 0; selected < count; ++selected) {
        for (keyboard = 0; keyboard <= 1; ++keyboard) {
            focused = 1;
            compact_browser();
            for (int y = 64; y < 104; ++y)
                printf("%u\n", canvas[y][220]);
        }
    }
}
