#!/usr/bin/env bash
# Reproducible static Lucid GNU Emacs build. Archives, objects and install
# roots stay in build/x11; every upstream archive is verified before use.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO=$PWD
bash scripts/build-tools.sh
# Autotools and Emacs's portable dumper record absolute configure/build paths
# in several artifacts. Build in a fixed canonical root so independent
# checkouts compile the same bytes instead of embedding the clone path.
CANON=/tmp/kui-x11-build
# The canonical path is fixed for byte-reproducible output, so it must never
# be trusted blindly: every reused component has to be a directory (or our
# own symlink) owned by the build account, or the build refuses to run.
if [ -e "$CANON" ] && [ ! -O "$CANON" ]; then
    echo "error: $CANON exists and is not owned by this user; refusing to reuse it" >&2
    exit 1
fi
mkdir -p "$PWD/build/x11" "$CANON/bin" "$CANON/work"
chmod 700 "$CANON" 2>/dev/null || true
for part in "$CANON/bin" "$CANON/work"; do
    if [ ! -O "$part" ] || [ ! -w "$part" ]; then
        echo "error: $part is not owned and writable by this user" >&2
        exit 1
    fi
done
if [ -e "$CANON/sdk" ] && [ ! -L "$CANON/sdk" ]; then
    echo "error: $CANON/sdk is not the expected symlink" >&2
    exit 1
fi
ln -sfn "$PWD/build/tools/sdk" "$CANON/sdk"
cat >"$CANON/bin/musl-gcc" <<'EOF'
#!/bin/bash
args=()
for arg in "$@"; do
    case "$arg" in
        -[LI]/usr/local/*) arg="${arg:0:2}/tmp/kui-x11-build/work/sysroot${arg:2}" ;;
    esac
    args+=("$arg")
done
exec /tmp/kui-x11-build/sdk/bin/musl-gcc --sysroot=/tmp/kui-x11-build/work/sysroot "${args[@]}"
EOF
chmod +x "$CANON/bin/musl-gcc"
ROOT_DIR=$CANON/work
SYSROOT=$ROOT_DIR/sysroot
PREFIX=$SYSROOT/usr/local
HOST=$ROOT_DIR/host
SDK=$CANON/sdk
CC=musl-gcc
mkdir -p "$ROOT_DIR/archives" "$ROOT_DIR/src" "$ROOT_DIR/logs" "$SYSROOT" "$HOST"
cd "$ROOT_DIR/archives"
exec 8>.build-lock
flock 8

fetch(){
    local name=$1 sum=$2; shift 2
    if ! test -f "$name" || ! echo "$sum  $name" | sha256sum -c --status; then
        for url; do
            if curl --connect-timeout 8 --max-time 180 -fsSL "$url" -o "$name.part" &&
                echo "$sum  $name.part" | sha256sum -c --status; then
                mv "$name.part" "$name"
                return
            fi
        done
        echo "Could not obtain verified $name" >&2; exit 1
    fi
}

XORG=https://www.x.org/releases/individual
fetch pkgconf-2.3.0.tar.xz 3a9080ac51d03615e7c1910a0a2a8df08424892b5f13b0628a204d3fcce0ea8b https://distfiles.ariadne.space/pkgconf/pkgconf-2.3.0.tar.xz
fetch xorgproto-2024.1.tar.xz 372225fd40815b8423547f5d890c5debc72e88b91088fbfb13158c20495ccb59 $XORG/proto/xorgproto-2024.1.tar.xz
fetch xcb-proto-1.17.0.tar.xz 2c1bacd2110f4799f74de6ebb714b94cf6f80fb112316b1219480fd22562148c https://xorg.freedesktop.org/archive/individual/proto/xcb-proto-1.17.0.tar.xz
fetch libXau-1.0.12.tar.xz 74d0e4dfa3d39ad8939e99bda37f5967aba528211076828464d2777d477fc0fb $XORG/lib/libXau-1.0.12.tar.xz
fetch libXdmcp-1.1.5.tar.xz d8a5222828c3adab70adf69a5583f1d32eb5ece04304f7f8392b6a353aa2228c $XORG/lib/libXdmcp-1.1.5.tar.xz
fetch libxcb-1.17.0.tar.xz 599ebf9996710fea71622e6e184f3a8ad5b43d0e5fa8c4e407123c88a59a6d55 https://xorg.freedesktop.org/archive/individual/lib/libxcb-1.17.0.tar.xz
fetch xtrans-1.6.0.tar.xz faafea166bf2451a173d9d593352940ec6404145c5d1da5c213423ce4d359e92 $XORG/lib/xtrans-1.6.0.tar.xz
fetch libX11-1.8.12.tar.xz fa026f9bb0124f4d6c808f9aef4057aad65e7b35d8ff43951cef0abe06bb9a9a $XORG/lib/libX11-1.8.12.tar.xz
fetch libXext-1.3.6.tar.xz edb59fa23994e405fdc5b400afdf5820ae6160b94f35e3dc3da4457a16e89753 $XORG/lib/libXext-1.3.6.tar.xz
fetch libICE-1.1.2.tar.xz 974e4ed414225eb3c716985df9709f4da8d22a67a2890066bc6dfc89ad298625 $XORG/lib/libICE-1.1.2.tar.xz
fetch libSM-1.2.6.tar.xz be7c0abdb15cbfd29ac62573c1c82e877f9d4047ad15321e7ea97d1e43d835be $XORG/lib/libSM-1.2.6.tar.xz
fetch libXt-1.3.1.tar.xz e0a774b33324f4d4c05b199ea45050f87206586d81655f8bef4dba434d931288 $XORG/lib/libXt-1.3.1.tar.xz
fetch libXmu-1.2.1.tar.xz fcb27793248a39e5fcc5b9c4aec40cc0734b3ca76aac3d7d1c264e7f7e14e8b2 $XORG/lib/libXmu-1.2.1.tar.xz
fetch libXpm-3.5.17.tar.xz 64b31f81019e7d388c822b0b28af8d51c4622b83f1f0cb6fa3fc95e271226e43 $XORG/lib/libXpm-3.5.17.tar.xz
fetch libXaw-1.0.16.tar.xz 731d572b54c708f81e197a6afa8016918e2e06dfd3025e066ca642a5b8c39c8f $XORG/lib/libXaw-1.0.16.tar.xz
fetch ncurses-6.5.tar.gz 136d91bc269a9a5785e5f9e980bc76ab57428f604ce3e5a5a90cebc767971cc6 https://ftpmirror.gnu.org/ncurses/ncurses-6.5.tar.gz https://ftp.gnu.org/gnu/ncurses/ncurses-6.5.tar.gz
fetch emacs-30.1.tar.gz 54404782ea5de37e8fcc4391fa9d4a41359a4ba9689b541f6bc97dd1ac283f6c https://ftpmirror.gnu.org/emacs/emacs-30.1.tar.gz https://ftp.gnu.org/gnu/emacs/emacs-30.1.tar.gz

extract(){
    local archive=$1 dir=$2
    if [[ ! -d "$ROOT_DIR/src/$dir" ]]; then
        mkdir -p "$ROOT_DIR/src"
        tar -C "$ROOT_DIR/src" -xf "$archive"
    fi
}

export PATH="$CANON/bin:$HOST/bin:/usr/bin:/bin"
export PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig:$PREFIX/share/pkgconfig"
export PKG_CONFIG_SYSROOT_DIR="$SYSROOT"
export ACLOCAL_PATH="$PREFIX/share/aclocal"
export PKG_CONFIG="$HOST/bin/pkgconf"
CFLAGS='-O2 -march=x86-64 -mtune=generic -mno-avx -fno-pie -fno-pic -fno-strict-aliasing'
LDFLAGS='-static -no-pie -Wl,-z,separate-code'

extract pkgconf-2.3.0.tar.xz pkgconf-2.3.0
if [[ ! -x $HOST/bin/pkgconf ]]; then
    (cd "$ROOT_DIR/src/pkgconf-2.3.0" && ./configure --prefix="$HOST" && make -j8 && make install) >"$ROOT_DIR/logs/pkgconf.log" 2>&1
fi

install_proto(){
    extract xorgproto-2024.1.tar.xz xorgproto-2024.1
    if [[ ! -f $PREFIX/share/pkgconfig/xproto.pc ]]; then
        (cd "$ROOT_DIR/src/xorgproto-2024.1" && ./configure --prefix=/usr/local --disable-legacy && make -j8 install DESTDIR="$SYSROOT") >"$ROOT_DIR/logs/xorgproto.log" 2>&1
    fi
    extract xcb-proto-1.17.0.tar.xz xcb-proto-1.17.0
    if [[ ! -f $PREFIX/lib/pkgconfig/xcb-proto.pc ]]; then
        (cd "$ROOT_DIR/src/xcb-proto-1.17.0" && PYTHON=python3 ./configure --prefix=/usr/local && make -j8 install DESTDIR="$SYSROOT") >"$ROOT_DIR/logs/xcbproto.log" 2>&1
    fi
}

build_lib(){
    local archive=$1 dir=$2; shift 2
    extract "$archive" "$dir"
    local stamp="$SYSROOT/.built-$dir"
    if [[ ! -f $stamp ]]; then
        (cd "$ROOT_DIR/src/$dir" && ./configure --prefix=/usr/local --disable-shared --enable-static CC="$CC" CFLAGS="$CFLAGS" LDFLAGS="$LDFLAGS" "$@" && make -j8 && make install DESTDIR="$SYSROOT") >"$ROOT_DIR/logs/$dir.log" 2>&1
        find "$PREFIX/lib" -name '*.la' -delete
        touch "$stamp"
    fi
}

install_proto
find "$PREFIX/lib" -name '*.la' -delete 2>/dev/null || true
build_lib libXau-1.0.12.tar.xz libXau-1.0.12
build_lib libXdmcp-1.1.5.tar.xz libXdmcp-1.1.5
build_lib libxcb-1.17.0.tar.xz libxcb-1.17.0 PYTHON=python3
build_lib xtrans-1.6.0.tar.xz xtrans-1.6.0
extract libX11-1.8.12.tar.xz libX11-1.8.12
if [[ ! -f $SYSROOT/.built-libX11-1.8.12 ]]; then
    (cd "$ROOT_DIR/src/libX11-1.8.12" && ./configure --prefix=/usr/local --disable-shared --enable-static --disable-secure-rpc --without-launchd --datadir=/usr/local/share CC="$CC" CFLAGS="$CFLAGS" LDFLAGS="$LDFLAGS" && make -j8 && make install DESTDIR="$SYSROOT") >"$ROOT_DIR/logs/libX11-1.8.12.log" 2>&1
    find "$PREFIX/lib" -name '*.la' -delete
    touch "$SYSROOT/.built-libX11-1.8.12"
fi
build_lib libXext-1.3.6.tar.xz libXext-1.3.6
build_lib libICE-1.1.2.tar.xz libICE-1.1.2
build_lib libSM-1.2.6.tar.xz libSM-1.2.6 --without-libuuid
build_lib libXt-1.3.1.tar.xz libXt-1.3.1
build_lib libXmu-1.2.1.tar.xz libXmu-1.2.1
# libXpm's optional sxpm utility invokes xgettext even with nls disabled.
# Emacs needs only the library and public headers, so build/install those
# subdirectories directly rather than patching upstream or requiring gettext.
extract libXpm-3.5.17.tar.xz libXpm-3.5.17
if [[ ! -f $SYSROOT/.built-libXpm-3.5.17 ]]; then
    (cd "$ROOT_DIR/src/libXpm-3.5.17" &&       ./configure --prefix=/usr/local --disable-shared --enable-static --disable-nls CC="$CC" CFLAGS="$CFLAGS" LDFLAGS="$LDFLAGS" &&       make -j8 -C src && make -C src install DESTDIR="$SYSROOT" && make -C include install DESTDIR="$SYSROOT" &&       /usr/bin/install -c -m 644 xpm.pc "$PREFIX/lib/pkgconfig/xpm.pc") >"$ROOT_DIR/logs/libXpm-3.5.17.log" 2>&1
    find "$PREFIX/lib" -name '*.la' -delete
    touch "$SYSROOT/.built-libXpm-3.5.17"
fi
build_lib libXaw-1.0.16.tar.xz libXaw-1.0.16
ln -sfn libXaw7.a "$PREFIX/lib/libXaw.a"

extract ncurses-6.5.tar.gz ncurses-6.5
if [[ ! -f $PREFIX/lib/libncurses.a ]]; then
    mkdir -p "$ROOT_DIR/build-ncurses"
    (cd "$ROOT_DIR/build-ncurses" && "$ROOT_DIR/src/ncurses-6.5/configure" --prefix=/usr/local --without-shared --with-normal --without-debug --without-ada --without-cxx --without-progs --without-tests --without-manpages --disable-database --with-fallbacks=xterm,xterm-256color,vt100,linux CC="$CC" CFLAGS="$CFLAGS" LDFLAGS="$LDFLAGS" && make -j8 && make install DESTDIR="$SYSROOT") >"$ROOT_DIR/logs/ncurses.log" 2>&1
fi

extract emacs-30.1.tar.gz emacs-30.1
mkdir -p "$ROOT_DIR/build-emacs"
if [[ ! -x $ROOT_DIR/build-emacs/src/emacs || ! -f $ROOT_DIR/build-emacs/src/emacs.pdmp ]]; then
    (cd "$ROOT_DIR/build-emacs" && \
      "$ROOT_DIR/src/emacs-30.1/configure" --prefix=/usr/local --with-x --with-x-toolkit=lucid --without-all \
        --x-includes=/usr/local/include --x-libraries=/usr/local/lib \
        --without-xim --without-xdbe --without-xinput2 --without-gpm --without-dbus \
        --without-gsettings --without-selinux --without-gnutls --without-zlib --without-modules \
        --without-threads --without-native-compilation --without-tree-sitter \
        --without-file-notification --without-sound --disable-acl --disable-xattr \
        --disable-largefile --with-pdumper=yes --with-dumping=pdumper --disable-build-details \
        CC="$CC" CFLAGS="$CFLAGS" LDFLAGS="$LDFLAGS" \
        LIBS="-L/usr/local/lib -lXmu -lXpm -lXt -lSM -lICE -lXext -lX11 -lxcb -lXau -lXdmcp" && \
      make -j8 LIBXMU='-lXmu -lXpm' XCB_LIBS='-lX11-xcb -lxcb -lXau -lXdmcp' XSHAPE_LIBS='-lxcb-shape -lxcb -lXau -lXdmcp') \
      >"$ROOT_DIR/logs/emacs.log" 2>&1
fi

"$CC" $CFLAGS -o "$ROOT_DIR/xdemo" "$REPO/userspace/xdemo.c"   $("$PKG_CONFIG" --cflags xcb) $LDFLAGS $("$PKG_CONFIG" --static --libs xcb)
cp "$ROOT_DIR/xdemo" "$REPO/build/x11/xdemo"
rm -rf "$REPO/build/x11/sysroot" "$REPO/build/x11/src"
ln -s "$ROOT_DIR/sysroot" "$REPO/build/x11/sysroot"
ln -s "$ROOT_DIR/src" "$REPO/build/x11/src"

mkdir -p "$REPO/build/emacs"
cp "$ROOT_DIR/build-emacs/src/emacs" "$REPO/build/emacs/emacs"
cp "$ROOT_DIR/build-emacs/src/emacs.pdmp" "$REPO/build/emacs/emacs.pdmp"
ln -sfn "$ROOT_DIR/src/emacs-30.1" "$REPO/build/emacs-src"
printf 'emacs %s\nemacs.pdmp %s\n' "$(sha256sum "$REPO/build/emacs/emacs" | cut -d' ' -f1)" "$(sha256sum "$REPO/build/emacs/emacs.pdmp" | cut -d' ' -f1)" > "$REPO/build/emacs/SHA256SUMS"
