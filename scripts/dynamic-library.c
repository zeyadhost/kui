// The GOT resolves the exported variable, the local pointer needs a relative relocation.
long counter = 38;
__attribute__((constructor)) static void start(void) { counter++; }
static long bias = 2;
static long *volatile offset = &bias;

long original(void) { return 17; }
__asm__(".symver original,advance@KUI_1");
__asm__(".symver current,advance@@KUI_2");

long current(void) {
    return ++counter + *offset;
}
