/* Commands are shared by toolbar, menu, row activation and shortcuts. */
static int done, drag_offset, last_click = -1;
static long clicked_at;
static int filter_first;
static char filter_name[65];

static void menu_open(int number, int x, int y) {
    menu = number;
    menu_x = x;
    menu_y = y;
    menu_index = 0;
    edit = hot = held = 0;
    const int *items = menus[number - 1];
    while (items[menu_index] && !can(items[menu_index]))
        menu_index++;
}
static void filter_change(void) {
    first = *query ? 0 : filter_first;
    rebuild(filter_name);
}
static void activate(int cmd) {
    if (!can(cmd))
        return;
    menu = 0;
    hot = held = 0;
    message[0] = 0;
    if (cmd != FILTER && cmd != ADDRESS)
        edit = 0;
    struct item *i = current();
    if (cmd >= ROW) {
        select_row(cmd - ROW);
        return;
    }
    if (cmd >= CRUMB) {
        char dest[256];
        snprintf(dest, sizeof dest, "%.*s", cmd - CRUMB, cwd);
        navigate(dest, 0);
        return;
    }
    switch (cmd) {
    case TOP_FILE:
    case TOP_EDIT:
    case TOP_VIEW:
    case TOP_GO: {
        int x = 0;
        for (int j = 0; j < hit_count; j++)
            if (hits[j].id == cmd)
                x = hits[j].r.x;
        menu_open(cmd - TOP_FILE + 1, x, 20);
        break;
    }
    case BACK:
    case FORWARD:
        navigate(NULL, cmd == BACK ? -1 : 1);
        break;
    case UP:
        navigate("..", 0);
        break;
    case HOME_DIR:
    case ROOT_DIR:
    case TEMP_DIR:
    case DATA_DIR:
        navigate(locations[cmd - HOME_DIR], 0);
        break;
    case ADDRESS:
        edit = ADDRESS;
        strcpy(field, cwd);
        all_text = 1;
        break;
    case FILTER:
        if (!*query) {
            filter_first = first;
            snprintf(filter_name, sizeof filter_name, "%s", i ? i->name : "");
        }
        edit = FILTER;
        all_text = 1;
        break;
    case CLEAR_FILTER:
        query[0] = 0;
        filter_change();
        break;
    case NAME_COL:
    case TYPE_COL:
    case SIZE_COL:
        sort_by(cmd);
        reveal();
        break;
    case REFRESH:
        reload(i ? i->name : NULL);
        break;
    case PLACES:
        places_preference = !side_visible();
        if (places_preference && W + 8 < 840)
            show_info = 0;
        reveal();
        break;
    case ICONS:
    case DETAILS:
        grid = cmd == ICONS;
        reveal();
        break;
    case OPEN:
        if (i->folder) {
            navigate(i->name, 0);
            break;
        }
        if (!S_ISREG(i->mode)) {
            problem("Only folders and regular files can be opened.");
            break;
        }
        show_info = 1;
        select_row(selected);
        reveal();
        break;
    case SHOW_PREVIEW:
        show_info = !show_info;
        select_row(selected);
        reveal();
        break;
    case EMPTY_AREA:
        select_row(-1);
        break;
    case SCROLL_UP:
    case SCROLL_DOWN:
    case PAGE_UP:
    case PAGE_DOWN:
        first += (cmd == SCROLL_UP || cmd == PAGE_UP ? -1 : 1) *
                 (cmd == PAGE_UP || cmd == PAGE_DOWN ? visible : columns);
        layout();
        break;
    case QUIT:
        done = 1;
        break;
    case MKDIR:
    case NEW_FILE:
    case RENAME_ITEM:
        edit = dialog = cmd;
        confirm = all_text = 1;
        strcpy(field, cmd == RENAME_ITEM ? i->name : "");
        strcpy(notice, cmd == RENAME_ITEM ? "Rename to"
                       : cmd == MKDIR     ? "Folder name"
                                          : "Text file name");
        break;
    case PROPERTIES:
    case DELETE_ITEM: {
        char path[256];
        struct stat st;
        int e = selected_path(path, &st);
        if (e) {
            action_error(e);
            break;
        }
        dialog = cmd;
        confirm = cmd == PROPERTIES;
        if (confirm) {
            char date[64] = "";
            struct tm tm;
            if (st.st_mtime > 0 && gmtime_r(&st.st_mtime, &tm))
                strftime(date, sizeof date, "\nModified   %d %b %Y, %H:%M UTC", &tm);
            snprintf(notice, sizeof notice,
                     "%s\n%s    ·    %ld bytes\nMode %04o    Owner %u    Group %u%s", path,
                     type_of(i), i->size, (unsigned)st.st_mode & 07777, st.st_uid, st.st_gid, date);
        } else {
            char detail[64] = "Only empty folders can be deleted.";
            if (!i->folder)
                snprintf(detail, sizeof detail, "%ld bytes.", i->size);
            snprintf(notice, sizeof notice,
                     "Permanently delete “%s”?\n%s\n%s This cannot be undone.", i->name, path,
                     detail);
        }
        break;
    }
    case CUT:
    case COPY:
    case PASTE:
        file_action(cmd);
        reveal();
        break;
    case CANCEL:
        waiting = dialog = edit = 0;
        break;
    case OK: {
        int action = dialog;
        dialog = edit = confirm = 0;
        if (action != FAILURE && action != PROPERTIES) {
            file_action(action);
            reveal();
        }
        break;
    }
    }
}
static void edit_key(int k) {
    char *s = edit == FILTER ? query : field;
    int n = strlen(s);
    if (k == 1) {
        all_text = 1;
        return;
    }
    if (k == 0x104 || k == 0x106) {
        all_text = 0;
        return;
    }
    if (k != 8 && k != 0x107 && (k < 32 || k > 126))
        return;
    if (all_text)
        n = 0;
    else if (k == 8 && n) {
        do
            n--;
        while (n && ((unsigned char)s[n] & 192) == 128);
    }
    if (k >= 32 && k <= 126) {
        if (n >= 255) {
            problem("That entry is too long.");
            return;
        }
        s[n++] = k;
    }
    s[n] = 0;
    all_text = 0;
    if (edit == FILTER)
        filter_change();
}
static void keypress(int k) {
    keyboard = 1;
    held = hot = 0;
    last_click = -1;
    if (dialog) {
        if (k == 27)
            activate(CANCEL);
        else if (k == 13)
            activate(confirm || dialog == FAILURE || dialog == PROPERTIES ? OK : CANCEL);
        else if (k == 9 || k == KUI_FILES_SHIFT_TAB || (!edit && (k == 0x103 || k == 0x104)))
            confirm = !confirm;
        else if (edit)
            edit_key(k);
        return;
    }
    if (menu) {
        const int *items = menus[menu - 1];
        if (k == 27) {
            menu = 0;
            return;
        }
        if (k == 13) {
            activate(items[menu_index]);
            return;
        }
        if (menu <= 4 && (k == 0x103 || k == 0x104 || k == 9 || k == KUI_FILES_SHIFT_TAB)) {
            int reverse = k == 0x103 || k == KUI_FILES_SHIFT_TAB;
            activate(TOP_FILE + (menu - 1 + (reverse ? 3 : 1)) % 4);
            return;
        }
        int n = 0;
        while (items[n])
            n++;
        if (k == 0x101 || k == 0x102) {
            do
                menu_index = (menu_index + (k == 0x101 ? -1 : 1) + n) % n;
            while (items[menu_index] < 0 || !can(items[menu_index]));
            return;
        }
        menu = 0;
    }
    if (k == 12) {
        activate(ADDRESS);
        return;
    }
    if (k == 6) {
        activate(FILTER);
        return;
    }
    if (edit) {
        if (k == 27) {
            if (edit == FILTER)
                activate(CLEAR_FILTER);
            edit = 0;
        } else if (k == 13 || k == 9 || k == 0x102) {
            int addr = edit == ADDRESS;
            edit = 0;
            if (addr && k == 13)
                navigate(field, 0);
            if (!addr && listed)
                select_row(0);
        } else
            edit_key(k);
        return;
    }
    message[0] = 0;
    switch (k) {
    case 27:
        if (*query)
            activate(CLEAR_FILTER);
        else
            select_row(-1);
        return;
    case 'q':
    case 17:
        activate(QUIT);
        return;
    case 'm':
        activate(MKDIR);
        return;
    case 14:
        activate(NEW_FILE);
        return;
    case KUI_FILES_F2:
    case 'r':
        activate(RENAME_ITEM);
        return;
    case 'd':
    case 0x107:
        activate(DELETE_ITEM);
        return;
    case KUI_FILES_ALT_ENTER:
    case 'i':
        activate(PROPERTIES);
        return;
    case 24:
        activate(CUT);
        return;
    case 3:
        activate(COPY);
        return;
    case 22:
        activate(PASTE);
        return;
    case 18:
        activate(REFRESH);
        return;
    case KUI_FILES_ALT_LEFT:
        activate(BACK);
        return;
    case KUI_FILES_ALT_RIGHT:
        activate(FORWARD);
        return;
    case 8:
        activate(UP);
        return;
    case '/':
        activate(FILTER);
        return;
    case 'p':
        activate(SHOW_PREVIEW);
        return;
    case '1':
    case '2':
        activate(k == '1' ? DETAILS : ICONS);
        return;
    case 13:
        activate(OPEN);
        return;
    case 's':
        activate(NAME_COL + (sort_column - NAME_COL + 1) % 3);
        return;
    case 9:
        activate(TOP_FILE);
        return;
    }
    if (!listed)
        return;
    int n = selected;
    switch (k) {
    case 'j':
    case 0x102:
        n = n < 0 ? 0 : n + columns;
        break;
    case 'k':
    case 0x101:
        n -= columns;
        break;
    case 0x103:
        n--;
        break;
    case 0x104:
        n++;
        break;
    case 0x105:
        n = 0;
        break;
    case 0x106:
        n = listed - 1;
        break;
    case 0x108:
        n -= visible;
        break;
    case 0x109:
        n += visible;
        break;
    default:
        return;
    }
    select_row(clamp_i(n, listed - 1));
    reveal();
}
static long millis(void) {
    struct timespec t = {0};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}
static int pointer_event(kui_window_input in) {
    static int previous, awaiting_origin;
    int x = in.x, y = in.y, id = target(x, y), was = previous;
    previous = in.buttons;
    if (!focused || x < 0 || y < 0) {
        int changed = hot || held;
        hot = held = 0;
        return changed;
    }
    if (!menu && !dialog && in.wheel) {
        if (show_info && inside(information, x, y))
            preview_offset = clamp_i(preview_offset - in.wheel * 3, preview_max);
        else if (inside(list_area, x, y))
            first = clamp_i(first - in.wheel * columns * 3, max_first);
        last_click = -1;
        return 1;
    }
    if (!dialog && !menu && (in.buttons & 2) && !(was & 2) && inside(list_area, x, y)) {
        keyboard = 0;
        select_row(id >= ROW ? id - ROW : -1);
        menu_open(current() ? 5 : 6, x, y);
        return 1;
    }
    // The compositor records the press origin after painting its first
    // down frame. Arm only when that origin arrives, never on drag-in.
    if (!(in.buttons & 1))
        awaiting_origin = 0;
    if ((in.buttons & 1) && (!(was & 1) || awaiting_origin)) {
        awaiting_origin = in.press_x < 0;
        keyboard = 0;
        if (menu && !id) {
            awaiting_origin = 0;
            menu = 0;
            hot = held = 0;
            return 1;
        }
        if (!dialog && id != FILTER && id != ADDRESS)
            edit = 0;
        held = target(in.press_x, in.press_y);
        if (held == SLIDE)
            drag_offset = y - thumb_y;
        hot = id;
        return 1;
    }
    if (held == SLIDE && (in.buttons & 1) && travel) {
        int next = clamp_i(y - track_top - drag_offset, travel) * max_first / travel;
        if (next == first)
            return 0;
        first = next;
        return 1;
    }
    if ((was & 1) && !(in.buttons & 1)) {
        int click = id && held == id;
        held = 0;
        hot = id;
        if (click) {
            if (dialog && id == edit) {
                confirm = 1;
                return 1;
            }
            long now = millis();
            int twice = id >= ROW && id == last_click && now - clicked_at <= 420;
            last_click = twice ? -1 : id;
            clicked_at = now;
            activate(twice ? OPEN : id);
        }
        return 1;
    }
    if (id != hot) {
        hot = id;
        if (menu && id)
            keyboard = 0;
        return 1;
    }
    return 0;
}
static int files_desktop(void) {
    if (assets("/usr/share/compact.atlas", "/usr/share/compact-bold.atlas",
               "/usr/share/se98.rgba") ||
        !reload(NULL))
        return 1;
    char title[96] = {0}, prev[256] = "";
    int dirty = 1;
    while (!done && !closed) {
        int32_t size[2];
        kui_window_input input;
        if (kui_viewport(0, size) || kui_poll_window(0, &input))
            break;
        int w = max_i(552, min_i(size[0], 1920)), h = max_i(308, min_i(size[1], 1080));
        if (W != w || H != h) {
            if (!resize_canvas(w, h))
                break;
            held = menu = 0;
            dirty = 1;
        }
        if (focused != (input.flags & KUI_FOCUSED)) {
            focused = input.flags & KUI_FOCUSED;
            dirty = 1;
            if (!focused)
                menu = 0;
        }
        if (dirty) {
            reveal();
            draw_files();
        }
        if (input.key) {
            keypress(input.key);
            dirty = 1;
        } else
            dirty |= pointer_event(input);
        if (dirty) {
            if (strcmp(prev, cwd)) {
                strcpy(prev, cwd);
                snprintf(title, sizeof title, "%s — Files",
                         cwd[1] ? strrchr(cwd, '/') + 1 : "File System");
                kui_window_title(0, title);
            }
            draw_files();
            publish();
            dirty = 0;
        }
        if (!input.key)
            usleep(12000);
    }
    kui_close(0);
    return closed;
}
