#!/usr/bin/env bash
# Reproducible freestanding userspace build. All toolchain files stay in build/.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
mkdir -p build/tools
cd build/tools
exec 9>.build-lock
flock 9
show_build_logs() {
    echo "Userspace build failed" >&2
    local f
    for f in musl.log bb.log tcc.log dropbear.log mg.log; do
        if [[ -f $f ]]; then tail -12 "$f" >&2; fi
    done
}
trap show_build_logs ERR
fetch(){
    local name=$1 sum=$2; shift 2
    if ! test -f "$name" || ! echo "$sum  $name" | sha256sum -c --status; then
        for url; do
            if curl --connect-timeout 8 --max-time 75 -fsSL "$url" -o "$name.part" &&
                echo "$sum  $name.part" | sha256sum -c --status; then
                mv "$name.part" "$name"
                return
            fi
        done
        rm -f "$name.part"
        echo "Could not obtain verified $name" >&2; exit 1
    fi
}
fetch musl.tar.gz a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4 https://distfiles.macports.org/musl/musl-1.2.5.tar.gz https://musl.libc.org/releases/musl-1.2.5.tar.gz
fetch busybox.tar.bz2 b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314 https://sources.buildroot.net/busybox/busybox-1.36.1.tar.bz2 https://busybox.net/downloads/busybox-1.36.1.tar.bz2
fetch tcc.tar.bz2 de23af78fca90ce32dff2dd45b3432b2334740bb9bb7b05bf60fdbfc396ceb9c https://mirrors.ocf.berkeley.edu/nongnu/tinycc/tcc-0.9.27.tar.bz2 https://mirror.csclub.uwaterloo.ca/nongnu/tinycc/tcc-0.9.27.tar.bz2 https://download-mirror.savannah.gnu.org/releases/tinycc/tcc-0.9.27.tar.bz2 https://download.savannah.gnu.org/releases/tinycc/tcc-0.9.27.tar.bz2
fetch mg-7.3.tar.gz 1fd52feed9a96b93ef16c28ec4ff6cb25af85542ec949867bffaddee203d1e95 https://github.com/ibara/mg/releases/download/mg-7.3/mg-7.3.tar.gz
# Keep the guest independent of the host distro's default x86-64 ISA level.
isa="-march=x86-64 -mtune=generic -mno-avx"
sdk=$PWD/sdk
if ! test -f sdk/.x86-64-v1 || ! test -x sdk/bin/musl-gcc || ! grep -qF "$PWD/" sdk/bin/musl-gcc; then
    tar xf musl.tar.gz
    # Static TinyCC cannot relocate the default PIC archive on x86-64.
    if [[ -f static/Makefile ]]; then make -C static clean >/dev/null; fi
    mkdir -p static
    (cd static
     ../musl-1.2.5/configure --prefix="$sdk" --disable-shared CFLAGS="$isa -O2 -fno-pie -fno-pic -fno-strict-aliasing -std=gnu11"
     sed -i '/^AOBJS/d' config.mak
     make -j4 install) >musl.log 2>&1
    touch sdk/.x86-64-v1
fi
cc=$sdk/bin/musl-gcc
fetch bearssl.tar.gz 6705bba1714961b41a728dfc5debbe348d2966c117649392f8c8139efc83ff14 https://distfiles.macports.org/bearssl/bearssl-0.6.tar.gz https://sources.buildroot.net/bearssl/bearssl-0.6.tar.gz https://bearssl.org/bearssl-0.6.tar.gz
fetch cacert-2026-12-03.pem e356a5219f234da64b8589947e3a6f1ed9fc0906358c8d354d804bf3c0ff2f12 https://curl.se/ca/cacert-2026-12-03.pem https://curl.se/ca/cacert.pem
if ! test -f bearssl-0.6/build/libbearssl.a; then
    tar xf bearssl.tar.gz
    (cd bearssl-0.6
     make -j4 CC="$cc" CFLAGS="-Os $isa -fno-pie -fno-stack-protector -DBR_USE_URANDOM=0 -DBR_USE_RDRAND=0" lib) >bear.log 2>&1
fi
if ! test -x busybox || ! test -f busybox-1.36.1/.x86-64-fetch-v2; then
    tar xf busybox.tar.bz2
    (
        cd busybox-1.36.1
        make clean
        make allnoconfig
        for opt in BUSYBOX SHOW_USAGE FEATURE_INSTALLER STATIC LFS DESKTOP LONG_OPTS FEATURE_LS_FILETYPES FEATURE_LS_SORTFILES FEATURE_LS_RECURSIVE FEATURE_LS_TIMESTAMPS FEATURE_LS_USERNAME FEATURE_LS_WIDTH FEATURE_FANCY_HEAD FEATURE_FANCY_TAIL FEATURE_HUMAN_READABLE CAT CP CUT ECHO FALSE HEAD LS LN READLINK WGET SHA256SUM FEATURE_MD5_SHA1_SUM_CHECK MKDIR MV PRINTF PWD RM RMDIR SORT TAIL TOUCH TR TRUE UNAME UNIQ WC WHOAMI ID CHMOD GREP DIFF FIND SED AWK CMP BASENAME DIRNAME DATE ENV EXPR STAT TEE TEST XARGS YES SLEEP ASH SH_IS_ASH ASH_ECHO ASH_PRINTF ASH_TEST ASH_JOB_CONTROL ASH_CMDCMD ASH_ALIAS DD DU REALPATH WHICH MD5SUM SHA1SUM BASE64 CKSUM NL FOLD EXPAND UNEXPAND OD STRINGS HOSTNAME MKTEMP SEQ MORE; do
            sed -i "s/^# CONFIG_$opt is not set$/CONFIG_$opt=y/" .config
        done
        sed -i 's/^CONFIG_SH_IS_NONE=y/# CONFIG_SH_IS_NONE is not set/;s/^CONFIG_FEATURE_SH_EXTRA_QUIET=y/# CONFIG_FEATURE_SH_EXTRA_QUIET is not set/' .config
        make oldconfig </dev/null
        make -j4 CC="$cc" EXTRA_CFLAGS="$isa -fno-pie -std=gnu11" EXTRA_LDFLAGS="-static -no-pie -Wl,-z,separate-code"
        cp busybox ../busybox
        touch .x86-64-fetch-v2
    ) >bb.log 2>&1
fi
if ! test -x tcc || ! test -f tcc-0.9.27/.static-got-v2; then
    tar xf tcc.tar.bz2
    (cd tcc-0.9.27
     # Resolve PLT32 calls directly when statically linking GCC-built objects.
     sed -i '/if ((type == R_X86_64_PLT32 || type == R_X86_64_PC32) \&\&/,+1s/(ELFW(ST_VISIBILITY)/(s1->static_link || ELFW(ST_VISIBILITY)/' tccelf.c
     # Populate static data addresses before tidy_section_headers hides the relocation sections.
     sed -i "/tidy_section_headers(s1, sec_order);/d; /fill_local_got_entries(s1);/a\        tidy_section_headers(s1, sec_order);" tccelf.c
     # The configure probe must use the same static link as the final binary.
     # shellcheck disable=SC2016 # the $cc/$CONFTEST expansions belong to configure, not bash
     sed -i 's/if ! \$cc -o \$CONFTEST/if ! $cc -static -no-pie -o $CONFTEST/' configure
     ./configure --cc="$cc" --prefix=/usr --crtprefix=/usr/lib64 --libpaths=/usr/lib64 --config-musl --extra-cflags="$isa -fno-pie -std=gnu11" --extra-ldflags='-static -no-pie -Wl,-z,separate-code'
     make clean
     make -j4 tcc
     make -j4 libtcc1.a BCHECK_O=
     strip -o ../tcc tcc
     touch .static-got-v2
    ) >tcc.log 2>&1
fi

fetch dropbear.tar.bz2 931b8ed5e8f5493951af656bf0e52164e7cc49a073f8942fabb580472680ad36 https://matt.ucc.asn.au/dropbear/releases/dropbear-2026.95.tar.bz2 https://mirror.dropbear.nl/mirror/releases/dropbear-2026.95.tar.bz2
if [[ ! -x dropbear || ! -x dropbearkey || ! -x scp || ! -f dropbear-build/.kui-musl-v2 ]] ||
   ! cmp -s ../../userspace/dropbear-localoptions.h dropbear-build/localoptions.h; then
    rm -rf dropbear-build
    mkdir -p dropbear-build
    cp ../../userspace/dropbear-localoptions.h dropbear-build/localoptions.h
    tar xf dropbear.tar.bz2
    # Upstream keeps stderr open without syslog. Terminal stops draining the
    # job after the parent exits, so detach all three streams in daemon mode.
    # Foreground (-F) still logs to the launching terminal.
    sed -i '/int closefds = 0;/,/^#endif$/d; s/daemon(0, closefds)/daemon(0, 0)/' dropbear-2026.95/src/svr-main.c
    grep -qF 'if (daemon(0, 0) < 0)' dropbear-2026.95/src/svr-main.c
    (cd dropbear-build
     ../dropbear-2026.95/configure CC="$cc" \
        CFLAGS="-Os $isa -fno-pie -fno-pic -fno-strict-aliasing -std=gnu11" \
        LDFLAGS="-static -no-pie -Wl,-z,separate-code" \
        --enable-static --enable-bundled-libtom --disable-zlib --disable-syslog \
        --disable-shadow --disable-lastlog --disable-utmp --disable-utmpx \
        --disable-wtmp --disable-wtmpx --disable-loginfunc --disable-pututline \
        --disable-pututxline --disable-harden
     make -j4 dropbear dropbearkey scp
     strip -o ../dropbear dropbear
     strip -o ../dropbearkey dropbearkey
     strip -o ../scp scp
     touch .kui-musl-v2) >dropbear.log 2>&1
fi

# mg is a real Emacs-family editor, not GNU Emacs. Build it with the bundled
# terminal database so the guest needs no ncurses installation or terminfo files.
mgstamp=$(cat "$root/scripts/build-tools.sh" "$root/userspace/mg/kui-mg-7.3.patch" \
    "$root/userspace/mg/compat/sys/cdefs.h" "$root/userspace/mg/compat/sys/queue.h" | sha256sum)
mgstamp=${mgstamp%% *}
if ! test -x mg || ! test -f mg-7.3/.kui-musl || [[ $(cat mg-7.3/.kui-musl 2>/dev/null) != "$mgstamp" ]]; then
    rm -rf mg-7.3
    tar xf mg-7.3.tar.gz
    mkdir mg-7.3/compat
    cp -r "$root/userspace/mg/compat/sys" mg-7.3/compat/
    (cd mg-7.3
     patch -s -p1 < "$root/userspace/mg/kui-mg-7.3.patch"
     CC="$cc" CFLAGS="-Icompat -Os $isa -fno-pie -fno-pic -std=gnu11" \
       LDFLAGS="-static -no-pie -Wl,-z,separate-code" \
       ./configure --enable-static --with-builtin-curses
     make -j4
     strip -o ../mg mg
     echo "$mgstamp" > .kui-musl
    ) >mg.log 2>&1
fi
