/* A pending confirmation owns both names and their identities. It never
 * reads the current selection or editor to decide what to overwrite. */
#include <sys/syscall.h>
struct transfer {
    char from[256], to[256];
    struct stat source, target, parent;
    int copy, paste;
};
static struct transfer pending;
static int waiting;

static int join_name(char out[256], const char *dir, const char *name) {
    if (!*name || !strcmp(name, ".") || !strcmp(name, "..") || strchr(name, '/'))
        return EINVAL;
    for (const unsigned char *p = (const unsigned char *)name; *p; p++)
        if (*p < 32 || *p == 127)
            return EINVAL;
    if (strlen(name) > 64 ||
        snprintf(out, 256, "%s%s%s", dir, strcmp(dir, "/") ? "/" : "", name) >= 256)
        return ENAMETOOLONG;
    return 0;
}
static int same_node(const struct stat *a, const struct stat *b) {
    return a->st_dev == b->st_dev && a->st_ino == b->st_ino &&
           (a->st_mode & S_IFMT) == (b->st_mode & S_IFMT);
}
static int unchanged(const struct stat *a, const struct stat *b) {
    return same_node(a, b) && a->st_size == b->st_size && a->st_mtim.tv_sec == b->st_mtim.tv_sec &&
           a->st_mtim.tv_nsec == b->st_mtim.tv_nsec && a->st_ctim.tv_sec == b->st_ctim.tv_sec &&
           a->st_ctim.tv_nsec == b->st_ctim.tv_nsec;
}
/* Paths here come from getcwd plus single, validated components. Check
 * ancestors too, including aliases of a source directory under a bind. */
static int check_parents(const char *path, const struct stat *avoid) {
    char prefix[256];
    strcpy(prefix, path);
    for (char *p = prefix + 1; (p = strchr(p, '/')); p++) {
        *p = 0;
        struct stat st;
        if (lstat(prefix, &st))
            return errno;
        if (S_ISLNK(st.st_mode))
            return ELOOP;
        if (avoid && same_node(&st, avoid))
            return EINVAL;
        *p = '/';
    }
    return 0;
}
static int recheck(const char *path, const struct stat *expected) {
    struct stat st;
    int e = check_parents(path, NULL);
    if (e)
        return e;
    if (lstat(path, &st))
        return errno;
    return unchanged(&st, expected) ? 0 : ESTALE;
}
static int selected_path(char path[256], struct stat *st) {
    struct item *i = current();
    if (!i)
        return ENOENT;
    int e = join_name(path, cwd, i->name);
    if (!e)
        e = check_parents(path, NULL);
    if (e)
        return e;
    if (lstat(path, st))
        return errno;
    return st->st_ino == i->ino && st->st_mode == i->mode && st->st_size == i->size &&
                   st->st_mtime == i->modified
               ? 0
               : ESTALE;
}

/* Only clean up entries we created. Never recurse through unknown names
 * found in the staging folder after an error. */
struct staged {
    struct staged *prev;
    struct stat id;
    char path[256];
};
static int stream_copy(int in, int out, off_t size) {
    unsigned char buf[16384];
    for (;;) {
        ssize_t n = read(in, buf, sizeof buf);
        if (n < 0)
            return errno;
        if (n > size)
            return ESTALE;
        if (!n)
            return size ? ESTALE : 0;
        size -= n;
        for (ssize_t pos = 0; pos < n;) {
            ssize_t w = write(out, buf + pos, n - pos);
            if (w <= 0)
                return w < 0 ? errno : EIO;
            pos += w;
        }
    }
}
static int stage_item(const char *src, const char *dst, const struct stat *expected,
                      struct staged **created) {
    struct stat st;
    int e = check_parents(src, NULL);
    if (!e)
        e = check_parents(dst, NULL);
    if (e)
        return e;
    if (lstat(src, &st))
        return errno;
    if (expected && !unchanged(&st, expected))
        return ESTALE;
    int dir = S_ISDIR(st.st_mode);
    if (!dir && !S_ISREG(st.st_mode))
        return S_ISLNK(st.st_mode) ? ELOOP : ENOTSUP;
    int in = open(src, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | (dir ? O_DIRECTORY : 0));
    if (in < 0)
        return errno;
    struct stat opened;
    if (fstat(in, &opened))
        e = errno;
    else if (!unchanged(&st, &opened))
        e = ESTALE;
    struct staged *entry = NULL;
    if (!e && !(entry = malloc(sizeof *entry)))
        e = ENOMEM;
    int out = -1;
    if (!e) {
        if (dir) {
            if (mkdir(dst, 0700) || lstat(dst, &entry->id))
                e = errno;
        } else {
            out = open(dst, O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW, 0600 | (st.st_mode & 0100));
            if (out < 0 || fstat(out, &entry->id))
                e = errno;
        }
    }
    if (!e) {
        strcpy(entry->path, dst);
        entry->prev = *created;
        *created = entry;
        if (!dir) {
            e = stream_copy(in, out, st.st_size);
            if (!e && (fsync(out) || fstat(out, &entry->id)))
                e = errno;
        } else {
            DIR *d = fdopendir(in);
            if (!d)
                e = errno;
            else {
                in = -1;
                while (!e) {
                    errno = 0;
                    struct dirent *child = readdir(d);
                    if (!child) {
                        e = errno;
                        break;
                    }
                    if (!strcmp(child->d_name, ".") || !strcmp(child->d_name, ".."))
                        continue;
                    char from[256], to[256];
                    e = join_name(from, src, child->d_name);
                    if (!e)
                        e = join_name(to, dst, child->d_name);
                    if (!e)
                        e = stage_item(from, to, NULL, created);
                }
                if (!e) {
                    struct stat finished;
                    if (lstat(dst, &finished))
                        e = errno;
                    else if (!same_node(&finished, &entry->id))
                        e = ESTALE;
                    else
                        entry->id = finished;
                }
                if (closedir(d) && !e)
                    e = errno;
            }
        }
    } else
        free(entry);
    if (out >= 0 && close(out) && !e)
        e = errno;
    if (in >= 0 && close(in) && !e)
        e = errno;
    return e ? e : recheck(src, &st);
}
static int publish_transfer(struct transfer *t, int replace) {
    char tmp[256];
    const char *source = t->from;
    struct staged *created = NULL;
    int e = 0;
    if (t->copy) {
        for (unsigned n = 0; n < 128; n++) {
            char leaf[16];
            snprintf(leaf, sizeof leaf, ".k%04x", ((unsigned)getpid() + n) & 65535);
            e = join_name(tmp, cwd, leaf);
            if (e)
                break;
            if (!strcmp(tmp, t->to)) {
                e = EEXIST;
                continue;
            }
            e = stage_item(t->from, tmp, &t->source, &created);
            if (e != EEXIST || created)
                break;
        }
        source = tmp;
    }
    struct stat parent;
    if (!e)
        e = recheck(t->from, &t->source);
    if (!e && lstat(cwd, &parent))
        e = errno;
    if (!e && !same_node(&t->parent, &parent))
        e = ESTALE;
    if (!e)
        e = check_parents(t->to, &t->source);
    for (struct staged *p = created; !e && p; p = p->prev) {
        e = recheck(p->path, &p->id);
    }
    if (!e && replace)
        e = recheck(t->to, &t->target);
#ifdef FILES_HOST_TEST
    // Linux host fixtures use renameat2. The kernel suite separately tests
    // kui's identity guards, including substitutions at publication time.
    if (!e && syscall(SYS_renameat2, AT_FDCWD, source, AT_FDCWD, t->to, replace ? 0 : 1))
        e = errno;
#else
    if (!e) {
        ino_t src = t->source.st_ino;
        if (t->copy) {
            struct staged *root = created;
            while (root->prev)
                root = root->prev;
            src = root->id.st_ino;
        }
        if (syscall(0x4b09, source, t->to, src, replace ? t->target.st_ino : 0))
            e = errno;
    }
#endif
    while (created) {
        struct staged *p = created;
        created = p->prev;
        struct stat st;
        if (e && !check_parents(p->path, NULL) && !lstat(p->path, &st) && same_node(&st, &p->id)) {
            if (S_ISDIR(st.st_mode))
                rmdir(p->path);
            else
                unlink(p->path);
        }
        free(p);
    }
    return e;
}
static void action_error(int e) {
    if (e == ESTALE)
        problem("An item changed. Refresh and select it again.");
    else if (e == ENOTSUP)
        problem("Only regular files and folders can be copied.");
    else
        report(e);
}
static void file_action(int cmd) {
    struct transfer *t = &pending;
    int replace = cmd == REPLACE;
    int resume = replace || cmd == OTHER_VOLUME;
    int allowed = waiting;
    waiting = 0;
    int e = 0;
    if (resume) {
        if (allowed != cmd)
            return action_error(ESTALE);
        if (cmd == OTHER_VOLUME)
            t->copy = 1;
    } else {
        memset(t, 0, sizeof *t);
        if (cmd == MKDIR || cmd == NEW_FILE) {
            e = join_name(t->to, cwd, field);
            if (!e)
                e = check_parents(t->to, NULL);
            if (e)
                return action_error(e);
            if (cmd == MKDIR) {
                if (mkdir(t->to, 0755))
                    return report(errno);
            } else {
                int fd = open(t->to, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0644);
                if (fd < 0)
                    return report(errno);
                if (fsync(fd))
                    e = errno;
                if (close(fd) && !e)
                    e = errno;
                if (e)
                    return report(e);
            }
            query[0] = 0;
            snprintf(message, sizeof message, "Created %.64s", field);
            reload(field);
            return;
        }
        if (cmd == PASTE) {
            if (!*clip_path)
                return;
            strcpy(t->from, clip_path);
            t->source = original;
            t->paste = 1;
            t->copy = !cutting;
            e = join_name(t->to, cwd, strrchr(t->from, '/') + 1);
        } else {
            e = selected_path(t->from, &t->source);
            if (e)
                return action_error(e);
            if (cmd == CUT || cmd == COPY) {
                if (cmd == COPY && !S_ISREG(t->source.st_mode) && !S_ISDIR(t->source.st_mode))
                    return action_error(ENOTSUP);
                cutting = cmd == CUT;
                original = t->source;
                strcpy(clip_path, t->from);
                snprintf(message, sizeof message, "Ready to %s %.64s", cutting ? "move" : "copy",
                         current()->name);
                return;
            }
            if (cmd == DELETE_ITEM) {
                if (current()->folder ? rmdir(t->from) : unlink(t->from))
                    return report(errno);
                if (!strcmp(clip_path, t->from))
                    clip_path[0] = 0;
                snprintf(message, sizeof message, "Deleted %.64s", current()->name);
                reload(NULL);
                return;
            }
            if (cmd != RENAME_ITEM)
                return;
            e = join_name(t->to, cwd, field);
        }
        if (e)
            return action_error(e);
        if (lstat(cwd, &t->parent))
            return report(errno);
    }
    const char *name = strrchr(t->to, '/') + 1;
    char dest[256];
    struct stat parent;
    e = recheck(t->from, &t->source);
    if (!e)
        e = join_name(dest, cwd, name);
    if (!e && strcmp(dest, t->to))
        e = ESTALE;
    if (!e)
        e = check_parents(t->to, &t->source);
    if (e)
        return action_error(e);
    if (lstat(cwd, &parent))
        return report(errno);
    if (!same_node(&parent, &t->parent))
        return action_error(ESTALE);
    if (t->paste && !t->copy) {
        struct statvfs a, b;
        /* A move acts on the directory entry, even for a dangling link. */
        char from_dir[256];
        strcpy(from_dir, t->from);
        char *slash = strrchr(from_dir, '/');
        if (slash == from_dir)
            slash++;
        *slash = 0;
        if (statvfs(cwd, &b))
            return report(errno == ENODEV ? EROFS : errno);
        int unknown = statvfs(from_dir, &a);
        if (unknown && errno != ENODEV)
            return report(errno);
        if (unknown || a.f_fsid != b.f_fsid) {
            snprintf(notice, sizeof notice,
                     "%.64s is on another volume. Copy it here and leave the original in place?",
                     name);
            dialog = waiting = OTHER_VOLUME;
            confirm = 0;
            return;
        }
    }
    if (!replace) {
        if (!lstat(t->to, &t->target)) {
            if (same_node(&t->source, &t->target))
                return problem("Choose a different name or folder.");
            if (S_ISDIR(t->source.st_mode) != S_ISDIR(t->target.st_mode))
                return problem("A file and a folder cannot replace each other.");
            snprintf(notice, sizeof notice,
                     "Replace the existing %s “%.64s”? This cannot be undone.",
                     S_ISDIR(t->target.st_mode) ? "folder" : "file", name);
            dialog = waiting = REPLACE;
            confirm = 0;
            return;
        }
        if (errno != ENOENT)
            return report(errno);
    }
    e = publish_transfer(t, replace);
    if (e)
        return action_error(e);
    if ((t->paste && cutting) || (!strcmp(clip_path, t->from) && !t->copy))
        clip_path[0] = 0;
    snprintf(message, sizeof message, "%s %.64s",
             t->copy    ? "Copied"
             : t->paste ? "Moved"
                        : "Renamed",
             name);
    query[0] = 0;
    reload(name);
}
