/* Local, single-ELF packages. Installation grants ordinary session access. */
#include <dirent.h>
#include <string.h>
#include <errno.h>
#include <bearssl.h>
#include <strings.h>
#include <stdio.h>
#define KUI_PACKAGE
static const char *expected;
static int verified(br_sha256_context *hash, const char *digest) {
    if (!digest) return 1;
    unsigned char sum[32];
    char text[65];
    br_sha256_out(hash, sum);
    for (int i = 0; i < 32; i++) snprintf(text + 2*i, 3, "%02x", sum[i]);
    if (!strcasecmp(digest, text)) return 1;
    errno = EBADMSG;
    return 0;
}
#include "copy.h"

static int valid(const char *name) {
    size_t n = strlen(name);
    return n && n <= 40 && name[0] != '.' && strspn(name,
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-") == n;
}

// A pinned catalog contains one name, SHA-256 and optional dependency
// names per line. All artifacts are local files with the given names.
struct package { char *name, *sha, *deps[8]; int state; };
static struct package packages[64], *order[64];
static int count, used;
static int visit(const char *name) {
    int i=0;
    while (i<count && strcmp(packages[i].name,name)) i++;
    if (i==count) { errno=ENOENT; return -1; }
    struct package *p=&packages[i];
    if (p->state==1) { errno=ELOOP; return -1; }
    if (p->state==2) return 0;
    p->state=1;
    for (i=0;i<8 && p->deps[i];i++) if (visit(p->deps[i])) return -1;
    order[used++]=p;
    p->state=2;
    return 0;
}

// The caller supplies a separately trusted uncompressed P-256 point.
static int signed_index(br_sha256_context *hash, const char *key, const char *signature) {
    unsigned char point[66], sig[73], digest[32];
    FILE *f=fopen(key,"rb");
    if (!f) return -1;
    size_t n=fread(point,1,sizeof point,f);
    int bad=ferror(f) || n!=65 || point[0]!=4;
    fclose(f);
    if (bad) {errno=EINVAL; return -1;}
    f=fopen(signature,"rb");
    if (!f) return -1;
    n=fread(sig,1,sizeof sig,f);
    bad=ferror(f) || n<8 || n>72;
    fclose(f);
    br_sha256_out(hash,digest);
    br_ec_public_key pk={BR_EC_secp256r1,point,65};
    if (bad || !br_ecdsa_i31_vrfy_asn1(br_ec_get_default(),digest,32,&pk,sig,n)) {
        errno=EBADMSG;
        return -1;
    }
    return 0;
}

static int bundle(const char *path, const char *digest, const char *root,
                  const char *key, const char *signature) {
    static char data[16385];
    FILE *file=fopen(path,"rb");
    if (!file) return -1;
    size_t n=fread(data,1,sizeof data,file);
    int bad=ferror(file) || !n || n==sizeof data || memchr(data,0,n);
    fclose(file);
    if (bad) { errno=EINVAL; return -1; }
    br_sha256_context hash;
    br_sha256_init(&hash);
    br_sha256_update(&hash,data,n);
    if (key) {
        if (signed_index(&hash,key,signature)) return -1;
    } else if (!verified(&hash,digest)) return -1;
    char *outer, *inner;
    errno=EINVAL;
    for (char *line=strtok_r(data,"\n",&outer);line;line=strtok_r(NULL,"\n",&outer)) {
        if (count==64) return -1;
        struct package *p=&packages[count];
        p->name=strtok_r(line," \t\r",&inner);
        p->sha=strtok_r(NULL," \t\r",&inner);
        if (!p->name || !valid(p->name) || !p->sha || strlen(p->sha)!=64) return -1;
        for (int i=0;i<count;i++) if (!strcmp(p->name,packages[i].name)) return -1;
        int k=0;
        for (char *d; (d=strtok_r(NULL," \t\r",&inner));) {
            if (k==8 || !valid(d)) return -1;
            p->deps[k++]=d;
        }
        count++;
    }
    if (visit(root)) return -1;
    if (mkdir("/home/bin",0755) && errno!=EEXIST) return -1;
    for (int i=0;i<used;i++) {
        char dst[72];
        snprintf(dst,sizeof dst,"/home/bin/%s",order[i]->name);
        expected=order[i]->sha;
        if (copy_file(order[i]->name,dst,1)) return -1;
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc==5 && !strcmp(argv[1],"bundle")) {
        if (bundle(argv[2],argv[3],argv[4],NULL,NULL)) goto error;
        return 0;
    }
    if (argc==6 && !strcmp(argv[1],"signed")) {
        if (bundle(argv[2],NULL,argv[5],argv[4],argv[3])) goto error;
        return 0;
    }
    if (argc==5 && !strcmp(argv[1],"install")) expected=argv[--argc];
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
        fputs("pkg install FILE NAME [SHA256] | pkg bundle FILE SHA256 NAME | pkg signed INDEX SIG PUB NAME | pkg list | pkg remove NAME\n", stderr);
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
