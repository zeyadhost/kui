/* Compact directory state. Row numbers refer to a filtered, sorted view.
 * Filesystem calls always use complete names from the directory snapshot. */
#include <time.h>
#include <sys/statvfs.h>
#include <strings.h>

enum command {
    NONE,
    OPEN,
    MKDIR,
    NEW_FILE,
    RENAME_ITEM,
    DELETE_ITEM,
    PROPERTIES,
    QUIT,
    CUT,
    COPY,
    PASTE,
    FILTER,
    DETAILS,
    ICONS,
    SHOW_PREVIEW,
    PLACES,
    REFRESH,
    BACK,
    FORWARD,
    UP,
    ADDRESS,
    HOME_DIR,
    ROOT_DIR,
    TEMP_DIR,
    DATA_DIR,
    NAME_COL,
    TYPE_COL,
    SIZE_COL,
    CLEAR_FILTER,
    TOP_FILE,
    TOP_EDIT,
    TOP_VIEW,
    TOP_GO,
    EMPTY_AREA,
    SCROLL_UP,
    SCROLL_DOWN,
    PAGE_UP,
    PAGE_DOWN,
    SLIDE,
    OK,
    CANCEL,
    FAILURE,
    REPLACE,
    OTHER_VOLUME,
    CRUMB = 100,
    ROW = 500
};
static const char *locations[] = {"/home", "/", "/tmp", "/data"};
static const char *place_names[] = {"Home", "File System", "Temporary", "Data"};
static const int place_icons[] = {58, 0, 45, 7};
static int available[4], capacity_known;
static unsigned long long capacity, remaining;
static int focused, keyboard, hot, held, dialog, edit, all_text, confirm, menu, menu_x, menu_y,
    menu_index;
static int grid, show_info, places_preference = -1, first, visible = 1, columns = 1,
                            sort_column = NAME_COL, descending;
static int *view_index, listed;
static char query[256], field[256], notice[512], sample[2049], clip_path[256];
static struct stat original;
static int cutting, preview_offset, preview_max;
static struct item *at_row(int n) { return n < 0 || n >= listed ? NULL : &entries[view_index[n]]; }
static struct item *current(void) { return at_row(selected); }
static const char *type_of(const struct item *i) {
    if (i->folder)
        return "Folder";
    if (S_ISLNK(i->mode))
        return "Link";
    if (!S_ISREG(i->mode))
        return "Device";
    const char *ext = strrchr(i->name, '.');
    if (ext) {
        if (!strcasecmp(ext, ".csv"))
            return "CSV file";
        if (!strcasecmp(ext, ".log"))
            return "Log file";
        if (!strcasecmp(ext, ".txt") || !strcasecmp(ext, ".md"))
            return "Text file";
        if (!strcasecmp(ext, ".oui"))
            return "OpenUI file";
        if (!strcasecmp(ext, ".c") || !strcasecmp(ext, ".h"))
            return "C source";
    }
    return i->mode & 0111 ? "Program" : "File";
}
static int order(const void *a, const void *b) {
    const struct item *x = &entries[*(const int *)a], *y = &entries[*(const int *)b];
    if (x->folder != y->folder)
        return y->folder - x->folder;
    int c = 0;
    if (sort_column == SIZE_COL)
        c = (x->size > y->size) - (x->size < y->size);
    if (sort_column == TYPE_COL)
        c = strcmp(type_of(x), type_of(y));
    if (!c)
        c = strcasecmp(x->name, y->name);
    if (!c)
        c = strcmp(x->name, y->name);
    return descending ? -c : c;
}
static void problem(const char *s) {
    snprintf(notice, sizeof notice, "%s", s);
    dialog = FAILURE;
    confirm = 0;
    menu = edit = 0;
}
static void report(int e) {
    switch (e) {
    case EACCES:
    case EPERM:
        problem("You don’t have permission to do that.");
        break;
    case EROFS:
        problem("This location is read-only. Choose Home or Temporary.");
        break;
    case ENOENT:
        problem("The file or folder is no longer available. Refresh and try again.");
        break;
    case ENOTDIR:
        problem("That path does not lead to a folder.");
        break;
    case ENOSPC:
        problem("There isn’t enough free space. Choose another location.");
        break;
    case ENOTEMPTY:
        problem("This folder contains items. Empty it before deleting it.");
        break;
    case ENAMETOOLONG:
        problem("Use up to 64 bytes per name and 255 bytes for the full path.");
        break;
    case EEXIST:
        problem("That name is already in use. Choose another name.");
        break;
    case EXDEV:
        problem("Moving between volumes is unavailable. Use Copy instead.");
        break;
    case ELOOP:
        problem("This link cannot be followed safely.");
        break;
    case EINVAL:
        problem("Choose a different name or destination.");
        break;
    case EIO:
        problem("The disk did not complete the operation. Check the disk and refresh.");
        break;
    default:
        problem(strerror(e));
    }
}
static void select_row(int n) {
    selected = n;
    preview_offset = 0;
    sample[0] = 0;
    struct item *i = current();
    if (!show_info || !i || !S_ISREG(i->mode))
        return;
    int fd = open(i->name, O_RDONLY | O_NOFOLLOW);
    struct stat st;
    long len = -1;
    if (fd >= 0) {
        if (!fstat(fd, &st) && S_ISREG(st.st_mode) && st.st_ino == i->ino)
            len = read(fd, sample, sizeof sample - 1);
        close(fd);
    }
    if (len < 0)
        strcpy(sample, "Cannot read this file.");
    else if (!len)
        strcpy(sample, "Empty file");
    else if (memchr(sample, 0, len))
        strcpy(sample, "No text preview available.");
    else
        sample[len] = 0;
}
static void rebuild(const char *name) {
    listed = 0;
    for (int i = 0; i < count; i++) {
        const char *s = entries[i].name;
        while (*s && strncasecmp(s, query, strlen(query)))
            s++;
        if (*s || !*query)
            view_index[listed++] = i;
    }
    if (listed)
        qsort(view_index, listed, sizeof(int), order);
    int n = -1;
    if (name)
        for (int i = 0; i < listed; i++)
            if (!strcmp(at_row(i)->name, name)) {
                n = i;
                break;
            }
    select_row(n);
}
static void storage(void) {
    struct statvfs v;
    capacity_known = !statvfs(".", &v) && v.f_blocks;
    if (capacity_known) {
        unsigned long long unit = v.f_frsize ? v.f_frsize : v.f_bsize;
        capacity = unit * v.f_blocks;
        remaining = unit * v.f_bavail;
    }
    for (int j = 0; j < 4; j++) {
        DIR *d = opendir(locations[j]);
        available[j] = d != NULL;
        if (!d)
            continue;
        if (j == 3) {
            available[j] = 0;
            struct dirent *e;
            while ((e = readdir(d)))
                if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) {
                    available[j] = 1;
                    break;
                }
        }
        closedir(d);
    }
}
static int reload(const char *name) {
    char saved[65];
    snprintf(saved, sizeof saved, "%s", name ? name : "");
    if (scan()) {
        report(errno);
        return 0;
    }
    int *p = realloc(view_index, (count + 1) * sizeof(int));
    if (!p) {
        listed = 0;
        selected = -1;
        report(ENOMEM);
        return 0;
    }
    view_index = p;
    storage();
    rebuild(saved);
    return 1;
}
struct visit {
    char path[256], name[65], filter[256];
    int offset;
};
static struct visit history[64];
static int pos, last;
static void navigate(const char *path, int delta) {
    int next = pos + delta;
    if (next < 0 || next > last)
        return;
    struct visit here = {0};
    strcpy(here.path, cwd);
    strcpy(here.filter, query);
    here.offset = first;
    if (current())
        strcpy(here.name, current()->name);
    if (chdir(delta ? history[next].path : path)) {
        report(errno);
        return;
    }
    strcpy(query, delta ? history[next].filter : "");
    if (!reload(delta ? history[next].name : NULL)) {
        strcpy(query, here.filter);
        if (chdir(here.path) || !reload(here.name)) {
            listed = 0;
            selected = -1;
        }
        return;
    }
    history[pos] = here;
    if (delta)
        pos = next;
    else if (strcmp(here.path, cwd)) {
        if (pos == 63) {
            memmove(history, history + 1, 63 * sizeof here);
            pos--;
        }
        last = ++pos;
    }
    first = delta ? history[pos].offset : 0;
}
static void sort_by(int col) {
    const char *name = current() ? current()->name : NULL;
    descending = sort_column == col ? !descending : 0;
    sort_column = col;
    first = 0;
    rebuild(name);
}
static int can(int cmd) {
    switch (cmd) {
    case CUT:
    case COPY:
    case RENAME_ITEM:
    case DELETE_ITEM:
    case PROPERTIES:
    case OPEN:
        return current() != NULL;
    case PASTE:
        return clip_path[0] != 0;
    case BACK:
        return pos > 0;
    case FORWARD:
        return pos < last;
    case UP:
        return strcmp(cwd, "/") != 0;
    case HOME_DIR:
    case ROOT_DIR:
    case TEMP_DIR:
    case DATA_DIR:
        return available[cmd - HOME_DIR];
    default:
        return 1;
    }
}
