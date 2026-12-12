/* Local, single-ELF packages. Installation grants ordinary session access. */
#include <dirent.h>
#include <string.h>
#include "copy.h"

static int valid(const char *name) {
    size_t n = strlen(name);
    return n && n <= 40 && name[0] != '.' && strspn(name,
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-") == n;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "list")) {
        DIR *dir = opendir("/home/bin");
        if (!dir && errno == ENOENT) return 0;
        if (!dir) goto error;
        struct dirent *entry;
        while ((entry = readdir(dir))) {
            if (!valid(entry->d_name)) continue;
            char path[256];
            snprintf(path, sizeof path, "/home/bin/%s", entry->d_name);
            struct stat st;
            if (stat(path, &st) == 0 && S_ISREG(st.st_mode) && (st.st_mode & 0111))
                puts(entry->d_name);
        }
        return closedir(dir) != 0;
    }
    int install = argc == 4 && !strcmp(argv[1], "install");
    if ((!install && !(argc == 3 && !strcmp(argv[1], "remove"))) || !valid(argv[argc-1])) {
        fputs("pkg install FILE NAME | pkg list | pkg remove NAME\n", stderr);
        return 2;
    }
    char path[72];
    snprintf(path, sizeof path, "/home/bin/%s", argv[argc-1]);
    if (install) {
        if (mkdir("/home/bin", 0755) && errno != EEXIST) goto error;
        if (copy_file(argv[2], path, 1)) goto error;
    } else if (unlink(path)) goto error;
    return 0;
error:
    perror("pkg");
    return 1;
}
