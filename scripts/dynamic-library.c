// The GOT resolves the exported variable, the local pointer needs a relative relocation.
long counter = 39;
static long bias = 2;
static long *volatile offset = &bias;

long advance(void) {
    return ++counter + *offset;
}
