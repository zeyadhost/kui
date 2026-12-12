#include "linux-entry.h"

extern long advance(void);
extern long original(void);
__asm__(".symver original,advance@KUI_1");
static long (*volatile next)(void) = advance;

static long initial;
__attribute__((constructor)) static void start(void) { initial = next(); }

static int equal(const char *a, const char *b) {
    if (!a) return 0;
    while (*a && *a == *b) { ++a; ++b; }
    return *a == *b;
}

// In selftest, replace the running PIE with a fresh copy. The two instances
// independently initialize their DSO state but retain their PID and open pipe.
static int replace(void) {
    int keep[2], close[2];
    long pid = call(39, 0, 0, 0);
    if (call(22, (long)keep, 0, 0) || call(293, (long)close, 0x80000, 0))
        return 2;
    if (keep[0] != 3 || keep[1] != 4 || close[0] != 5 || close[1] != 6)
        return 3;
    const char *args[] = {"/bin/dyncheck", "--replaced", 0};
    const char *env[] = {"PROBE=ok", 0};
    if (call(59, (long)"/bin/absent", (long)args, 0) != -2 ||
        call(59, (long)args[0], -1, 0) != -14 ||
        call(59, (long)args[0], (long)args, -1) != -14)
        return 4;
    if (call(1, close[1], (long)&pid, sizeof(pid)) != sizeof(pid) ||
        call(1, keep[1], (long)&pid, sizeof(pid)) != sizeof(pid))
        return 5;
    call(59, (long)args[0], (long)args, (long)env);
    return 6;
}

int program(long argc, char **argv) {
    if (!argc || !argv[0] || original()!=17 || initial != 42 || advance() != 43 || next() != 44)
        return 1;
    if (argc == 2 && equal(argv[1], "--exec-selftest"))
        return replace();
    if (argc == 2 && equal(argv[1], "--replaced")) {
        long pid;
        if (!equal(argv[0], "/bin/dyncheck") || argv[2] ||
            !equal(argv[3], "PROBE=ok") || argv[4])
            return 7;
        if (call(3, 5, 0, 0) != -9 || call(3, 6, 0, 0) != -9 ||
            call(0, 3, (long)&pid, sizeof(pid)) != sizeof(pid) ||
            call(39, 0, 0, 0) != pid)
            return 8;
        const char out[] = "execve ok\n";
        return call(1, 1, (long)out, sizeof(out)-1) != sizeof(out)-1;
    }
    const char out[] = "dynamic linking ok\n";
    return call(1, 1, (long)out, sizeof(out)-1) != sizeof(out)-1;
}
