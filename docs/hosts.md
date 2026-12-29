# Run OpenUI outside kui

Use trusted local `.oui` files. Run the commands in the repository root. For an editor preview, see [OpenUI mode for GNU Emacs](../openui-emacs/README.md).

## Run a window in a libretro frontend

The `openui-libretro` workspace member renders trusted local `.oui` programs with kui's Compact controls. The Python host uses `build/se98.rgba` for icons. Other frontends can load this file from their system directory. Packing requires ImageMagick. It sends a 640×480 software framebuffer at 60 Hz. On Linux, build it and run the Python standard-library host from the repository root.

```sh
mkdir -p build
python3 scripts/pack-se98.py build/se98.rgba
cargo build --locked --release -p openui-libretro
python3 openui-libretro/host.py target/release/libopenui_libretro.so --check
python3 openui-libretro/host.py target/release/libopenui_libretro.so openui-libretro/practice.oui --frames 60 --out build/practice
```

In [Ten tries](../openui-libretro/practice.oui), name a drill and record hits and misses. After ten attempts, **Log set** updates the session counter and best score. The practice cue stays on screen for the next set.

`--check` drives the sample for 26 frames, writes a PNG per frame under `build/libretro/` and compares rendered pixels with known frames. The second invocation captures 60 idle frames. For RetroArch (tested headlessly with 1.22.2 and SDL2), run `retroarch -L target/release/libopenui_libretro.so openui-libretro/practice.oui`.

**Up / Down** or **Tab / Shift+Tab** moves focus and scrolls it into view. **A / Enter** activates a button, toggle or tab. **Left / Right** adjusts a slider or moves the caret. Type directly into a focused bound `TextField` or `Input`. **L / R** or **Page Up / Page Down** scrolls by a viewport with 32 pixels of overlap and clears focus.

`@Set` and `@Reset` edit local variables. `@Run` can call a named `Mutation("retro.increment", {})` to increment the session counter, read by `Query("retro.count", {}, 0)`. Resetting or unloading the core clears the session. Unknown queries use their defaults. Other mutations, kernel declarations, direct `@Syscall` and desktop or assistant actions have no effect. There is no network or saved state.

## OpenUI in Lua 5.4

The [Lua host](../openui-lua/run.lua) runs complete local OpenUI programs without Rust, FFI or C modules. Its [language modules](../openui-lua/vendor/README.md) reuse Paul Hrimiuc's MIT-licensed openui-lua. A shared cell layout drives a 48×14 terminal and a 32×9 grid on the smaller kui surface.

```sh
lua5.4 openui-lua/run.lua openui-lua/samples/practice.oui
lua5.4 openui-lua/run.lua openui-lua/samples/reading.oui --ascii
lua5.4 openui-lua/run.lua openui-lua/samples/pomodoro.oui
lua5.4 openui-lua/run.lua openui-lua/samples/ledger.oui --ascii
lua5.4 openui-lua/run.lua openui-lua/samples/practice.oui --surface > /tmp/practice.xrgb
lua5.4 openui-lua/test.lua
```

For **Ten flashcards**, use ten cards from your own deck. Mark each **Got it** or **Again** and set the misses aside. **Retry pile** counts just those cards in the next round. **Reading plan** calculates today's target from the page count, days left including today, and last page read. **Log today** advances to that target and subtracts one day. **Pomodoro** runs a 25-minute focus block: **Tick 5 min** advances the clock five minutes at a press, **Start** and **Pause** flip the status, **Lap** records the clock in the Block field and counts laps, and **Restart** clears the block. **Time ledger** adds 25-minute blocks, charges them at 20 or 60 per hour, and only moves **Running** minutes into **Settled** when you press **Keep**. **Discard** drops the running blocks. Every sample keeps state only for the session.

For keyboard input in a POSIX terminal at least 49 columns by 16 rows, use this subshell to restore the terminal on exit. **Tab / Shift+Tab** or **Down / Up** moves focus. Type into a field, use **Backspace** to erase, **Enter** to activate, **Page Up / Page Down** to scroll and **Ctrl-Q** to quit.

```sh
( saved=$(stty -g) || exit 1
  trap 'stty "$saved"' EXIT
  stty -icanon -echo -ixon min 1 time 0
  lua5.4 openui-lua/run.lua openui-lua/samples/practice.oui --interactive )
```

The terminal emits 24-bit SGR and box drawing. `--ascii` emits plain text. Content and editing use printable ASCII, with unsupported glyphs shown as `?`. The raw surface matches [kui_frame](../userspace/kui.h) at 256×144, little-endian XRGB8888, 1,024 bytes per row and 147,456 bytes total. A C host can copy the Lua byte string into a frame and call `kui_present`. There is no Lua interpreter in the guest image.

This subset supports windows, cards, rows, columns, text, stats, progress, bound fields, toggles, buttons, scalar state, expressions and local `@Set` / `@Reset` actions. No streaming repair, tool calls or kernel effects. Limits are 32,768 source bytes, 256 statements, depth 24 and 2,048 nodes. Errors use zero-based byte offsets. The [broken sample](../openui-lua/samples/broken.oui) reports `unexpected-token @byte 30`.
