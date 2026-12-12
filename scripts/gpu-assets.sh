#!/usr/bin/env bash
# Pinned upstream benchmark and optional host renderer headers.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build/gpu
cd build/gpu
exec 9>.lock
flock 9
fetch() {
    local name=$1 sum=$2 url=$3 dir=$4
    if ! echo "$sum  $name" | sha256sum --check --status 2>/dev/null; then
        curl -fLsS --retry 2 --max-time 120 "$url" -o "$name.part"
        echo "$sum  $name.part" | sha256sum --check --status
        mv "$name.part" "$name"
    fi
    if [[ ! -f "$dir/.complete" ]]; then
        tar -xzf "$name"
        touch "$dir/.complete"
    fi
}
fetch glmark.tar.gz 8fece3fc323b643644a525be163dc4931a4189971eda1de8ad4c1712c5db3d67 \
    https://codeload.github.com/glmark2/glmark2/tar.gz/refs/tags/2023.01 glmark2-2023.01
if [[ ${1:-} == host ]]; then
    fetch headers.tar.gz 7c1874f9186d9e7d5245e279cdccaa77a66ed8f52871b428630aeb771dc7623c \
        https://codeload.github.com/KhronosGroup/Vulkan-Headers/tar.gz/refs/tags/v1.4.321 Vulkan-Headers-1.4.321
fi
