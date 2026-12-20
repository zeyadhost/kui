#ifndef _SYS_CDEFS_H_
#define _SYS_CDEFS_H_

/* Minimal NetBSD-compatible compiler annotations needed by mg's bundled terminfo. */
#define __BEGIN_DECLS
#define __END_DECLS
#define __P(protos) protos
#define __inline inline
#define __restrict restrict
#define __predict_false(x) __builtin_expect(!!(x), 0)
#define __arraycount(a) (sizeof(a) / sizeof((a)[0]))
#define __UNCONST(a) ((void *)(unsigned long)(const void *)(a))

#endif
