// The GOT resolves the exported variable, the local pointer needs a relative relocation.
long counter = 38;
__attribute__((constructor)) static void start(void) { counter++; }
static long bias = 2;
static long *volatile offset = &bias;

long advance(void) {
    return ++counter + *offset;
}
