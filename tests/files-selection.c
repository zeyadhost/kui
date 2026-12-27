/* Exercise the real Files client without starting its desktop event loop. */
#include <assert.h>
#define FILES_HOST_TEST
#define main files_main
#include "../userspace/files.c"
#undef main

static char sandbox[] = "/tmp/kui-files-ui-XXXXXX";

static void create_fixture(const char *name, const char *contents) {
    int fd = open(name, O_WRONLY | O_CREAT | O_EXCL, 0600);
    assert(fd >= 0);
    size_t len = strlen(contents);
    assert(write(fd, contents, len) == (ssize_t)len);
    assert(!close(fd));
}

static Rect bounds_for(int id) {
    for (int i = hit_count - 1; i >= 0; --i)
        if (hits[i].id == id)
            return hits[i].r;
    fprintf(stderr, "No target for command %d in menu %d, dialog %d\n", id, menu, dialog);
    abort();
}

static void click_button(int id, int buttons) {
    draw_files();
    Rect r = bounds_for(id);
    int x = r.x + r.w / 2, y = r.y + r.h / 2;
    assert(target(x, y) == id);
    kui_window_input in = {.x = x,
                           .y = y,
                           .buttons = buttons,
                           .press_x = x,
                           .press_y = y,
                           .flags = KUI_TEAL | KUI_FOCUSED};
    pointer_event(in);
    draw_files();
    in.buttons = 0;
    in.press_x = in.press_y = -1;
    pointer_event(in);
    draw_files();
}

static void click(int id) { click_button(id, 1); }

static void type_keys(const char *s) {
    while (*s)
        keypress(*s++);
}

static void selection_pixels(void) {
    assert(listed == 2 && !current());
    click(TOP_EDIT);
    assert(menu == 2);
    for (int i = 0; i < hit_count; ++i)
        assert(hits[i].id != CUT && hits[i].id != COPY && hits[i].id != PASTE);
    keypress(27);
    assert(!menu);
    select_row(0);
    focused = 0;
    draw_files();
    Rect r = bounds_for(ROW), next = bounds_for(ROW + 1);
    int x = r.x + 120;
    assert(target(x, r.y - 1) == NAME_COL);
    assert(target(x, r.y) == ROW && target(x, next.y) == ROW + 1);
    assert(canvas[r.y + 4][x] == LIGHT);

    /* Labels remain visible even in a clean build without packed icons. */
    int icons_loaded = artwork;
    artwork = 0;
    draw_files();
    Rect tool_rect = bounds_for(MKDIR);
    int ink = 0;
    for (int y = tool_rect.y; y < tool_rect.y + tool_rect.h; y++)
        for (int i = tool_rect.x; i < tool_rect.x + tool_rect.w; i++)
            ink += canvas[y][i] == TEXT;
    assert(ink);
    artwork = icons_loaded;

    /* stdout is the sample stream consumed by tests/framebuffer.rs. */
    focused = 1;
    assert(r.h == 20 && next.y == r.y + r.h);
    for (int n = 0; n < 2; ++n) {
        select_row(n);
        for (int k = 0; k <= 1; ++k) {
            keyboard = k;
            draw_files();
            for (int y = r.y; y < next.y + next.h; ++y)
                printf("%u\n", canvas[y][x]);
        }
    }
}

static void file_actions(void) {
    assert(!strcmp(current()->name, "notes.txt"));
    const int shortcuts[][2] = {
        {'m', MKDIR},         {14, NEW_FILE},    {KUI_FILES_F2, RENAME_ITEM},
        {0x107, DELETE_ITEM}, {'i', PROPERTIES}, {KUI_FILES_ALT_ENTER, PROPERTIES}};
    for (size_t i = 0; i < sizeof shortcuts / sizeof shortcuts[0]; ++i) {
        keypress(shortcuts[i][0]);
        assert(dialog == shortcuts[i][1]);
        draw_files();
        if (dialog == DELETE_ITEM)
            assert(!confirm);
        keypress(27);
        assert(!dialog && !edit && !done);
    }
    keypress(9);
    assert(menu == 1 && menus[0][menu_index] == OPEN);
    keypress(0x102);
    keypress(13);
    assert(dialog == MKDIR && confirm);
    keypress(KUI_FILES_SHIFT_TAB);
    assert(!confirm);
    keypress(13);
    assert(!dialog && !edit && !done);

    /* Pressing a command and releasing outside must cancel it. */
    draw_files();
    Rect tool_rect = bounds_for(MKDIR);
    int x = tool_rect.x + 4, y = tool_rect.y + 4;
    kui_window_input in = {
        .x = x, .y = y, .press_x = -1, .press_y = -1, .flags = KUI_TEAL | KUI_FOCUSED};
    pointer_event(in);
    draw_files();
    assert(canvas[y][x] == HOVER);
    in.buttons = 1;
    in.press_x = x;
    in.press_y = y;
    pointer_event(in);
    draw_files();
    assert(canvas[y][x] == PRESS);
    in.buttons = 0;
    in.x = in.y = in.press_x = in.press_y = -1;
    pointer_event(in);
    draw_files();
    assert(!held && !dialog && canvas[y][x] == FACE);

    click(TOP_FILE);
    assert(menu == 1);
    click(RENAME_ITEM);
    assert(dialog == RENAME_ITEM);
    click(CANCEL);
    assert(!dialog);
    click_button(ROW + 1, 2);
    assert(menu == 5);
    click(PROPERTIES);
    assert(dialog == PROPERTIES);
    keypress(27);
    keypress(24);
    assert(cutting && can(PASTE));
    keypress(3);
    assert(!cutting && can(PASTE));
    click(TOP_EDIT);
    click(FILTER);
    assert(edit == FILTER);
    keypress(27);
    keypress('p');
    assert(show_info && !strcmp(sample, "hello"));
    keypress('p');
    assert(!show_info);
}

static void navigation(void) {
    keypress(0x105); /* Home */
    assert(current()->folder);
    keypress(13);
    assert(!listed && can(BACK));
    keypress(22); /* Paste into the empty folder. */
    assert(!dialog && listed == 1 && !access("notes.txt", F_OK));
    keypress(KUI_FILES_ALT_LEFT);
    assert(!strcmp(cwd, sandbox) && current()->folder && can(FORWARD));
    keypress(KUI_FILES_ALT_RIGHT);
    assert(listed == 1 && !can(FORWARD));
    keypress(8);
    assert(!strcmp(cwd, sandbox));
    keypress(12);
    assert(edit == ADDRESS);
    type_keys("discard");
    keypress(1); /* Ctrl+A replaces all address text. */
    type_keys(sandbox);
    type_keys("/folder");
    keypress(13);
    assert(!edit && !dialog && listed == 1);
    click(CRUMB + strlen(sandbox));
    assert(!strcmp(cwd, sandbox));
    assert(!unlink("folder/notes.txt"));
}

static void menu_actions(void) {
    /* Dispatch through the same hit map as the compositor. Exercise both
       menu Paste routes on an empty directory and check the actual bytes. */
    for (int pass = 0; pass < 2; pass++) {
        click_button(ROW + 1, 2);
        click(COPY);
        assert(!cutting && can(PASTE));
        click(ROW);
        click(TOP_FILE);
        click(OPEN);
        assert(!listed);
        if (pass)
            click_button(EMPTY_AREA, 2);
        else
            click(TOP_EDIT);
        assert(menu == (pass ? 6 : 2));
        click(PASTE);
        assert(!menu && !dialog && listed == 1);
        char data[6] = {0};
        int fd = open("notes.txt", O_RDONLY);
        assert(fd >= 0 && read(fd, data, sizeof data) == 5 && !strcmp(data, "hello") && !close(fd));
        click_button(ROW, 2);
        click(DELETE_ITEM);
        assert(dialog == DELETE_ITEM && !confirm && strstr(notice, "notes.txt"));
        click(OK);
        assert(!listed && access("notes.txt", F_OK));
        click(TOP_GO);
        click(BACK);
        assert(!strcmp(cwd, sandbox));
    }
    click(TOP_GO);
    click(FORWARD);
    click(TOP_GO);
    click(UP);
    assert(!strcmp(cwd, sandbox));
    click(TOP_GO);
    click(ADDRESS);
    assert(edit == ADDRESS);
    keypress(27);
    click_button(ROW + 1, 2);
    click(OPEN);
    assert(show_info && !strcmp(sample, "hello"));
    click(TOP_VIEW);
    click(SHOW_PREVIEW);
    click(ROW + 1);
    assert(!show_info);
    click(ROW + 1);
    assert(show_info && !strcmp(sample, "hello"));
    keypress('p');
    keypress(9);
    assert(menu == 1);
    keypress(0x104);
    assert(menu == 2);
    keypress(9);
    assert(menu == 3);
    keypress(KUI_FILES_SHIFT_TAB);
    assert(menu == 2);
    keypress(0x103);
    assert(menu == 1);
    keypress(27);
    click(TOP_VIEW);
    click(ICONS);
    assert(grid);
    click(TOP_VIEW);
    click(DETAILS);
    assert(!grid);
    click(TOP_VIEW);
    click(PLACES);
    assert(!side_visible());
    click(TOP_VIEW);
    click(PLACES);
    assert(side_visible());
    places_preference = -1;
    click(TOP_VIEW);
    click(REFRESH);
    assert(!dialog && listed == 2);
    click(TOP_FILE);
    click(PROPERTIES);
    assert(dialog == PROPERTIES && strstr(notice, "Modified"));
    click(OK);
    click_button(ROW + 1, 2);
    click(CUT);
    assert(cutting);
    click(TOP_EDIT);
    click(COPY);
    assert(!cutting);
    click(TOP_EDIT);
    click(CUT);
    assert(cutting);
    click_button(ROW + 1, 2);
    click(RENAME_ITEM);
    assert(dialog == RENAME_ITEM);
    click(CANCEL);
    for (int j = 0; j < 2; j++) {
        int action = j ? NEW_FILE : MKDIR;
        click(TOP_FILE);
        click(action);
        assert(dialog == action);
        click(CANCEL);
        click_button(EMPTY_AREA, 2);
        click(action);
        assert(dialog == action);
        click(CANCEL);
    }
    click_button(EMPTY_AREA, 2);
    click(REFRESH);
    assert(!dialog && !menu && listed == 2);
    click(ROW + 1);
    click(TOP_FILE);
    click(DELETE_ITEM);
    assert(dialog == DELETE_ITEM);
    click(CANCEL);
    click(TOP_FILE);
    click(QUIT);
    assert(done);
    done = 0;
}

static void long_name(void) {
    char name[65];
    memset(name, 'W', 60);
    strcpy(name + 60, ".txt");
    create_fixture(name, "full name");
    assert(reload(name));
    assert(current() && !strcmp(current()->name, name));
    keypress('p');
    draw_files();
    assert(!strcmp(sample, "full name"));
    assert(measure(name) > information.w && !strcmp(current()->name, name));
    keypress(KUI_FILES_ALT_ENTER);
    assert(dialog == PROPERTIES && strstr(notice, name));
    keypress(27);
    keypress(KUI_FILES_F2);
    assert(dialog == RENAME_ITEM && !strcmp(field, name));
    keypress(27);
    keypress(0x107);
    assert(dialog == DELETE_ITEM && !confirm && strstr(notice, name));
    keypress(13);
    assert(!dialog && !access(name, F_OK));
    keypress('p');
    assert(!unlink(name));
    keypress(18);
    assert(listed == 2 && !current());
}

static void go_menu(void) {
    /* Remap every place to an actual directory inside the fixture. */
    char paths[4][128];
    for (int i = 0; i < 4; i++) {
        snprintf(paths[i], sizeof paths[i], "%s/place%d", sandbox, i);
        assert(!mkdir(paths[i], 0700));
        locations[i] = paths[i];
    }
    create_fixture("place3/data", "");
    keypress(18);
    for (int i = 0; i < 4; i++) {
        click(TOP_GO);
        assert(menu == 4);
        click(HOME_DIR + i);
        assert(!menu && !strcmp(cwd, paths[i]));
        keypress(KUI_FILES_ALT_LEFT);
        assert(!strcmp(cwd, sandbox));
    }
    assert(!unlink("place3/data"));
    for (int i = 0; i < 4; i++) {
        assert(!rmdir(paths[i]));
        locations[i] = sandbox;
    }
}

static void large_directory(void) {
    char name[32];
    for (int i = 0; i < 540; ++i) {
        snprintf(name, sizeof name, "item%03d.log", i);
        create_fixture(name, "");
    }
    keypress(18);
    assert(listed == 542 && !dialog);
    keypress(0x106); /* End */
    draw_files();
    assert(first > 0 && selected == listed - 1 && !strcmp(current()->name, "notes.txt"));
    bounds_for(ROW + selected);
    click(SIZE_COL);
    assert(sort_column == SIZE_COL && !descending && current()->size == 5);
    click(SIZE_COL);
    assert(descending && selected == 1 && at_row(0)->folder);
    click(TYPE_COL);
    assert(sort_column == TYPE_COL && !strcmp(current()->name, "notes.txt"));
    click(NAME_COL);
    assert(sort_column == NAME_COL && !descending);
    keypress(6); /* Ctrl+F */
    assert(edit == FILTER);
    type_keys("ITEM53");
    assert(listed == 10 && !strcmp(at_row(9)->name, "item539.log"));
    type_keys("x");
    assert(!listed && !current() && !can(DELETE_ITEM));
    keypress(8);
    assert(listed == 10);
    click(CLEAR_FILTER);
    assert(!query[0] && listed == 542);
    keypress('/');
    assert(edit == FILTER);
    keypress(27);

    keypress(0x105);
    draw_files();
    assert(!first);
    pointer_event((kui_window_input){.x = list_area.x + 20,
                                     .y = list_area.y + 20,
                                     .press_x = -1,
                                     .press_y = -1,
                                     .flags = KUI_TEAL | KUI_FOCUSED,
                                     .wheel = -1});
    draw_files();
    assert(first > 0);
    int offset = first;
    click(SCROLL_DOWN);
    assert(first > offset);
    click(SCROLL_UP);
    assert(first == offset);

    Rect thumb = bounds_for(SLIDE);
    kui_window_input drag = {.x = thumb.x + 5,
                             .y = thumb.y + 5,
                             .buttons = 1,
                             .press_x = thumb.x + 5,
                             .press_y = thumb.y + 5,
                             .flags = KUI_TEAL | KUI_FOCUSED};
    pointer_event(drag);
    draw_files();
    drag.y = track_top + travel + 5;
    pointer_event(drag);
    draw_files();
    assert(first == max_first);
    bounds_for(ROW + listed - 1);
    drag.buttons = 0;
    drag.press_x = drag.press_y = -1;
    pointer_event(drag);
    assert(!held);
    keypress(0x105);
    keypress(0x109); /* Page Down */
    assert(selected > 1);
    keypress(0x108);
    assert(!selected);

    click(TOP_VIEW);
    click(ICONS);
    assert(grid && columns > 1);
    Rect a = bounds_for(ROW), b = bounds_for(ROW + 1);
    assert(a.y == b.y && a.x < b.x);
    keypress(0x104);
    assert(selected == 1);
    keypress(0x102);
    assert(selected == 1 + columns);
    keypress('1');
    assert(!grid);
    keypress('2');
    assert(grid);
    click(DETAILS);
    assert(!grid && columns == 1);
    assert(resize_canvas(552, 308));
    draw_files();
    assert(!side_visible() && visible > 0 && visible < listed);
    click(TOP_VIEW);
    click(SHOW_PREVIEW);
    assert(show_info && !side_visible());
    click(SHOW_PREVIEW);
    click(TOP_GO);
    for (int i = 0; i < hit_count; ++i) {
        Rect r = hits[i].r;
        assert(r.x >= 0 && r.y >= 0 && r.x + r.w <= W && r.y + r.h <= H);
    }
    keypress(27);
    assert(!menu);
    for (int i = 0; i < 540; ++i) {
        snprintf(name, sizeof name, "item%03d.log", i);
        assert(!unlink(name));
    }
}

int main(void) {
    if (access("assets/fonts/helvetica/regular.atlas", R_OK))
        assert(!chdir(".."));
    assert(!assets("assets/fonts/helvetica/regular.atlas", "assets/fonts/helvetica/bold.atlas",
                   "build/se98.rgba"));
    assert(measure("…") == 11 && measure("ii") < measure("WW"));
    assert(mkdtemp(sandbox) && !chdir(sandbox));
    for (int i = 0; i < 4; ++i)
        locations[i] = sandbox;
    assert(!mkdir("folder", 0700));
    create_fixture("notes.txt", "hello");
    assert(resize_canvas(872, 488));
    first = 0;
    focused = KUI_FOCUSED;
    selected = -1;
    assert(reload(NULL));
    selection_pixels();
    file_actions();
    navigation();
    menu_actions();
    long_name();
    go_menu();
    large_directory();
    keypress('q');
    assert(done);
    assert(!unlink("notes.txt") && !rmdir("folder"));
    assert(!chdir("/") && !rmdir(sandbox));
    free(view_index);
    free(entries);
    free(canvas[0]);
}
