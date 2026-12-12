#!/usr/bin/env bash
# Reproducible freestanding userspace build. All toolchain files stay in build/.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build/tools
cd build/tools
fetch(){
    local name=$1 sum=$2; shift 2
    if ! echo "$sum  $name" | sha256sum -c --status; then
        for url; do
            if curl --connect-timeout 8 --max-time 75 -fsSL "$url" -o "$name.part" &&
                echo "$sum  $name.part" | sha256sum -c --status; then
                mv "$name.part" "$name"
                return
            fi
        done
        echo "Could not obtain verified $name" >&2; exit 1
    fi
}
fetch musl.tar.gz a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4 https://distfiles.macports.org/musl/musl-1.2.5.tar.gz https://musl.libc.org/releases/musl-1.2.5.tar.gz
fetch busybox.tar.bz2 b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314 https://busybox.net/downloads/busybox-1.36.1.tar.bz2
fetch tcc.tar.bz2 de23af78fca90ce32dff2dd45b3432b2334740bb9bb7b05bf60fdbfc396ceb9c https://download.savannah.gnu.org/releases/tinycc/tcc-0.9.27.tar.bz2
sdk=$PWD/sdk
if ! test -x sdk/bin/musl-gcc || ! grep -qF "$PWD/" sdk/bin/musl-gcc; then
    tar xf musl.tar.gz
    (cd musl-1.2.5 && ./configure --prefix="$sdk" --disable-shared CFLAGS="-O2 -fno-strict-aliasing -std=gnu11" && make -j6 && make install) >musl.log 2>&1
fi
cc=$sdk/bin/musl-gcc
if ! test -x busybox; then
    tar xf busybox.tar.bz2
    (
        cd busybox-1.36.1
        make allnoconfig
        for opt in BUSYBOX SHOW_USAGE FEATURE_INSTALLER STATIC LFS DESKTOP LONG_OPTS FEATURE_LS_FILETYPES FEATURE_LS_SORTFILES FEATURE_LS_RECURSIVE FEATURE_LS_TIMESTAMPS FEATURE_LS_USERNAME FEATURE_LS_WIDTH FEATURE_FANCY_HEAD FEATURE_FANCY_TAIL CAT CP CUT ECHO FALSE HEAD LS MKDIR MV PRINTF PWD RM RMDIR SORT TAIL TOUCH TR TRUE UNAME UNIQ WC WHOAMI ID CHMOD GREP DIFF FIND SED AWK CMP BASENAME DIRNAME DATE ENV EXPR STAT TEE TEST XARGS YES SLEEP ASH SH_IS_ASH ASH_ECHO ASH_PRINTF ASH_TEST ASH_JOB_CONTROL ASH_CMDCMD ASH_ALIAS; do
            sed -i "s/^# CONFIG_$opt is not set$/CONFIG_$opt=y/" .config
        done
        sed -i 's/^CONFIG_SH_IS_NONE=y/# CONFIG_SH_IS_NONE is not set/;s/^CONFIG_FEATURE_SH_EXTRA_QUIET=y/# CONFIG_FEATURE_SH_EXTRA_QUIET is not set/' .config
        make oldconfig </dev/null
        make -j6 CC="$cc" EXTRA_CFLAGS="-fno-pie -std=gnu11" EXTRA_LDFLAGS="-static -no-pie -Wl,-z,separate-code"
        cp busybox ../busybox
    ) >bb.log 2>&1
fi
if ! test -x tcc; then
    tar xf tcc.tar.bz2
    (cd tcc-0.9.27
     ./configure --cc="$cc" --prefix=/usr --extra-cflags='-fno-pie -std=gnu11' --extra-ldflags='-static -no-pie -Wl,-z,separate-code'
     make -j4 tcc
     strip -o ../tcc tcc
    ) >tcc.log 2>&1
fi
