#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
bash scripts/gpu-assets.sh host
out=build/gpu
exec 9>"$out/.renderer-lock"
flock 9
renderer=$out/renderer
flags=()
if [[ ${KUI_GPU_PROFILE:-0} == 1 ]]; then
    renderer=$out/renderer-profile
    flags=(-DKUI_GPU_PROFILE)
fi
if [[ -x $renderer ]] && ! find gpu scripts/build-gpu.sh scripts/gpu-assets.sh -type f -newer "$renderer" | grep -q .; then exit 0; fi
glslangValidator -V --vn compose -o "$out/compose.spv.h" gpu/compose.comp
python3 - <<'PY'
from pathlib import Path
folder=Path("build/gpu")
with (folder / "light.h").open("w") as f:
    for ext in ("vert","frag"):
        source=(folder / "glmark2-2023.01/data/shaders" / ("light-basic."+ext)).read_text()
        f.write('constexpr char '+ext+'[] = R"glsl('+source+')glsl";\n')
PY
c++ -std=c++17 -O2 -Wall -Wextra -Wno-missing-field-initializers -I"$out" \
    -I"$out/Vulkan-Headers-1.4.321/include" "${flags[@]}" gpu/renderer.cpp -o "$renderer.new" -lEGL -lGLESv2 -lvulkan
mv "$renderer.new" "$renderer"
