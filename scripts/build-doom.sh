#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

OUT="${1:-build/doom/doom.elf}"
BUILD=build/doom
CACHE="$BUILD/cache"
SRC="$BUILD/src"
mkdir -p "$CACHE" "$(dirname "$OUT")"
exec 9>"$BUILD/.build-lock"
flock 9

ENGINE_URL="https://github.com/ozkl/doomgeneric/archive/e257a09527062bfb986b6e5e0780839b6cbd5b71.tar.gz"
ENGINE_SHA="26f8f60daa6c6e4d3c01e5eac9fb700d592dede803d13ac848154ff356b2a2e7"
# Chocolate Doom's GPLv2-or-later source for the WAD checksum module.
CHECKSUM_URL="https://raw.githubusercontent.com/chocolate-doom/chocolate-doom/4ffeb43fb33f5899f1aaf2b4bae484d2a3d71211/src/sha1.c"
CHECKSUM_SHA="62f926706ed923f05c4cec67a3de5c14e999de48d6905b01d491290429ebcbac"
WAD_URL="https://deb.debian.org/debian/pool/non-free/d/doom-wad-shareware/doom-wad-shareware_1.9.fixed.orig.tar.gz"
WAD_ARCHIVE_SHA="e02c8b5e01be7373d4c53f82556118e2aaaf8f83fa2af5eee1efadf9c55c4eb1"
WAD_SHA="1d7d43be501e67d927e415e0b8f3e29c3bf33075e859721816f652a526cac771"

fetch() {
  local url="$1" sha="$2" out="$3" tmp
  if [ ! -f "$out" ] || ! printf '%s  %s\n' "$sha" "$out" | sha256sum --check --status; then
    tmp="$out.download"
    rm -f "$tmp"
    curl -fsSL --retry 3 --connect-timeout 15 --max-time 90 -o "$tmp" "$url"
    printf '%s  %s\n' "$sha" "$tmp" | sha256sum --check --status
    mv "$tmp" "$out"
  fi
}

fetch "$ENGINE_URL" "$ENGINE_SHA" "$CACHE/doomgeneric.tar.gz"
fetch "$CHECKSUM_URL" "$CHECKSUM_SHA" "$CACHE/chocolate-doom-sha1.c"
fetch "$WAD_URL" "$WAD_ARCHIVE_SHA" "$CACHE/doom-wad-shareware.tar.gz"

# Use only the exact Episode 1 payload, even if the cache was populated offline.
tar -xOf "$CACHE/doom-wad-shareware.tar.gz" doom-wad-shareware-1.9.fixed/doom1.wad >"$BUILD/doom1.wad"
printf '%s  %s\n' "$WAD_SHA" "$BUILD/doom1.wad" | sha256sum --check --status

cc="$ROOT_DIR/build/tools/sdk/bin/musl-gcc"
fingerprint=$(sha256sum "$CACHE/doomgeneric.tar.gz" "$CACHE/chocolate-doom-sha1.c" \
  assets/doom/doomgeneric-COPYING scripts/build-doom.sh userspace/doom/* userspace/kui.h \
  "$cc" build/tools/sdk/lib/libc.a | sha256sum)
if [[ ! -f "$SRC/doomgeneric/doom.elf" || ! -f "$BUILD/doom-src.tar.gz" ||
      ! -f "$BUILD/.fingerprint" || $(cat "$BUILD/.fingerprint") != "$fingerprint" ]]; then
  rm -rf "$SRC"
  mkdir -p "$SRC"
  tar -xzf "$CACHE/doomgeneric.tar.gz" -C "$SRC" --strip-components=1
  cmp "$SRC/LICENSE" assets/doom/doomgeneric-COPYING
  cp "$CACHE/chocolate-doom-sha1.c" "$SRC/doomgeneric/sha1.c"
  patch -s --fuzz=0 -p1 -d "$SRC" <userspace/doom/kui.patch
  cp userspace/doom/{doomgeneric_kui.c,i_kuisound.c,Makefile.kui} userspace/kui.h "$SRC/doomgeneric/"
  cp userspace/doom/kui.patch scripts/build-doom.sh "$SRC/"
  # Archive before compiling so the source bundle contains no build outputs.
  tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
    -czf "$BUILD/doom-src.tar.gz" -C "$SRC" doomgeneric kui.patch build-doom.sh LICENSE README.md
  make -s -j2 -C "$SRC/doomgeneric" -f Makefile.kui CC="$cc"
  printf '%s\n' "$fingerprint" >"$BUILD/.fingerprint"
fi
cp "$SRC/doomgeneric/doom.elf" "$OUT"
