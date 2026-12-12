// Freestanding Ring-3 interpreter. Resolution and all relocation writes take
// place inside the new process, with the same permissions as the application.
#include <elf.h>
#include <stdint.h>

typedef uintptr_t Word;
enum { AT_KUI_OBJECTS = 0x6b01, MAX_OBJECTS = 8 };
struct object {
    Word base;
    const Elf64_Dyn *dynamic;
};

__asm__(".global _start\n_start:\n"
        "mov %rsp,%rdi\ncall link_program\n"
        "xor %edx,%edx\njmp *%rax\n");

__attribute__((noreturn)) static void fail(void) {
    __asm__ volatile("syscall" :: "a"(60), "D"(127) : "rcx", "r11", "memory");
    __builtin_unreachable();
}

static Word tag(const struct object *obj, Word key) {
    const Elf64_Dyn *d = obj->dynamic;
    for (unsigned i = 0; i < 512; ++i) {
        if (d[i].d_tag == DT_NULL) return 0;
        if ((Word)d[i].d_tag == key) return d[i].d_un.d_val;
    }
    fail();
}

static int same(const char *a, const char *b) {
    for (unsigned i = 0; i < 256; ++i) {
        if (a[i] != b[i]) return 0;
        if (!a[i]) return 1;
    }
    fail();
}

static const Elf64_Sym *symbols(const struct object *o) {
    if (tag(o, DT_SYMENT) != sizeof(Elf64_Sym)) fail();
    return (const Elf64_Sym *)(o->base + tag(o, DT_SYMTAB));
}

static const char *name(const struct object *o, const Elf64_Sym *sym) {
    if (sym->st_name >= tag(o, DT_STRSZ)) fail();
    return (const char *)(o->base + tag(o, DT_STRTAB) + sym->st_name);
}

// Dynamic objects do not need section headers. SysV gives nchain directly,
// GNU gives the final chain via the largest bucket and its low-bit terminator.
static unsigned symbol_count(const struct object *lib) {
    Word off = tag(lib, DT_HASH);
    if (off) {
        const uint32_t *table = (const uint32_t *)(lib->base + off);
        if (table[1] > 65536) fail();
        return table[1];
    }
    off = tag(lib, DT_GNU_HASH);
    if (!off) return 0;
    const uint32_t *table = (const uint32_t *)(lib->base + off);
    unsigned buckets = table[0], first = table[1], bloom = table[2];
    if (buckets > 65536 || first > 65536 || bloom > 65536) fail();
    const uint32_t *bucket = table + 4 + 2 * bloom;
    const uint32_t *chain = bucket + buckets;
    unsigned last = 0;
    for (unsigned i = 0; i < buckets; ++i)
        if (bucket[i] > last) last = bucket[i];
    if (last < first) return first;
    for (; last < 65536; ++last)
        if (chain[last - first] & 1) return last + 1;
    fail();
}

static Word resolve(const struct object *objects, const struct object *o, Word index) {
    if (!index) return 0;
    const Elf64_Sym *sym = symbols(o) + index;
    if (sym->st_shndx != SHN_UNDEF)
        return sym->st_value + (sym->st_shndx == SHN_ABS ? 0 : o->base);
    const char *wanted = name(o, sym);
    for (const struct object *lib = objects; lib->dynamic; ++lib) {
        unsigned count = symbol_count(lib);
        if (!count) continue;
        const Elf64_Sym *defs = symbols(lib);
        for (unsigned i = 1; i < count; ++i) {
            const Elf64_Sym *def = defs + i;
            unsigned bind = ELF64_ST_BIND(def->st_info);
            unsigned visibility = ELF64_ST_VISIBILITY(def->st_other);
            if (def->st_shndx == SHN_UNDEF || (bind != STB_GLOBAL && bind != STB_WEAK)
                || visibility == STV_INTERNAL || visibility == STV_HIDDEN)
                continue;
            if (same(wanted, name(lib, def)))
                return def->st_value + (def->st_shndx == SHN_ABS ? 0 : lib->base);
        }
    }
    if (ELF64_ST_BIND(sym->st_info) == STB_WEAK) return 0;
    fail();
}

static void relocate(const struct object *objects, const struct object *o, Word off, Word size) {
    const Elf64_Rela *r = (const Elf64_Rela *)(o->base + off);
    if (size % sizeof(*r) || size > 65536 * sizeof(*r)) fail();
    for (; size; size -= sizeof(*r), ++r) {
        Word *slot = (Word *)(o->base + r->r_offset);
        switch (ELF64_R_TYPE(r->r_info)) {
        case R_X86_64_NONE: break;
        case R_X86_64_RELATIVE: *slot = o->base + r->r_addend; break;
        case R_X86_64_64:
            *slot = resolve(objects, o, ELF64_R_SYM(r->r_info)) + r->r_addend;
            break;
        case R_X86_64_GLOB_DAT:
        case R_X86_64_JUMP_SLOT:
            *slot = resolve(objects, o, ELF64_R_SYM(r->r_info));
            break;
        default: fail();
        }
    }
}

Word link_program(Word *stack) {
    Word *aux = stack + *stack + 2;
    while (*aux++) {} // skip environment
    const struct object *objects = 0;
    Word entry = 0;
    for (; *aux; aux += 2) {
        if (*aux == AT_KUI_OBJECTS) objects = (const struct object *)aux[1];
        if (*aux == AT_ENTRY) entry = aux[1];
    }
    if (!objects || !entry) fail();
    for (unsigned i = 0; i <= MAX_OBJECTS; ++i) {
        const struct object *o = objects + i;
        if (!o->dynamic) return entry;
        if (tag(o, DT_REL) || tag(o, DT_RELR) || tag(o, DT_INIT) || tag(o, DT_INIT_ARRAY)
            || tag(o, DT_VERNEED) || (tag(o, DT_PLTRELSZ) && tag(o, DT_PLTREL) != DT_RELA))
            fail();
        relocate(objects, o, tag(o, DT_RELA), tag(o, DT_RELASZ));
        relocate(objects, o, tag(o, DT_JMPREL), tag(o, DT_PLTRELSZ));
    }
    fail();
}
