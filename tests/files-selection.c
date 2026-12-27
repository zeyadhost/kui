/* Paint the real Files client in memory. Never start its event loop. */
#include <assert.h>
#define main files_main
#include "../userspace/files.c"
#undef main

int main(void) {
    const char *atlas_file="assets/fonts/helvetica/regular.atlas";
    assert(!load_atlas(access(atlas_file, R_OK) ? "../assets/fonts/helvetica/regular.atlas" : atlas_file));
    assert(measure("…") == 11 && measure("ii") < measure("WW"));
    assert(ROW_Y == 70 && STATUS_Y == 250);
    count = VISIBLE;
    entries[0].folder = 1;
    assert(target(154, 14) == -1);  // Copy unavailable for a folder.
    assert(target(220, STATUS_Y-3) == TOOL_COUNT+VISIBLE-1);
    assert(target(220, STATUS_Y-2) == -1);
    assert(target(220, ROW_Y-1) == NAME_HEADER);
    assert(target(220, ROW_Y) == TOOL_COUNT);
    compact_browser();
    assert(canvas[ROW_Y+4][220] == LIGHT);  // Inactive selection.
    // Missing icon module keeps command labels visible.
    int ink = 0;
    for (int y=0; y<ADDRESS_Y; y++)
        for (int x=64; x<124; x++)
            ink += canvas[y][x] == TEXT;
    assert(ink);
    count = 2;
    for (selected = 0; selected < count; ++selected) {
        for (keyboard = 0; keyboard <= 1; ++keyboard) {
            focused = 1;
            compact_browser();
            for (int y = ROW_Y; y < ROW_Y + 40; ++y)
                printf("%u\n", canvas[y][220]);
        }
    }
}
