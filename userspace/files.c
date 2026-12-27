/* Directory browser running entirely on ordinary file descriptors and a TTY. */
#include <dirent.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <termios.h>
#include "copy.h"

struct item {
    char name[65];
    int folder;
    long size;
    mode_t mode;
    ino_t ino;
    time_t modified;
};
static struct item *entries;
static int count, selected, rows = 19, cols = 38;
static char cwd[256], message[128];

static int by_size;
static int compare(const void *a, const void *b) {
    const struct item *x = a, *y = b;
    if (x->folder != y->folder)
        return y->folder - x->folder;
    if (by_size && x->size != y->size)
        return x->size > y->size ? -1 : 1;
    return strcmp(x->name, y->name);
}

static int scan(void) {
    DIR *dir = opendir(".");
    if (!dir)
        return -1;
    struct item *list = NULL;
    int n = 0, cap = 0;
    for (;;) {
        errno = 0;
        struct dirent *d = readdir(dir);
        if (!d)
            break;
        if (!strcmp(d->d_name, ".") || !strcmp(d->d_name, ".."))
            continue;
        if (strlen(d->d_name) > 64) {
            errno = ENAMETOOLONG;
            break;
        }
        if (n == cap) {
            cap = cap ? cap * 2 : 32;
            struct item *p = realloc(list, cap * sizeof *list);
            if (!p) {
                errno = ENOMEM;
                break;
            }
            list = p;
        }
        struct item *i = &list[n++];
        strcpy(i->name, d->d_name);
        struct stat st;
        if (lstat(i->name, &st))
            break;
        i->mode = st.st_mode;
        i->ino = st.st_ino;
        i->modified = st.st_mtime;
        i->folder = S_ISDIR(i->mode);
        i->size = st.st_size;
    }
    int error = errno;
    closedir(dir);
    if (error) {
        free(list);
        errno = error;
        return -1;
    }
    free(entries);
    entries = list;
    count = n;
    if (count)
        qsort(entries, count, sizeof *entries, compare);
    if (selected >= count)
        selected = count ? count - 1 : 0;
    return getcwd(cwd, sizeof cwd) ? 0 : -1;
}

#include "files-window.h"

static int key(void) {
    if (graphical)
        return event(BROWSER);
    unsigned char c;
    return read(0, &c, 1) == 1 ? c : -1;
}

static void at(int line) { printf("\033[%d;1H\033[K", line); }

static void render(void) {
    if (graphical) {
        browser();
        return;
    }
    struct winsize ws;
    if (!ioctl(1, TIOCGWINSZ, &ws) && ws.ws_row >= 6 && ws.ws_col >= 22) {
        rows = ws.ws_row;
        cols = ws.ws_col;
    }
    at(1);
    printf("\033[1;32m Files \033[0m%.*s", cols - 8, cwd);
    int visible = rows - 4;
    int first = selected / visible * visible;
    for (int n = 0; n < visible; n++) {
        at(2 + n);
        if (first + n >= count) {
            if (!n)
                fputs("  Empty directory", stdout);
            continue;
        }
        struct item *i = &entries[first + n];
        if (first + n == selected)
            fputs("\033[7m", stdout);
        printf(" %c %-*.*s", i->folder ? '/' : ' ', cols - 13, cols - 13, i->name);
        if (!i->folder && i->size >= 0)
            printf("%8ld", i->size);
        fputs("\033[0m", stdout);
    }
    at(rows - 2);
    printf("\033[36m %d/%d  %.*s\033[0m", count ? selected + 1 : 0, count, cols - 12, message);
    at(rows - 1);
    printf(" Enter open  / find  i info  s sort  q");
    at(rows);
    printf(" m mkdir  c copy  r rename  d delete");
    fflush(stdout);
}

static int prompt(const char *title, char *buf) {
    int n = 0;
    for (;;) {
        buf[n] = 0;
        int c;
        if (graphical) {
            prompt_line(title, buf);
            if (!publish())
                return 0;
            c = event(PROMPT);
        } else {
            at(rows);
            printf("%s %s_", title, buf);
            fflush(stdout);
            c = key();
        }
        if (c == 27 || c == 3 || c < 0)
            return 0;
        if (c == '\r' || c == '\n')
            return n > 0;
        if ((c == 127 || c == 8) && n)
            n--;
        if (c >= 32 && c < 127 && n < 255)
            buf[n++] = c;
    }
}

static int preview(const char *file) {
    int fd = open(file, O_RDONLY);
    if (fd < 0)
        return -1;
    unsigned char text[2049];
    long n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n < 0)
        return -1;
    if (graphical) {
        text[n] = 0;
        show_preview(file, text, n);
        return 0;
    }
    fputs("\033[2J\033[H", stdout);
    int line = 1, col = 0;
    for (int j = 0; j < n && line < rows; j++) {
        if (text[j] == '\n' || col >= cols - 1) {
            at(++line);
            col = 0;
            if (text[j] == '\n' || line >= rows)
                continue;
        }
        putchar(text[j] >= 32 && text[j] < 127 ? text[j] : '.');
        col++;
    }
    at(rows);
    fputs(" Preview   Any key returns", stdout);
    fflush(stdout);
    key();
    return 0;
}

int main(int argc, char **argv) {
    graphical = argc > 1 && !strcmp(argv[1], "-g");
    if (graphical) {
        if (load_font())
            return 1;
        argv++;
        argc--;
    }
    if (chdir(argc > 1 ? argv[1] : "/home") || scan()) {
        perror("files");
        return 1;
    }
    if (graphical) {
        if (!resize_canvas(488, 268))
            return 1;
        classic_browser();
        if (!publish())
            return 1;
        kui_window_input startup;
        // The compositor reports the theme and dimensions after its first paint.
        int32_t size[2] = {0};
        do {
            usleep(12000);
            if (kui_viewport(0, size) || kui_poll_window(0, &startup))
                return 1;
        } while (!size[0]);
        if (startup.flags & KUI_TEAL)
            return files_desktop();
    }
    struct termios orig, raw;
    if (!graphical && tcgetattr(0, &orig)) {
        for (int i = 0; i < count; i++)
            printf("%s%s\n", entries[i].name, entries[i].folder ? "/" : "");
        return 0;
    }
    if (!graphical) {
        raw = orig;
        cfmakeraw(&raw);
        if (tcsetattr(0, TCSANOW, &raw))
            return 1;
        fputs("\033[?1049h\033[?7l\033[?25l\033[2J", stdout);
    }
    for (;;) {
        render();
        int k = key(), error = 0;
        message[0] = 0;

        if (k == 0x101)
            k = 'k';
        if (k == 0x102)
            k = 'j';
        if (graphical && k == 27)
            break;
        if (k == 27 && key() == '[') {
            int c = key();
            k = c == 'A' ? 'k' : c == 'B' ? 'j' : c == 'C' ? 13 : c == 'D' ? 127 : 0;
        }
        if (k < 0 || k == 'q' || k == 3 || k == 4)
            break;
        if (k == 'k' && selected) {
            selected--;
            continue;
        }
        if (k == 'j' && selected + 1 < count) {
            selected++;
            continue;
        }
        char arg[256];
        struct item *i = count ? &entries[selected] : NULL;
        if (k == 's') {
            by_size = !by_size;
            selected = 0;
            strcpy(message, by_size ? "By size" : "By name");
        } else if (k == '/' && count && prompt("Find", arg)) {
            int found = 0;
            for (int n = 1; n <= count; n++) {
                int j = (selected + n) % count;
                if (strstr(entries[j].name, arg)) {
                    selected = j;
                    found = 1;
                    break;
                }
            }
            if (!found)
                strcpy(message, "No match");
        } else if (k == 'i' && count) {
            struct stat st;
            if (!(error = lstat(i->name, &st)))
                snprintf(message, sizeof message, "%04o uid %u gid %u",
                         (unsigned)(st.st_mode & 07777), st.st_uid, st.st_gid);
        } else if (k == 127 || k == 8) {
            error = chdir("..");
            selected = 0;
        } else if (k == 'm' && prompt("New folder", arg))
            error = mkdir(arg, 0755);
        else if (count) {
            if (k == 13 || k == 10) {
                error = i->folder ? chdir(i->name) : preview(i->name);
                if (i->folder && !error)
                    selected = 0;
            } else if (k == 'r' && prompt("Rename to", arg)) {
                struct stat st;
                if (!stat(arg, &st)) {
                    errno = EEXIST;
                    error = -1;
                } else
                    error = rename(i->name, arg);
            } else if (k == 'c' && !i->folder && prompt("Copy to", arg)) {
                struct stat st;
                if (!stat(arg, &st)) {
                    errno = EEXIST;
                    error = -1;
                } else
                    error = copy_file(i->name, arg, 0);
            } else if (k == 'd' && prompt("Type yes to delete", arg) && !strcmp(arg, "yes"))
                error = i->folder ? rmdir(i->name) : unlink(i->name);
        }
        if (error) {

            snprintf(message, sizeof message, "%s", strerror(errno));
        }
        if (scan())
            break;
    }
    if (graphical) {
        kui_close(0);
        return closed;
    }
    fputs("\033[0m\033[?7h\033[?25h\033[?1049l", stdout);
    fflush(stdout);
    return tcsetattr(0, TCSANOW, &orig) != 0;
}
