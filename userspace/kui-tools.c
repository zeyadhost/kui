/* Small multi-call binary for kui-specific Unix commands. */
#include <errno.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/statvfs.h>
#include <sys/sysinfo.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static const char *base(const char *path)
{
    const char *slash = strrchr(path, '/');
    return slash ? slash + 1 : path;
}

static void human(char out[16], unsigned long long bytes)
{
    static const char units[] = {'B', 'K', 'M', 'G', 'T'};
    unsigned int unit = 0;
    unsigned long long scaled = bytes;
    while (scaled >= 1024 && unit + 1 < sizeof(units)) {
        scaled = (scaled + 512) / 1024;
        unit++;
    }
    snprintf(out, 16, "%llu%c", scaled, units[unit]);
}

static unsigned long long bytes(const struct statvfs *vfs, unsigned long long blocks)
{
    return blocks * (vfs->f_frsize ? vfs->f_frsize : vfs->f_bsize);
}

static unsigned long long whole_units(unsigned long long value, unsigned long long scale)
{
    return value / scale + (value % scale != 0);
}

static int df_usage(const char *arg)
{
    if (arg)
        fprintf(stderr, "df: unsupported option '%s'\n", arg);
    fputs("usage: df [-hkmb] [PATH...]\n", stderr);
    return 2;
}

static int df_main(int argc, char **argv)
{
    if (argc == 2 && !strcmp(argv[1], "--help")) {
        puts("usage: df [-hkmb] [PATH...]");
        puts("Report /home and /tmp byte-capacity usage.");
        return 0;
    }
    unsigned long long scale = 1024;
    int use_human = 0;
    int first = 1;
    for (; first < argc; first++) {
        const char *arg = argv[first];
        if (arg[0] != '-' || arg[1] == '\0')
            break;
        if (!strcmp(arg, "-h")) {
            use_human = 1;
        } else if (!strcmp(arg, "-k")) {
            use_human = 0;
            scale = 1024;
        } else if (!strcmp(arg, "-m")) {
            use_human = 0;
            scale = 1024 * 1024;
        } else if (!strcmp(arg, "-b")) {
            use_human = 0;
            scale = 1;
        } else {
            return df_usage(arg);
        }
    }

    static const char *const standard[] = {"/home", "/tmp"};
    int count = first < argc ? argc - first : 2;

    if (use_human)
        puts("Filesystem  Size  Used Avail Mount");
    else if (scale == 1)
        puts("Filesystem    Bytes  Used Avail Mount");
    else if (scale == 1024 * 1024)
        puts("Filesystem 1M-blocks Used Avail Mount");
    else
        puts("Filesystem 1K-blocks Used Avail Mount");

    int failed = 0;
    for (int i = 0; i < count; i++) {
        const char *path = first < argc ? argv[first + i] : standard[i];
        struct statvfs vfs;
        if (statvfs(path, &vfs) != 0) {
            if (errno == ENODEV)
                fprintf(stderr, "df: %s: no free-space accounting\n", path);
            else
                fprintf(stderr, "df: %s: %s\n", path, strerror(errno));
            failed = 1;
            continue;
        }
        unsigned long long total = bytes(&vfs, vfs.f_blocks);
        unsigned long long available = bytes(&vfs, vfs.f_bavail);
        unsigned long long used = total > available ? total - available : 0;
        int tmp = vfs.f_fsid == 2;
        const char *name = tmp ? "kui-tmp" : "kui-home";
        const char *mount = tmp ? "/tmp" : "/home";
        if (use_human) {
            char total_text[16], used_text[16], available_text[16];
            human(total_text, total);
            human(used_text, used);
            human(available_text, available);
            printf("%-8s %5s %5s %5s %s\n", name, total_text, used_text, available_text, mount);
        } else {
            printf("%-8s %9llu %5llu %5llu %s\n", name,
                   whole_units(total, scale), whole_units(used, scale),
                   available / scale, mount);
        }
    }
    return failed;
}

static int memory_usage(const char *name, const char *arg)
{
    fprintf(stderr, "%s: unsupported option '%s'\nusage: %s [-hkmb]\n", name, arg, name);
    return 2;
}

static int free_main(int argc, char **argv)
{
    if (argc == 2 && !strcmp(argv[1], "--help")) {
        puts("usage: free [-hkmb]");
        puts("Report usable physical RAM and the zero swap row.");
        return 0;
    }
    unsigned long long scale = 1024;
    int use_human = 0;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "-h")) {
            use_human = 1;
        } else if (!strcmp(argv[i], "-k")) {
            use_human = 0;
            scale = 1024;
        } else if (!strcmp(argv[i], "-m")) {
            use_human = 0;
            scale = 1024 * 1024;
        } else if (!strcmp(argv[i], "-b")) {
            use_human = 0;
            scale = 1;
        } else {
            return memory_usage("free", argv[i]);
        }
    }
    struct sysinfo info;
    if (sysinfo(&info) != 0) {
        fprintf(stderr, "free: %s\n", strerror(errno));
        return 1;
    }
    unsigned long long total = info.totalram;
    unsigned long long available = info.freeram;
    unsigned long long used = total > available ? total - available : 0;
    puts("       total      used      free");
    if (use_human) {
        char total_text[16], used_text[16], available_text[16];
        human(total_text, total);
        human(used_text, used);
        human(available_text, available);
        printf("Mem:  %7s %7s %7s\n", total_text, used_text, available_text);
        printf("Swap: %7s %7s %7s\n", "0B", "0B", "0B");
    } else {
        printf("Mem:  %9llu %9llu %9llu\n", total / scale, used / scale,
               available / scale);
        printf("Swap: %9llu %9llu %9llu\n", 0ULL, 0ULL, 0ULL);
    }
    return 0;
}

static int uptime_main(int argc, char **argv)
{
    if (argc == 2 && !strcmp(argv[1], "--help")) {
        puts("usage: uptime");
        puts("Print time since boot and the live Linux task count.");
        return 0;
    }
    if (argc != 1) {
        fprintf(stderr, "uptime: unsupported operand '%s'\nusage: uptime\n", argv[1]);
        return 2;
    }
    struct sysinfo info;
    if (sysinfo(&info) != 0) {
        fprintf(stderr, "uptime: %s\n", strerror(errno));
        return 1;
    }
    unsigned long seconds = info.uptime;
    unsigned long minutes = seconds / 60;
    unsigned long hours = minutes / 60;
    unsigned long days = hours / 24;
    printf("up ");
    if (days)
        printf("%lu day%s, ", days, days == 1 ? "" : "s");
    printf("%lu:%02lu, %u processes\n", hours % 24, minutes % 60, info.procs);
    return 0;
}

static int digit(unsigned char c)
{
    return c >= '0' && c <= '9';
}

static int parse_duration_ms(const char *text, unsigned long long *result)
{
    const unsigned char *p = (const unsigned char *)text;
    unsigned long long whole = 0;
    unsigned long long fraction = 0;
    unsigned long long scale = 100;
    int digits = 0;
    while (digit(*p)) {
        if (whole > (ULLONG_MAX - (*p - '0')) / 10)
            return 0;
        whole = whole * 10 + (*p - '0');
        p++;
        digits++;
    }
    if (*p == '.') {
        p++;
        while (digit(*p)) {
            if (scale) {
                fraction += (*p - '0') * scale;
                scale /= 10;
            }
            p++;
            digits++;
        }
    }
    if (!digits)
        return 0;
    unsigned long long unit = 1;
    if (*p) {
        if (p[1])
            return 0;
        switch (*p) {
        case 's': unit = 1; break;
        case 'm': unit = 60; break;
        case 'h': unit = 60 * 60; break;
        case 'd': unit = 60 * 60 * 24; break;
        default: return 0;
        }
        p++;
    }
    if (*p)
        return 0;
    if (whole > (ULLONG_MAX - fraction) / 1000)
        return 0;
    unsigned long long thousandths = whole * 1000 + fraction;
    if (thousandths > ULLONG_MAX / unit)
        return 0;
    *result = thousandths * unit;
    return 1;
}

static int ascii_lower(int c)
{
    return c >= 'A' && c <= 'Z' ? c + ('a' - 'A') : c;
}

static int parse_signal(const char *text)
{
    static const struct {
        const char *name;
        int number;
    } names[] = {
        {"hup", 1}, {"int", 2}, {"quit", 3}, {"ill", 4},
        {"trap", 5}, {"abrt", 6}, {"bus", 7}, {"fpe", 8},
        {"kill", 9}, {"usr1", 10}, {"segv", 11}, {"usr2", 12},
        {"pipe", 13}, {"alrm", 14}, {"term", 15}, {"stkflt", 16},
        {"chld", 17}, {"cont", 18}, {"stop", 19}, {"tstp", 20},
        {"ttin", 21}, {"ttou", 22}, {"urg", 23}, {"xcpu", 24},
        {"xfsz", 25}, {"vtalrm", 26}, {"prof", 27}, {"winch", 28},
        {"io", 29}, {"pwr", 30}, {"sys", 31},
    };
    if (digit((unsigned char)text[0])) {
        char *end = NULL;
        unsigned long n = strtoul(text, &end, 10);
        return end && !*end && n >= 1 && n <= 64 ? (int)n : -1;
    }
    char lower[16];
    size_t len = strlen(text);
    if (!len || len >= sizeof(lower))
        return -1;
    for (size_t i = 0; i <= len; i++)
        lower[i] = (char)ascii_lower((unsigned char)text[i]);
    const char *name = !strncmp(lower, "sig", 3) ? lower + 3 : lower;
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++)
        if (!strcmp(name, names[i].name))
            return names[i].number;
    return -1;
}

static unsigned long long monotonic_ms(void)
{
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0)
        return 0;
    return (unsigned long long)now.tv_sec * 1000 +
           (unsigned long long)now.tv_nsec / 1000000;
}

static void sleep_ms(unsigned long long ms)
{
    struct timespec delay;
    delay.tv_sec = (time_t)(ms / 1000);
    delay.tv_nsec = (long)(ms % 1000) * 1000000;
    while (nanosleep(&delay, &delay) != 0 && errno == EINTR) {
    }
}

static void timeout_usage(void)
{
    fputs("usage: timeout [-s SIGNAL] [-k KILL-SECS] SECS COMMAND [ARG...]\n", stderr);
}

static int timeout_error(const char *kind, const char *arg)
{
    if (arg)
        fprintf(stderr, "timeout: %s '%s'\n", kind, arg);
    timeout_usage();
    return 2;
}

static int timeout_main(int argc, char **argv)
{
    if (argc == 2 && !strcmp(argv[1], "--help")) {
        puts("usage: timeout [-s SIGNAL] [-k KILL-SECS] SECS COMMAND [ARG...]");
        puts("Run COMMAND, send SIGNAL after SECS, and optionally follow with SIGKILL.");
        puts("Durations accept decimal numbers with s, m, h or d suffixes.");
        return 0;
    }
    int signo = 15;
    unsigned long long kill_ms = 0;
    int use_kill = 0;
    int i = 1;
    while (i < argc) {
        const char *arg = argv[i];
        if (!strcmp(arg, "--")) {
            i++;
            break;
        }
        if (arg[0] != '-' || arg[1] == '\0')
            break;
        const char *value = NULL;
        int kill_option = 0;
        if (arg[1] == 's' || arg[1] == 'k') {
            kill_option = arg[1] == 'k';
            if (arg[2]) {
                value = arg + 2;
            } else if (++i < argc) {
                value = argv[i];
            }
        }
        if (!value)
            return timeout_error("unsupported option", arg);
        if (kill_option) {
            if (!parse_duration_ms(value, &kill_ms))
                return timeout_error("invalid kill duration", value);
            use_kill = 1;
        } else {
            signo = parse_signal(value);
            if (signo < 0)
                return timeout_error("invalid signal", value);
        }
        i++;
    }
    if (i + 1 >= argc) {
        timeout_usage();
        return 2;
    }
    unsigned long long timeout_ms;
    if (!parse_duration_ms(argv[i], &timeout_ms))
        return timeout_error("invalid duration", argv[i]);
    char **command = argv + i + 1;
    pid_t child = fork();
    if (child < 0) {
        fprintf(stderr, "timeout: fork: %s\n", strerror(errno));
        return 125;
    }
    if (child == 0) {
        execvp(command[0], command);
        int error = errno;
        fprintf(stderr, "timeout: %s: %s\n", command[0], strerror(error));
        _exit(error == ENOENT ? 127 : 126);
    }

    unsigned long long start = monotonic_ms();
    unsigned long long deadline = start + timeout_ms;
    if (deadline < start)
        deadline = ULLONG_MAX;
    unsigned long long kill_at = 0;
    int signaled = 0;
    int killed = 0;
    int status = 0;
    for (;;) {
        pid_t done = waitpid(child, &status, WNOHANG);
        if (done == child) {
            if (signaled)
                return 124;
            if (WIFEXITED(status))
                return WEXITSTATUS(status);
            if (WIFSIGNALED(status))
                return 128 + WTERMSIG(status);
            return 1;
        }
        if (done < 0 && errno != EINTR) {
            fprintf(stderr, "timeout: waitpid: %s\n", strerror(errno));
            return 125;
        }
        unsigned long long now = monotonic_ms();
        if (!signaled && now >= deadline) {
            if (kill(child, signo) != 0 && errno != ESRCH) {
                fprintf(stderr, "timeout: kill: %s\n", strerror(errno));
                return 125;
            }
            signaled = 1;
            kill_at = now + kill_ms;
            if (kill_at < now)
                kill_at = ULLONG_MAX;
        }
        if (signaled && use_kill && !killed && now >= kill_at) {
            kill(child, SIGKILL);
            killed = 1;
        }
        sleep_ms(20);
    }
}

int main(int argc, char **argv)
{
    const char *name = base(argv[0]);
    if (!strcmp(name, "df"))
        return df_main(argc, argv);
    if (!strcmp(name, "free"))
        return free_main(argc, argv);
    if (!strcmp(name, "uptime"))
        return uptime_main(argc, argv);
    if (!strcmp(name, "timeout"))
        return timeout_main(argc, argv);
    fprintf(stderr, "%s: unsupported invocation name\n", name);
    fputs("usage: df [-hkmb] [PATH...] | free [-hkmb] | uptime | timeout ...\n", stderr);
    return 2;
}
