#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
bash scripts/build-tools.sh
mkdir -p build/tools build/python
cd build/tools
exec 9>.python-build-lock
flock 9

version=3.11.18
sum=9120e0a653868f6e3698d36cdd99e5a58903ec9469e448f21d98f7b16d8fa290
zsum=9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23
stamp=.kui-python-3.11.18-v5
out=../python
mkdir -p "$out"
if [[ -f $out/$stamp && -x $out/python3 && -f $out/python311.zip && -f $out/python-os.py ]]; then
    exit 0
fi

# The pinned SHA-256 is the only trust anchor, so independent mirrors are
# interchangeable: each candidate is verified after download and a mismatch
# or outage just moves to the next one. Every fallback below was confirmed
# byte-identical to the pinned archive when it was added; the retired
# MacPorts URL 404'd permanently and was no fallback at all.
fetch(){
    local name=$1 sum=$2; shift 2
    if ! test -f "$name" || ! echo "$sum  $name" | sha256sum -c --status; then
        for url; do
            for attempt in 1 2 3; do
                if curl --connect-timeout 8 --max-time 240 -fsSL "$url" -o "$name.part" &&
                    echo "$sum  $name.part" | sha256sum -c --status; then
                    mv "$name.part" "$name"
                    return
                fi
                sleep $((attempt * 2))
            done
        done
        echo "Could not obtain verified $name" >&2; exit 1
    fi
}
fetch "Python-$version.tar.xz" "$sum" \
    "https://www.python.org/ftp/python/$version/Python-$version.tar.xz" \
    "https://ftp.nluug.nl/pub/languages/python/python/$version/Python-$version.tar.xz" \
    "https://mirrors.aliyun.com/python-release/source/Python-$version.tar.xz"
fetch zlib-1.3.1.tar.gz "$zsum" \
    https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz \
    https://zlib.net/fossils/zlib-1.3.1.tar.gz

# musl-gcc is a spec-file wrapper around the host gcc. On Debian/Ubuntu the
# driver's baked-in answer to --print-multiarch is the glibc tuple
# x86_64-linux-gnu even while compiling for musl, and CPython's configure
# aborts when that mismatches the detected x86_64-linux-musl platform
# triplet. Report the truth about the target through a thin wrapper.
cat > "$PWD/musl-cc" <<EOF
#!/bin/sh
for arg in "\$@"; do
    case "\$arg" in
    --print-multiarch|-print-multiarch) echo x86_64-linux-musl; exit 0;;
    esac
done
exec $PWD/sdk/bin/musl-gcc "\$@"
EOF
chmod +x "$PWD/musl-cc"
cc=$PWD/musl-cc
isa="-march=x86-64 -mtune=generic -mno-avx"
deps=$PWD/python-deps
if ! test -f "$deps/lib/libz.a" || ! test -f "$deps/include/zlib.h"; then
    rm -rf zlib-1.3.1 python-zlib-build "$deps"
    tar xf zlib-1.3.1.tar.gz
    mkdir python-zlib-build "$deps" "$deps/lib" "$deps/include"
    (cd python-zlib-build
     CC="$cc" CFLAGS="-O2 $isa -fno-pie -fno-pic" ../zlib-1.3.1/configure --static --prefix="$deps"
     make -j2 libz.a
     cp libz.a "$deps/lib/"
     cp ../zlib-1.3.1/zlib.h zconf.h "$deps/include/") >python-zlib.log 2>&1
fi

src=Python-$version
if ! test -f "$src/Makefile"; then
    rm -rf "$src"
    tar xf "Python-$version.tar.xz"
fi
(
    cd "$src"
    cat > Modules/Setup.local <<SETUP
*static*
array arraymodule.c
_asyncio _asynciomodule.c
_bisect _bisectmodule.c
_contextvars _contextvarsmodule.c
_csv _csv.c
_heapq _heapqmodule.c
_json _json.c
_lsprof _lsprof.c rotatingtree.c
_opcode _opcode.c
_pickle _pickle.c
_queue _queuemodule.c
_random _randommodule.c
_statistics _statisticsmodule.c
_struct _struct.c
_typing _typingmodule.c
_zoneinfo _zoneinfo.c
audioop audioop.c
_decimal _decimal/_decimal.c
_blake2 _blake2/blake2module.c _blake2/blake2b_impl.c _blake2/blake2s_impl.c
pyexpat pyexpat.c
_elementtree _elementtree.c
math mathmodule.c
cmath cmathmodule.c
_datetime _datetimemodule.c
binascii binascii.c \$(MODULE_BINASCII_CFLAGS) $deps/lib/libz.a
zlib zlibmodule.c -I$deps/include $deps/lib/libz.a
_md5 md5module.c
_sha1 sha1module.c
_sha256 sha256module.c
_sha512 sha512module.c
_sha3 _sha3/sha3module.c
fcntl fcntlmodule.c
grp grpmodule.c
mmap mmapmodule.c
_posixsubprocess _posixsubprocess.c
resource resource.c
select selectmodule.c
_socket socketmodule.c
termios termios.c
unicodedata unicodedata.c
SETUP
    # pkg-config otherwise discovers the host's shared-only libb2. kui needs
    # the vendored BLAKE2 code in a fully static binary.
    if test -f Makefile && { grep -q '^MODULE__BLAKE2_LDFLAGS=-lb2' Makefile || grep -q '^#define HAVE_LIBB2 1$' pyconfig.h; }; then
        make clean || true
        rm -f Makefile
    fi
    if ! test -f Makefile; then
        ./configure --with-pkg-config=no --prefix=/ --exec-prefix=/ --disable-shared --disable-test-modules \
          --without-readline --with-ensurepip=no \
          CC="$cc" CPPFLAGS="-I$deps/include" \
          CFLAGS="-Os $isa -fno-pie -fno-pic -fno-strict-aliasing" \
          LDFLAGS="-static -no-pie -Wl,-z,separate-code -L$deps/lib"
    fi
    ! grep -q '^#define HAVE_LIBB2 1$' pyconfig.h
    ! grep -q '^MODULE__BLAKE2_LDFLAGS=-lb2' Makefile
    make -j4 python
    make pybuilddir.txt
) >python-build.log 2>&1 || {
    tail -80 python-build.log >&2
    exit 1
}

strip -o "$out/python3" "$src/python"
cp "$src/LICENSE" "$out/Python-LICENSE"
cp "$src/Lib/os.py" "$out/python-os.py"
cp zlib-1.3.1/LICENSE "$out/zlib-LICENSE"
cp "$src/Modules/expat/COPYING" "$out/expat-LICENSE"
cp "$src/Modules/_sha3/LICENSE" "$out/sha3-LICENSE"
sed -n '1,31p' "$src/Modules/_decimal/libmpdec/mpdecimal.c" > "$out/mpdecimal-LICENSE"
sed -n '1,16p' "$src/Modules/_blake2/impl/blake2b.c" > "$out/blake2-LICENSE"
python3 - "$src/Lib" "$out/python311.zip" <<'PY'
from pathlib import Path
import sys
import zipfile

root = Path(sys.argv[1])
out = Path(sys.argv[2])
skip = {"test", "idlelib", "tkinter", "turtledemo", "ensurepip"}
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
    count = 0
    for path in sorted(p for p in root.rglob("*") if p.is_file()):
        rel = path.relative_to(root)
        if rel.parts[0] in skip or rel.name == "turtle.py" or "__pycache__" in rel.parts:
            continue
        archive.write(path, rel.as_posix())
        count += 1
    generated = sorted((root.parent / "build").glob("lib.*-3.11/_sysconfigdata_*.py"))
    if len(generated) != 1:
        raise SystemExit(f"expected one generated sysconfigdata module: {generated}")
    archive.write(generated[0], generated[0].name)
    count += 1
if count < 750:
    raise SystemExit(f"python311.zip is unexpectedly small: {count} files")
if out.stat().st_size > 8 * 1024 * 1024:
    raise SystemExit("python311.zip exceeds the 8 MiB module budget")
print(f"packaged {count} standard-library files in {out.stat().st_size} bytes")
PY

rm -rf "$out/smoke"
mkdir -p "$out/smoke/bin" "$out/smoke/lib/python3.11/lib-dynload"
cp "$out/python3" "$out/smoke/bin/python3"
cp "$out/python311.zip" "$out/smoke/lib/python311.zip"
printf 'Static CPython has no extension modules.\n' > "$out/smoke/lib/python3.11/lib-dynload/README"
PYTHONPATH= "$out/smoke/bin/python3" - <<'PY'
import decimal, hashlib, io, json, math, os, pathlib, plistlib, re, socket, subprocess, sys, sysconfig, time, xml.etree.ElementTree, zoneinfo, zlib
assert sys.version_info[:3] == (3, 11, 18)
assert any(p.endswith("/lib/python311.zip") for p in sys.path)
assert json.__file__.endswith("python311.zip/json/__init__.py"), json.__file__
assert json.loads(json.dumps({"x": [1, 2]}))["x"] == [1, 2]
assert re.fullmatch(r"py\w+", "python") and math.isclose(math.sqrt(9), 3)
assert pathlib.Path("/home").is_absolute() and zlib.crc32(b"kui") == 3722815900
assert hashlib.blake2s(b"kui").hexdigest() == "898a9287ec3600077540bfc988df73d456be0b43b537dd39bcd4689de5de4594"
assert decimal.Decimal("0.1") + decimal.Decimal("0.2") == decimal.Decimal("0.3")
assert xml.etree.ElementTree.fromstring("<a>k</a>").text == "k"
assert plistlib.loads(plistlib.dumps({"x": [1, 2]}))["x"] == [1, 2]
assert sysconfig.get_config_var("VERSION") == "3.11" and zoneinfo.ZoneInfo is not None
print("static python smoke ok")
PY
rm -rf "$out/smoke"
(cd "$out" && sha256sum python3 python311.zip > SHA256SUMS)
touch "$out/$stamp"
printf 'python3: %s bytes; stdlib zip: %s bytes\n' \
  "$(stat -c %s "$out/python3")" "$(stat -c %s "$out/python311.zip")"
