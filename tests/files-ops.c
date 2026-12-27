/* Exercise the Compact action handlers on disposable host files. */
#define _GNU_SOURCE
#include <assert.h>
#include <ftw.h>
#include <sys/resource.h>
#include <signal.h>
#define FILES_HOST_TEST
#define main files_main
#include "../userspace/files.c"
#undef main

static void choose(const char *name) {
    assert(reload(name));
    assert(current() && !strcmp(current()->name, name));
}
static void run(int cmd, int expected) {
    dialog = 0;
    file_action(cmd);
    if (dialog != expected)
        fprintf(stderr, "action %d returned %d: %s\n", cmd, dialog, notice);
    assert(dialog == expected);
    if (dialog)
        assert(!confirm);
}
static void write_text(const char *path, const char *s) {
    FILE *f = fopen(path, "w");
    assert(f && fputs(s, f) >= 0 && !fclose(f));
}
static void expect_text(const char *path, const char *s) {
    FILE *f = fopen(path, "r");
    char buf[100] = {0};
    assert(f && fread(buf, 1, sizeof buf, f) == strlen(s) && !strcmp(buf, s) && !fclose(f));
}
static void enter(const char *dir) { assert(!chdir(dir) && reload(NULL)); }
static int cleanup(const char *path, const struct stat *st, int type, struct FTW *ctx) {
    (void)st;
    (void)type;
    (void)ctx;
    return remove(path);
}
int main(void) {
    char root[] = "/tmp/kui-files-XXXXXX";
    assert(mkdtemp(root));
    enter(root);
    strcpy(field, "../oops");
    run(NEW_FILE, FAILURE);
    strcpy(field, "out");
    run(MKDIR, NONE);
    run(MKDIR, FAILURE);
    strcpy(field, "a");
    run(NEW_FILE, NONE);
    write_text("a", "source");
    run(NEW_FILE, FAILURE);
    choose("a");
    run(COPY, NONE);
    run(PASTE, FAILURE);
    expect_text("a", "source");
    enter("out");
    run(PASTE, NONE);
    expect_text("a", "source");
    write_text("a", "existing");
    run(PASTE, REPLACE);
    expect_text("a", "existing");
    write_text("a", "changed while asking");
    run(REPLACE, FAILURE);
    expect_text("a", "changed while asking");
    /* Let open succeed and force a real short write followed by EFBIG.
     * A predictable staging-name collision must survive the cleanup. */
    char collision[16];
    snprintf(collision, sizeof collision, ".k%04x", (unsigned)getpid() & 65535);
    write_text(collision, "keep");
    struct rlimit saved, limit;
    assert(!getrlimit(RLIMIT_FSIZE, &saved));
    limit = saved;
    limit.rlim_cur = 2;
    void (*handler)(int) = signal(SIGXFSZ, SIG_IGN);
    assert(handler != SIG_ERR && !setrlimit(RLIMIT_FSIZE, &limit));
    run(PASTE, REPLACE);
    run(REPLACE, FAILURE);
    assert(!setrlimit(RLIMIT_FSIZE, &saved) && signal(SIGXFSZ, handler) != SIG_ERR);
    assert(!scan() && count == 2);
    expect_text("a", "changed while asking");
    expect_text("../a", "source");
    expect_text(collision, "keep");
    assert(!unlink(collision));
    run(PASTE, REPLACE);
    run(REPLACE, NONE);
    expect_text("a", "source");
    strcpy(field, "b");
    run(RENAME_ITEM, NONE);
    write_text("a", "old");
    choose("b");
    strcpy(field, "a");
    run(RENAME_ITEM, REPLACE);
    expect_text("a", "old");
    run(REPLACE, NONE);
    assert(access("b", F_OK));
    expect_text("a", "source");
    run(DELETE_ITEM, NONE);
    assert(!count);
    enter(root);
    choose("a");
    run(CUT, NONE);
    assert(!rename("a", "gone"));
    write_text("a", "different");
    enter("out");
    run(PASTE, FAILURE);
    assert(access("a", F_OK));
    enter(root);
    choose("a");
    run(CUT, NONE);
    enter("out");
    run(PASTE, NONE);
    expect_text("a", "different");
    assert(!clip_path[0] && access("../a", F_OK));
    enter(root);
    choose("out");
    run(DELETE_ITEM, FAILURE);
    run(COPY, NONE);
    enter("out");
    run(PASTE, FAILURE);
    assert(!mkdir("nested", 0700));
    enter("nested");
    run(PASTE, FAILURE);
    enter(root);
    assert(!mkdir("other", 0700));
    assert(!symlink("../gone", "out/link"));
    choose("out");
    run(COPY, NONE);
    enter("other");
    run(PASTE, FAILURE);
    assert(!scan() && !count);
    expect_text("../gone", "source");
    enter(root);
    assert(!unlink("out/link"));
    write_text("out/nested/z", "nested");
    choose("out");
    run(COPY, NONE);
    enter("other");
    run(PASTE, NONE);
    expect_text("out/nested/z", "nested");
    run(PASTE, REPLACE);
    run(REPLACE, FAILURE);
    expect_text("out/a", "different");
    enter(root);
    choose("out");
    run(CUT, NONE);
    assert(!mkdir("third", 0700));
    enter("third");
    run(PASTE, NONE);
    assert(access("../out", F_OK));
    expect_text("out/nested/z", "nested");
    enter(root);
    char other[] = "/dev/shm/kui-files-XXXXXX";
    if (mkdtemp(other)) {
        struct statvfs a, b;
        assert(!statvfs(root, &a) && !statvfs(other, &b));
        if (a.f_fsid != b.f_fsid) {
            choose("gone");
            run(CUT, NONE);
            enter(other);
            write_text("gone", "old");
            run(PASTE, OTHER_VOLUME);
            run(OTHER_VOLUME, REPLACE);
            expect_text("gone", "old");
            run(REPLACE, NONE);
            expect_text("gone", "source");
            enter(root);
            expect_text("gone", "source");
        }
        assert(!nftw(other, cleanup, 8, FTW_DEPTH | FTW_PHYS));
    }
    free(entries);
    free(view_index);
    assert(!chdir("/") && !nftw(root, cleanup, 8, FTW_DEPTH | FTW_PHYS));
    puts("Files operations passed");
}
