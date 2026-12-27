/* One geometry pass builds both the pixels and the hit map. */
typedef struct bounds Rect;
static struct hit {
    Rect r;
    int id;
} hits[1200];
static int hit_count, track_top, thumb_h, thumb_y, travel, max_first;
static Rect list_area, information;
static unsigned char sprites[65 * 5120], bold_atlas[16384];
static int artwork;
static int min_i(int a, int b) { return a < b ? a : b; }
static int max_i(int a, int b) { return a > b ? a : b; }
static int clamp_i(int v, int max) { return max_i(0, min_i(v, max)); }
static int inside(Rect r, int x, int y) {
    return x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
}
static void hit(Rect r, int id) {
    if (hit_count < (int)(sizeof hits / sizeof hits[0]))
        hits[hit_count++] = (struct hit){r, id};
}
static int target(int x, int y) {
    for (int j = hit_count - 1; j >= 0; j--)
        if (inside(hits[j].r, x, y))
            return hits[j].id;
    return NONE;
}
static int over(int id) { return hot == id && !held; }
static int pressed(int id) { return hot == id && held == id; }
static int assets(const char *reg, const char *bold, const char *path) {
    atlas = bold_atlas;
    int fail = load_atlas(bold);
    atlas = regular_atlas;
    if (fail || load_atlas(reg))
        return -1;
    FILE *f = fopen(path, "rb");
    char magic[8];
    artwork = f && fread(magic, 1, 8, f) == 8 && !memcmp(magic, "KUIICON1", 8) &&
              fread(sprites, 1, sizeof sprites, f) == sizeof sprites && fgetc(f) == EOF;
    if (f)
        fclose(f);
    return 0;
}
static void sprite(int x, int y, int id, int n, int disabled) {
    if (!artwork || id < 0 || id >= 65 || x < 0 || y < 0 || x + n > W || y + n > H)
        return;
    const unsigned char *p = sprites + (n == 32 ? 65 * 1024 : 0) + id * n * n * 4;
    for (int i = 0; i < n * n; i++, p += 4) {
        if (!p[3])
            continue;
        uint32_t *dst = &canvas[y + i / n][x + i % n], rgb = 0;
        for (int c = 0; c < 3; c++) {
            unsigned bg = (*dst >> (16 - c * 8)) & 255, fg = disabled ? (bg + p[c] + 1) / 2 : p[c];
            rgb = rgb * 256 + (fg * p[3] + bg * (255 - p[3]) + 127) / 255;
        }
        *dst = rgb;
    }
}
static void icon(int x, int y, int id) { sprite(x, y, id, 16, 0); }
static void strong(int x, int y, int w, const char *s) {
    atlas = bold_atlas;
    text_label(x, y, w, s, TEXT);
    atlas = regular_atlas;
}
static void rule(int x, int y, int w) {
    box(x, y, w, 1, SHADOW);
    box(x, y + 1, w, 1, HIGHLIGHT);
}
static void divider(int x, int y) {
    box(x, y, 1, 28, SHADOW);
    box(x + 1, y, 1, 28, HIGHLIGHT);
}
static void arrow(int x, int y, int up) {
    for (int j = 0; j < 4; j++)
        box(x - j, y + (up ? j : 3 - j), 1 + j * 2, 1, TEXT);
}
static void container(Rect r) {
    box(r.x, r.y, r.w, r.h, FACE);
    ring(r, LIGHT, EDGE);
    ring(inset(r), HIGHLIGHT, SHADOW);
}
static void label_name(int x, int y, int w, const char *name) {
    const char *ext = strrchr(name, '.');
    if (measure(name) <= w || !ext || ext == name || measure(ext) + 30 > w) {
        text_label(x, y, w, name, TEXT);
        return;
    }
    int left = w - measure(ext) - measure("…");
    const char *p = name;
    while (*p) {
        const char *q = p;
        int a = next_glyph(&q)[8];
        if (a > left)
            break;
        left -= a;
        p = q;
    }
    char buf[80];
    snprintf(buf, sizeof buf, "%.*s…%s", (int)(p - name), name, ext);
    text_label(x, y, w, buf, TEXT);
}
static const char *wrap_line(const char *s, int w, char *buf, int size) {
    const char *p = s, *space = NULL;
    while (*p && *p != '\n') {
        const char *q = p;
        int a = next_glyph(&q)[8];
        if (a > w || q - s >= size) {
            if (space && space > s)
                p = space;
            break;
        }
        if (*p == ' ')
            space = p;
        p = q;
        w -= a;
    }
    memcpy(buf, s, p - s);
    buf[p - s] = 0;
    return *p == '\n' || *p == ' ' ? p + 1 : p;
}
static void bytes_text(long n, char *buf) {
    char b[32];
    int j = 0, k = snprintf(b, sizeof b, "%ld", n);
    for (int i = 0; i < k; i++) {
        if (i && (k - i) % 3 == 0)
            buf[j++] = ',';
        buf[j++] = b[i];
    }
    strcpy(buf + j, " B");
}
static const char *cmd_name[] = {
    "",        "Open",        "New folder", "New file", "Rename",  "Delete",  "Properties",
    "Close",   "Cut",         "Copy",       "Paste",    "Filter",  "Details", "Icons",
    "Preview", "Places",      "Refresh",    "Back",     "Forward", "Up",      "Address",
    "Home",    "File System", "Temporary",  "Data",     "Name",    "Type",    "Size"};
static const char *shortcuts[] = {
    "",  "Enter",  "M",      "Ctrl+N",   "F2",        "Del",       "Alt+Enter",
    "Q", "Ctrl+X", "Ctrl+C", "Ctrl+V",   "Ctrl+F",    "1",         "2",
    "P", "",       "Ctrl+R", "Alt+Left", "Alt+Right", "Backspace", "Ctrl+L",
    "",  "",       "",       "",         "",          "",          ""};
static const int marks[] = {-1, 7,  48, 61, 50, 51, 53, -1, -1, 49, -1, 16, -1,
                            -1, 53, -1, 55, 11, 10, 47, 59, 58, 0,  45, 7};
static const int menus[][10] = {
    {OPEN, MKDIR, NEW_FILE, RENAME_ITEM, DELETE_ITEM, PROPERTIES, QUIT},
    {CUT, COPY, PASTE, FILTER},
    {DETAILS, ICONS, SHOW_PREVIEW, PLACES, REFRESH},
    {BACK, FORWARD, UP, ADDRESS, HOME_DIR, ROOT_DIR, TEMP_DIR, DATA_DIR},
    {OPEN, -1, CUT, COPY, -1, RENAME_ITEM, DELETE_ITEM, -1, PROPERTIES},
    {MKDIR, NEW_FILE, PASTE, REFRESH}};
static int side_visible(void) {
    return (places_preference < 0 ? W + 8 >= 680 : places_preference) &&
           (!show_info || W + 8 >= 840);
}
static int latched(int id) {
    return (id == DETAILS && !grid) || (id == ICONS && grid) || (id == SHOW_PREVIEW && show_info) ||
           (id == PLACES && side_visible());
}
static void popup(void) {
    const int *items = menus[menu - 1];
    int h = 6;
    for (int j = 0; items[j]; j++) {
        if (items[j] >= HOME_DIR && items[j] <= DATA_DIR && !can(items[j]))
            continue;
        h += items[j] < 0 ? 8 : 23;
    }
    int x = clamp_i(menu_x, W - 206), y = clamp_i(menu_y, H - h);
    container((Rect){x, y, 206, h});
    y += 3;
    hit_count = 0;
    for (int j = 0; items[j]; j++) {
        int id = items[j];
        if (id >= HOME_DIR && id <= DATA_DIR && !can(id))
            continue;
        if (id < 0) {
            rule(x + 6, y + 3, 194);
            y += 8;
            continue;
        }
        int active = can(id), lit = active && (keyboard ? menu_index == j : hot == id);
        Rect r = {x + 3, y, 200, 23};
        hit(r, active ? id : NONE);
        if (lit)
            box(r.x, r.y, 200, 23, pressed(id) ? CHECKED : ACCENT);
        if (latched(id)) {
            for (int t = 0; t < 9; t++)
                box(x + 12 + t, y + 9 + (t <= 3 ? t : 6 - t), 2, 2, TEXT);
        } else
            sprite(x + 9, y + 3, marks[id], 16, !active);
        unsigned c = active ? TEXT : DISABLED;
        if (id == OPEN && active)
            strong(x + 35, y + 3, 100, cmd_name[id]);
        else
            text_label(x + 35, y + 3, 100, cmd_name[id], c);
        int len = measure(shortcuts[id]);
        text_label(x + 195 - len, y + 3, len, shortcuts[id],
                   lit      ? TEXT
                   : active ? SECONDARY
                            : DISABLED);
        y += 23;
    }
}
static void tool(int x, int w, int id) {
    Rect r = {x, 22, w, 38};
    int enabled = can(id), shift = enabled && pressed(id);
    if (enabled)
        hit(r, id);
    if (latched(id) || shift || (enabled && over(id))) {
        int low = latched(id) || shift;
        box(x, 22, w, 38, shift ? PRESS : low ? CHECKED : HOVER);
        ring(r, low ? SHADOW : HIGHLIGHT, low ? HIGHLIGHT : SHADOW);
    }
    int mid = x + w / 2 + shift;
    if (id == DETAILS)
        for (int j = 0; j < 3; j++) {
            box(mid - 8, 26 + j * 5, 3, 3, SECONDARY);
            box(mid - 3, 27 + j * 5, 11, 1, TEXT);
        }
    else if (id == ICONS)
        for (int i = 0; i < 4; i++)
            ring((Rect){mid - 6 + i % 2 * 7, 26 + i / 2 * 7, 5, 5}, TEXT, TEXT);
    else
        sprite(mid - 8, 24 + shift, marks[id], 16, !enabled);
    const char *s = cmd_name[id];
    text_label(mid - measure(s) / 2, 42 + shift, w, s, enabled ? TEXT : DISABLED);
}
static void input_text(int x, int y, int w, const char *s) {
    while (*s && measure(s) >= w)
        next_glyph(&s);
    int a = measure(s);
    if (all_text && a)
        box(x, y, a, 16, ACCENT);
    text_label(x, y, w, s, TEXT);
    box(x + a, y, 1, 16, BRIGHT);
}
static void toolbar(void) {
    const char *head[] = {"File", "Edit", "View", "Go"};
    int x = 8;
    for (int j = 0; j < 4; j++) {
        int w = measure(head[j]) + 18;
        Rect r = {x - 8, 0, w, 20};
        hit(r, TOP_FILE + j);
        if (menu == j + 1 || over(TOP_FILE + j))
            box(r.x, 0, w, 20, menu == j + 1 ? ACCENT : HOVER);
        text_label(x, 2, w, head[j], TEXT);
        x += w;
    }
    rule(2, 20, W - 4);
    x = 4;
    int tools2[] = {BACK, FORWARD, UP, MKDIR, NEW_FILE, REFRESH};
    for (int i = 0; i < 6; i++) {
        if (i == 5 && W + 8 < 604)
            break;
        if (i == 3 || i == 5) {
            divider(x + 3, 27);
            x += 8;
        }
        int w = i == 3 ? 72 : 60;
        tool(x, w, tools2[i]);
        x += w;
    }
    tool(W - 192, 60, DETAILS);
    tool(W - 132, 60, ICONS);
    divider(W - 69, 27);
    tool(W - 64, 60, SHOW_PREVIEW);
    rule(2, 61, W - 4);
    text_label(8, 69, 56, "Address", SECONDARY);
    int fw = max_i(132, min_i(192, (W + 8) / 4)), fx = W - 4 - fw;
    Rect a = {68, 66, fx - 76, 22}, f = {fx, 66, fw, 22};
    recess(a, edit == ADDRESS);
    hit(a, ADDRESS);
    icon(74, 69, 59);
    if (edit == ADDRESS)
        input_text(96, 69, fx - 110, field);
    else {
        char path[256];
        strcpy(path, cwd);
        x = 96;
        int offsets[130] = {0}, n = 1;
        for (int j = 1; path[j]; j++)
            if (j == 1 || path[j - 1] == '/')
                offsets[n++] = j;
        for (int j = 2; j < n; j++)
            path[offsets[j] - 1] = 0;
        int start = n - 1;
        int used = measure(n > 1 ? path + offsets[start] : "File System") + 12;
        while (start > 0) {
            int next = used + 19 + measure(start == 1 ? "File System" : path + offsets[start - 1]);
            if (next > fx - 14 - x)
                break;
            used = next;
            start--;
        }
        for (int j = start; j < n; j++) {
            const char *part = j ? path + offsets[j] : "File System";
            int id = CRUMB + (j ? offsets[j] + strlen(part) : 1);
            atlas = j == n - 1 ? bold_atlas : regular_atlas;
            int w = min_i(measure(part), fx - 14 - x);
            Rect r = {x - 3, 68, w + 6, 18};
            hit(r, id);
            if (over(id))
                box(r.x, r.y, r.w, r.h, HOVER);
            text_label(x, 69, w, part, TEXT);
            atlas = regular_atlas;
            if (j == n - 1)
                break;
            for (int u = 0; u < 4; u++)
                box(x + w + 7 + u, 73 + u, 1, 7 - u * 2, SECONDARY);
            x += w + 19;
        }
    }
    recess(f, edit == FILTER);
    hit(f, FILTER);
    icon(fx + 6, 69, 16);
    if (edit == FILTER)
        input_text(fx + 28, 69, fw - 48, query);
    else
        text_label(fx + 28, 69, fw - 48, *query ? query : "Filter this folder",
                   *query ? TEXT : SECONDARY);
    if (*query) {
        hit((Rect){W - 25, 68, 19, 18}, CLEAR_FILTER);
        for (int i = 0; i < 7; i++) {
            box(W - 19 + i, 74 + i, 2, 1, TEXT);
            box(W - 19 + i, 80 - i, 2, 1, TEXT);
        }
    }
}
static void heading(int x, int y, int w, const char *t, int id) {
    Rect r = {x, y, w, 20};
    raised(r, id && over(id), id && pressed(id));
    if (!id) {
        strong(x + 6, y + 2, w - 12, t);
        return;
    }
    hit(r, id);
    text_label(x + 6, y + 2, w - 18, t, TEXT);
    if (id == sort_column)
        arrow(x + w - 9, y + 8, !descending);
}
static void places(int h) {
    recess((Rect){4, 96, 144, h}, 0);
    heading(6, 98, 140, "Places", 0);
    int y = 122;
    for (int i = 0; i < 4; i++) {
        if (!available[i])
            continue;
        int id = HOME_DIR + i;
        Rect r = {6, y, 140, 24};
        hit(r, id);
        const char *s = locations[i];
        int n = strlen(s);
        int active = !strcmp(cwd, s) || (i != 1 && !strncmp(cwd, s, n) && cwd[n] == '/');
        if (active || over(id) || pressed(id))
            box(6, y, 140, 24, active || pressed(id) ? CHECKED : HOVER);
        icon(12, y + 4, place_icons[i]);
        text_label(34, y + 4, 108, place_names[i], TEXT);
        y += 24;
    }
    if (capacity_known && capacity && h >= 230) {
        y = 96 + h - 58;
        rule(14, y, 124);
        strong(14, y + 10, 72, !strncmp(cwd, "/tmp", 4) ? "Temporary" : "Home");
        char buf[32];
        int pct = 100 * (capacity - remaining) / capacity;
        snprintf(buf, sizeof buf, "%d%% used", pct);
        text_label(138 - measure(buf), y + 10, 64, buf, SECONDARY);
        recess((Rect){14, y + 32, 124, 16}, 0);
        box(16, y + 34, 120 * pct / 100, 12, BRIGHT);
    }
}
static void layout(void) {
    int x = side_visible() ? 152 : 4;
    information = (Rect){W - 224, 96, 220, H - 120};
    list_area = (Rect){x, 96, W - 4 - x - (show_info ? 224 : 0), H - 120};
    int w = list_area.w - 4, h = list_area.h - 4;
    columns = grid ? max_i(1, w / 106) : 1;
    int lines = grid ? h / 84 : (h - 20) / 20;
    if (grid && columns * lines < listed)
        columns = max_i(1, (w - 16) / 106);
    visible = columns * lines;
    max_first = max_i(0, ((listed + columns - 1) / columns - lines) * columns);
    first = clamp_i(first, max_first) / columns * columns;
}
static void reveal(void) {
    layout();
    if (selected < 0)
        return;
    if (selected < first)
        first = selected / columns * columns;
    if (selected >= first + visible)
        first = (selected / columns + 1) * columns - visible;
}
static void scrollbar(int x, int y, int h) {
    ring((Rect){x, y, 16, h}, SHADOW, HIGHLIGHT);
    box(x + 1, y + 1, 14, h - 2, INACTIVE);
    for (int j = 0; j < 2; j++) {
        int id = j ? SCROLL_DOWN : SCROLL_UP;
        Rect r = {x, y + j * (h - 16), 16, 16};
        hit(r, id);
        raised(r, over(id), pressed(id));
        arrow(x + 8, r.y + 6, !j);
    }
    track_top = y + 16;
    thumb_h = max_i(16, (h - 32) * visible / listed);
    travel = h - 32 - thumb_h;
    thumb_y = track_top + first * travel / max_first;
    hit((Rect){x, track_top, 16, thumb_y - track_top}, PAGE_UP);
    hit((Rect){x, thumb_y + thumb_h, 16, travel - (thumb_y - track_top)}, PAGE_DOWN);
    Rect thumb = {x, thumb_y, 16, thumb_h};
    hit(thumb, SLIDE);
    raised(thumb, over(SLIDE), held == SLIDE);
}
static void paint_list(void) {
    Rect r = list_area;
    recess(r, 0);
    hit(r, EMPTY_AREA);
    int x = r.x + 2, y = r.y + 2, w = r.w - 4, h = r.h - 4;
    if (max_first) {
        w -= 16;
        scrollbar(x + w, y, h);
    }
    int sw = w >= 440 ? 96 : 78, tw = w >= 440 ? 112 : 84, nw = w - sw - tw;
    if (!grid) {
        heading(x, y, nw, "Name", NAME_COL);
        heading(x + nw, y, tw, "Type", TYPE_COL);
        heading(x + nw + tw, y, sw, "Size", SIZE_COL);
        y += 20;
    }
    if (!listed) {
        int cx = x + w / 2, cy = r.y + h / 2 - 25;
        sprite(cx - 16, cy, 59, 32, 0);
        const char *t = count ? "No matching items." : "This folder is empty.";
        atlas = bold_atlas;
        text_label(cx - measure(t) / 2, cy + 42, w - 8, t, TEXT);
        atlas = regular_atlas;
        t = count ? "Clear the filter to see all items."
                  : "Use New folder or New file to add an item.";
        text_label(cx - measure(t) / 2, cy + 64, w - 8, t, SECONDARY);
        return;
    }
    for (int j = 0; j < visible && j + first < listed; j++) {
        int index = first + j, id = ROW + index;
        struct item *i = at_row(index);
        Rect row =
            grid ? (Rect){x + j % columns * w / columns, y + j / columns * 84, w / columns, 84}
                 : (Rect){x, y + j * 20, w, 20};
        hit(row, id);
        int active = index == selected;
        if (active || pressed(id) || over(id))
            box(row.x, row.y, row.w, row.h,
                pressed(id) ? CHECKED
                : active    ? (focused && !dialog ? ACCENT : LIGHT)
                            : HOVER);
        int k = i->folder ? 45 : 46;
        if (grid) {
            int mid = row.x + row.w / 2;
            sprite(mid - 16, row.y + 8, k, 32, 0);
            char buf[66];
            const char *tail = wrap_line(i->name, row.w - 12, buf, sizeof buf);
            text_label(mid - measure(buf) / 2, row.y + 44, row.w - 12, buf, TEXT);
            int len = min_i(row.w - 12, measure(tail));
            label_name(mid - len / 2, row.y + 60, len, tail);
        } else {
            int yy = row.y + 2;
            icon(x + 6, yy, k);
            label_name(x + 26, yy, nw - 36, i->name);
            unsigned c = active ? TEXT : SECONDARY;
            text_label(x + nw + 6, yy, tw - 12, type_of(i), c);
            if (!i->folder) {
                char size[40];
                bytes_text(i->size, size);
                int len = min_i(sw - 12, measure(size));
                text_label(x + w - 8 - len, yy, len, size, c);
            }
        }
        if (active && keyboard && focused && !dialog && !menu && !edit)
            focus_ring(row, TEXT);
    }
}
static void details_pane(void) {
    Rect r = information;
    int x = r.x, y = r.y;
    box(x, y, r.w, r.h, FACE);
    ring(r, SHADOW, HIGHLIGHT);
    ring(inset(r), EDGE, LIGHT);
    heading(x + 2, y + 2, 216, "File details", 0);
    struct item *i = current();
    if (!i) {
        text_label(x + 10, y + 34, 200, "Select an item to see details.", SECONDARY);
        return;
    }
    // Use the same scroll offset for metadata and preview on short windows.
    int offset = preview_offset, line = 0;
    char buf[256];
    const char *s = i->name;
    if (!offset)
        sprite(x + 10, y + 32, i->folder ? 45 : 46, 32, 0);
    atlas = bold_atlas;
    while (*s) {
        s = wrap_line(s, 162, buf, sizeof buf);
        if (line >= offset && 28 + 16 * (line - offset) + 16 <= r.h - 4)
            text_label(x + 50, y + 28 + 16 * (line - offset), 162, buf, TEXT);
        line++;
    }
    atlas = regular_atlas;
    line = max_i(line, 3);
    int top = 28 + 16 * (line - offset);
    if (top >= 18 && top + 9 < r.h)
        rule(x + 10, y + top + 7, 200);
    char size[64] = "", stamp[48] = "";
    if (!i->folder)
        snprintf(size, sizeof size, "%ld bytes", i->size);
    struct tm t;
    if (i->modified > 0 && gmtime_r(&i->modified, &t))
        strftime(stamp, sizeof stamp, "%d %b %Y, %H:%M", &t);
    const char *a[] = {"Type", "Size", "Modified", "Mode"};
    const char *b[] = {type_of(i), size, stamp, buf};
    snprintf(buf, sizeof buf, "%04o", (unsigned)i->mode & 07777);
    top += 16;
    for (int j = 0; j < 4; j++)
        if (*b[j]) {
            if (top >= 24 && top + 16 <= r.h - 4) {
                text_label(x + 10, y + top, 68, a[j], SECONDARY);
                text_label(x + 80, y + top, 132, b[j], TEXT);
            }
            top += 20;
        }
    if (*sample) {
        top += 10;
        if (top >= 24 && top + 16 <= r.h - 4) {
            strong(x + 10, y + top, 86, "Text preview");
            rule(x + 97, y + top + 7, 113);
        }
        top += 22;
        if (top + 22 <= r.h - 8)
            recess((Rect){x + 8, y + max_i(24, top), 204, r.h - max_i(24, top) - 8}, 0);
        top += 8;
        s = sample;
        while (*s) {
            s = wrap_line(s, 188, buf, sizeof buf);
            if (top >= 32 && top + 16 <= r.h - 10)
                text_label(x + 16, y + top, 188, buf, TEXT);
            top += 16;
        }
    }
    preview_max = max_i(0, (top + offset * 16 + 10 - r.h + 15) / 16);
}
static void footer(void) {
    char buf[80];
    int y = H - 20;
    int widths[] = {136, W - 320, 180};
    int x = 0;
    for (int j = 0; j < 3; j++) {
        int w = widths[j];
        ring((Rect){x, y, w, 20}, SHADOW, HIGHLIGHT);
        if (!j) {
            if (*query)
                snprintf(buf, sizeof buf, "%d of %d items", listed, count);
            else
                snprintf(buf, sizeof buf, "%d item%s", count, count == 1 ? "" : "s");
        } else if (j == 1) {
            if (*message)
                snprintf(buf, sizeof buf, "%.79s", message);
            else if (!current())
                strcpy(buf, "No selection");
            else if (current()->folder)
                strcpy(buf, "1 selected    ·    Folder");
            else {
                char size[48];
                bytes_text(current()->size, size);
                snprintf(buf, sizeof buf, "1 selected    ·    %s", size);
            }
        } else if (capacity_known) {
            unsigned long long hundredths = remaining * 100 / 1048576;
            snprintf(buf, sizeof buf, "%llu.%02llu MiB free", hundredths / 100, hundredths % 100);
        } else
            buf[0] = 0;
        text_label(x + 6, y + 2, w - 12, buf, SECONDARY);
        x += w + 2;
    }
}
static void dialog_button(int x, int y, int id, const char *s, int primary) {
    Rect r = {x, y, 88, 24};
    hit(r, id);
    if (primary) {
        ring(r, EDGE, EDGE);
        r = inset(r);
    }
    int shift = pressed(id);
    raised(r, over(id), shift);
    if (primary || dialog == DELETE_ITEM || dialog == REPLACE)
        atlas = bold_atlas;
    text_label(x + 44 - measure(s) / 2 + shift, y + 4 + shift, 80, s, TEXT);
    atlas = regular_atlas;
    if (dialog == FAILURE || dialog == PROPERTIES || (id == OK) == confirm)
        focus_ring(r, BRIGHT);
}
static void modal(void) {
    hit_count = 0;
    const char *title = dialog == FAILURE ? "Files error"
                        : dialog == REPLACE
                            ? (S_ISDIR(pending.target.st_mode) ? "Replace folder" : "Replace file")
                        : dialog == OTHER_VOLUME ? "Move unavailable"
                        : dialog == DELETE_ITEM  ? "Delete item"
                                                 : cmd_name[dialog];
    const char *verb = dialog == REPLACE        ? "Replace"
                       : dialog == OTHER_VOLUME ? "Copy here"
                       : dialog == DELETE_ITEM  ? "Delete"
                       : dialog == RENAME_ITEM  ? "Rename"
                       : edit                   ? "Create"
                                                : "OK";
    int single = dialog == FAILURE || dialog == PROPERTIES;
    int k = dialog == FAILURE || dialog == OTHER_VOLUME  ? 38
            : dialog == REPLACE || dialog == DELETE_ITEM ? 37
                                                         : marks[dialog];
    int w = 460, x = (W - w) / 2;
    char lines[12][256];
    const char *p = notice;
    int n = 0;
    while (*p && n < 12)
        p = wrap_line(p, w - 76, lines[n++], 256);
    int h = max_i(162, 102 + 16 * n);
    int y = (H - h) / 2;
    container((Rect){x, y, w, h});
    box(x + 4, y + 4, w - 8, 22, ACCENT);
    icon(x + 7, y + 7, k);
    if (dialog == DELETE_ITEM)
        title = current()->folder ? "Delete folder" : "Delete file";
    strong(x + 27, y + 7, w - 40, title);
    sprite(x + 16, y + 42, k, 32, 0);
    for (int j = 0; j < n; j++)
        text_label(x + 60, y + 38 + j * 16, w - 76, lines[j], TEXT);
    if (edit) {
        Rect r = {x + 60, y + 66, w - 76, 24};
        recess(r, 1);
        hit(r, edit);
        input_text(r.x + 7, r.y + 4, r.w - 14, field);
    }
    rule(x + 14, y + h - 53, w - 28);
    dialog_button(x + w - (single ? 104 : 200), y + h - 40, OK, verb, edit || single);
    if (!single)
        dialog_button(x + w - 104, y + h - 40, CANCEL, "Cancel", !edit);
}
static void draw_files(void) {
    layout();
    hit_count = 0;
    box(0, 0, W, H, FACE);
    toolbar();
    if (side_visible())
        places(H - 120);
    paint_list();
    if (show_info)
        details_pane();
    footer();
    if (menu)
        popup();
    if (dialog)
        modal();
}
