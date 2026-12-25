# OpenUI 3D

`openui3d` is a native Ring-3 OpenUI Lang 3D scene renderer. It parses a bounded OpenUI-style scene program, builds procedural meshes every animation frame, rasterizes them into a 480 × 270 kui window, and presents interactive overlay controls. It does not use TypeScript, three.js, WebGL, a DOM, Node, or a browser.

The component names, positional component signatures, material names, repeat/group/exploded-view ideas, callout concepts, and sample-scene structure are adapted from the MIT-licensed `@openuidev/threejs-lang` reference. The implementation and mesh/rasterizer code in kui are native C. See `assets/openui3d/THREEJS-LANG-MIT`.

## Run

```text
openui3d
openui3d /path/to/scene.oui
openui3d --check /path/to/scene.oui /tmp/frame.ppm
openui3d --backend cpu
```

With no file, the app loads `/usr/share/openui3d/desk-fan.oui`, `heat-pump.oui`, and `primitives.oui`. **N** switches scenes. **Tab** moves keyboard focus through overlay controls; **Enter** activates the focused control and the arrow keys adjust sliders or choices while focus is active. Drag or use the arrow keys to orbit, scroll the mouse wheel or press **+** and **-** to zoom, **Space** pauses, **W** toggles wireframe when the scene exports `$wire`, **R** resets the view, and **Esc** or **Q** exits. Clickable parts highlight and run their `onClick` action.

`--check` is the deterministic validation path. It parses and renders without opening a kui window, prints statement/triangle/object/control counts, and can write a binary PPM reference frame.

`--backend intel-mtl` is a deliberately small integration hook for the separate native Intel GPU workstream. In this build it prints that no in-guest backend is registered and falls back to the CPU rasterizer. The CPU backend is the default and the only backend verified by `make check-openui-3d`; no Intel GPU acceleration claim is made without hardware evidence.

## Scene language

A program is a sequence of OpenUI-style assignments. `root` is the display root. Statements may use strings, numbers, booleans, null, arrays, objects, `$variables`, identifiers and forward references, unary/binary arithmetic, comparisons, `&&`, `||`, ternaries, member access, indexing, `Action([...])`, `@Set($name, value)`, and `@Reset($name, ...)`.

```text
$speed = 1.2
root = Stack([
  Figure("Fan", [rotor], {tilt: 12}),
  Card("Controls", [Slider("speed", 0, 4, .05, $speed, "Rotor speed")])
])
blade = Extrude([[0, -.04], [.25, -.07], [.3, .02], [0, .04]], .025,
                [0, 0, 0], "paint:#5eb2d9", {name: "blade"})
rotor = Repeat(blade, 5, {ring: {radius: .1, axis: "z"}}, [0, .2, 0], {spin: $speed})
```

Implemented components:

- **Scene structure:** `Figure`/`Scene`, `Group`, `Repeat`.
- **Meshes:** `Box`, `Sphere`, `Cyl`, `Cone`, `Torus`, `Plane`, `Tube`, `Lathe`, `Extrude`.
- **Callouts and motion:** `Label`, `Note`, `Badge`, `Arrow3D`, `Flow`.
- **Overlay structure/display:** `Stack`, `Row`, `Column`, `Card`, `Form`, `Text`, `Title`, `Tag`, `Metric`.
- **Overlay controls:** `Slider`, `Toggle`/`Switch`, `Button`, `Select`, `Tabs`.

The dialect intentionally remains bounded. `Table`, `Col`, `Input`, `Paper`, sketch nodes, photos, host queries, mutations, streaming partial parse recovery, and OpenUI's full desktop component contracts are outside this userspace dialect. Unknown display components are ignored rather than executing host actions. `@Syscall`, `@Run`, `@ToAssistant`, and network/tool actions are not implemented in `openui3d`.

## Mesh and options conventions

Positions use metres with y up. Most mesh signatures follow the reference component conventions:

```text
Box(size, at, mat, options, onClick)
Sphere(radius, at, mat, options, onClick)
Cyl(radius, height, at, mat, options, onClick)
Torus(radius, tube, at, mat, options, onClick)
Plane(size, at, mat, options, onClick)
Tube(points, radius, at, mat, options, onClick)
Extrude(outline, depth, at, mat, options, onClick)
Group(children, at, options, onClick)
Repeat(part, count, layout, at, options)
```

Useful options include `rotate` in degrees, `scale`, `hidden`, `pulse`, `outline`, `name`, `axis`, `rTop`, `segments`, `spin`, `spinAxis`, `explode`, and `opacity`. Materials are `alu`, `steel`, `chrome`, `black`, `plastic`, `rubber`, `glass`, `gold`, `copper`, `ceramic`, `paint:#rrggbb`, `glow:#rrggbb`, `wire:#rrggbb`, or `ghost[:#rrggbb]`. Expressions may choose material strings dynamically.

## Renderer

The CPU path includes a perspective orbit camera, transform hierarchy, procedural mesh generation, near-plane clipping, backface culling, a floating-point depth buffer, perspective-correct Gouraud interpolation, two-light diffuse shading, specular highlights, transparent blending, wireframe rendering, screen-space picking for hover/click, animated flow particles, viewport-constrained labels, HUD, and overlay hit testing. Zoom responds to both mouse-wheel deltas delivered through `kui_poll_window` and the **+** / **-** keys. Mesh and pixel storage use fixed preallocated arenas; the animation loop does not allocate per frame. Interactive rendering is paced at 60 FPS for capture; the HUD shows `presented/headroom FPS triangles`, where headroom is estimated from measured CPU render cycles rather than claimed as a guaranteed uncapped frame rate. The desktop window title is synchronized as `OpenUI 3D — scene` through the kui surface title ABI.

Current simplifications are deliberate: shadows are represented by scene composition and dark contact-colored geometry rather than a shadow map, text uses kui's 8 × 16 bitmap font, `Select`/`Tabs` cycle choices on click rather than opening a popup, and transparent surfaces use a single unsorted pass. Triangle storage is capped at 24,576 triangles per frame and overflows are reported by `--check`.

## Verification

```sh
python3 scripts/test-openui3d.py       # host parser/reference checks
make check-openui-3d                    # final ISO, QEMU interaction and framebuffer checks
```

The QEMU test launches from Terminal, captures animation, orbit, mouse-wheel zoom, slider, toggle, part-click, scene-switch and clean-exit evidence under `build/openui-3d/`.
