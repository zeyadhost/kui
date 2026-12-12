/* A small static Linux filter. It uses the x86-64 Linux syscall ABI on both hosts. */
__asm__(
    ".global _start\n"
    "_start:\n"
    "mov (%rsp), %rdi\n"
    "lea 8(%rsp), %rsi\n"
    "call linux_text_main\n"
    "mov %eax, %edi\n"
    "mov $60, %eax\n"
    "syscall\n"
);

static long io(long number, long fd, const char *buffer, unsigned long count)
{
    long result;
    __asm__ volatile("syscall" : "=a"(result)
                     : "a"(number), "D"(fd), "S"(buffer), "d"(count)
                     : "rcx", "r11", "memory");
    return result;
}

static int write_all(int fd, const char *text, unsigned long length)
{
    while (length) {
        long written = io(1, fd, text, length);
        if (written == -4)
            continue;
        if (written <= 0)
            return 0;
        text += written;
        length -= written;
    }
    return 1;
}

static int equals(const char *a, const char *b)
{
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return *a == *b;
}

static int print_count(unsigned long words)
{
    char result[32];
    unsigned long end = sizeof(result);
    unsigned long at = end - 1;
    result[at] = '\n';
    do {
        result[--at] = '0' + words % 10;
        words /= 10;
    } while (words);
    return write_all(1, result + at, end - at);
}

int linux_text_main(unsigned long argc, const char **argv)
{
    const char *mode = argc == 2 ? argv[1] : "";
    if (argc == 1) {
        mode = argv[0];
        for (const char *p = mode; *p; ++p)
            if (*p == '/') mode = p + 1;
    }
    int count_words = equals(mode, "words");
    int count_lines = equals(mode, "lines");
    int uppercase = equals(mode, "uppercase");
    int reverse = equals(mode, "reverse");
    if (!count_words && !count_lines && !uppercase && !reverse) {
        static const char usage[] = "usage: linux-text words|lines|uppercase|reverse\n";
        write_all(2, usage, sizeof(usage) - 1);
        return 2;
    }

    char buffer[256];
    char reversed[1024];
    unsigned long used = 0;
    unsigned long words = 0, lines = 0;
    int in_word = 0;
    long size;
    while ((size = io(0, 0, buffer, sizeof(buffer))) != 0) {
        if (size == -4)
            continue;
        if (size < 0)
            return 1;
        if (reverse) {
            if ((unsigned long)size > sizeof(reversed) - used) {
                static const char error[] = "reverse accepts up to 1024 bytes\n";
                write_all(2, error, sizeof(error) - 1);
                return 1;
            }
            for (long i = 0; i < size; i++)
                reversed[used++] = buffer[i];
            continue;
        }
        for (long i = 0; i < size; i++) {
            unsigned char ch = buffer[i];
            if (count_lines) {
                if (ch == '\n') lines++;
            } else if (uppercase) {
                if (ch >= 'a' && ch <= 'z')
                    buffer[i] = ch - ('a' - 'A');
            } else {
                int is_space = ch == ' ' || (ch >= '\t' && ch <= '\r');
                if (!is_space && !in_word)
                    words++;
                in_word = !is_space;
            }
        }
        if (uppercase && !write_all(1, buffer, size))
            return 1;
    }
    if (count_words || count_lines)
        return !print_count(count_lines ? lines : words);
    if (reverse) {
        unsigned long end = used;
        if (end && reversed[end - 1] == '\n')
            end--;
        for (unsigned long i = 0; i < end / 2; i++) {
            char left = reversed[i];
            reversed[i] = reversed[end - i - 1];
            reversed[end - i - 1] = left;
        }
        return !write_all(1, reversed, used);
    }
    return 0;
}
