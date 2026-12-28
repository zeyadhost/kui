<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/kui-wordmark-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/kui-wordmark-light.png">
    <img src="assets/kui-wordmark-light.png" width="320" alt="kui">
  </picture>
</p>

kui is an experimental operating system with a Rust kernel and a desktop for x86-64 PCs and Xbox 360. It reads OpenUI Lang, draws the controls and connects them to kernel data.

[Release v0.5.0](https://github.com/zeyadhost/kui/releases/tag/v0.5.0) · [PC ISO for BIOS and UEFI](https://github.com/zeyadhost/kui/releases/download/v0.5.0/kui-v0.5.0-x86_64.iso) · [Xbox 360 ZIP for XeLL](https://github.com/zeyadhost/kui/releases/download/v0.5.0/kui-v0.5.0-xbox360.zip) · [SHA256SUMS](https://github.com/zeyadhost/kui/releases/download/v0.5.0/SHA256SUMS)

Save your download and `SHA256SUMS` in the same directory. Run `sha256sum -c --ignore-missing SHA256SUMS` and check that the file you downloaded shows `OK`.

## Try v0.5.0

- On **PC**, press **F3**, type `files -g` and use **Ctrl+L** to enter a path. Try **Start → GNU Emacs** for the graphical editor or `mg` for the Terminal editor.
- On **Xbox 360**, follow the [XeLL boot guide](docs/xbox360.md) and try `say hello | upper` in Terminal. The port is experimental. **Writing the USB image erases the target drive.**
- In **Start → Run**, type [`/pulse`](#edit-a-running-vm-task) on PC or `pulse` on Xbox 360. Start the task and switch from 2 Hz to 10 Hz to watch its timing change offline.

The [changelog](CHANGELOG.md#050---2026-12-28) covers all eight pull requests merged since v0.4.0.

### More to try on PC

- Press **F3** and try `cd /home/sketch` with a folder that doesn't exist. Type [`wat`](#ask-wat-about-a-failed-command) to review a fix. Wat's v0.1.7 notebook uses Shantell Sans, Geist Mono and drawn Marks symbols. You choose whether to create the directory and retry.
- Try [`python3`](#run-python-3-in-terminal), edit a file with `mg`, or pipe `seq 100` into [`more`](#unix-command-set). [SSH and SCP](#ssh-into-kui) use public keys and stay off until you start Dropbear.
- Run [`openui3d`](docs/openui-3d.md) to take apart the desk fan, or start [DOOM shareware](#doom-shareware). On the host, [OpenUI mode for GNU Emacs](openui-emacs/README.md) can preview a window. Try the updated [libretro drill](#run-a-window-in-a-libretro-frontend) or the [Lua Pomodoro and Time ledger samples](#openui-in-lua-54).
- In Run, [`/keys`](#save-a-monid-or-nebius-key) sets up direct DeepSeek requests through Nebius or Monid's [Reddit search](#search-reddit-with-monid), [weather planner, compiler help and issue desk](#plan-a-day-look-up-a-compiler-error-or-triage-a-repository). Requests can spend credit.
- The standard ISO includes [Gateway pairing](#openui-gateway) and [receipt printing](#print-a-session-receipt). [Intel 8260 Wi-Fi](#intel-8260-probe-and-experimental-desktop-mode) needs a separate build and tagged home. Use `make desktop-usb` for the UEFI stick or `make wifi-probe` for a custom desktop entry with a tagged NVMe partition. The Wi-Fi window lists up to 64 access points and checks the selected channel against board and firmware limits. **F1** shows where DHCP stopped. After a clean disconnect, press **R** to rescan and enter the passphrase again.

For this build, desktop Wi-Fi and Gateway checks use QEMU/KVM with a simulated radio and a local relay. Printing tests use a local IPP fixture or emulator. The Latitude 5450 still needs a physical Wi-Fi join, a complete Gateway reply and a print on the HP LaserJet M15w.

In v0.2.0, the ISO grew from 5.35 MB to 28.30 MB. Of the 14.75 MB in `/userspace-source`, 9.37 MB is the glmark2 archive with the models. The SDK adds 3.92 MB, the program archive 1.45 MB and Intel firmware 0.32 MB.

## Run from source

Install Rust, QEMU, xorriso, ImageMagick, Python 3, GNU make, binutils, GCC, curl, GNU tar, patch, xz, bzip2, flock and Git. OVMF is optional for UEFI. The first ISO build downloads checksum-pinned musl, BusyBox, TinyCC, glmark2, doomgeneric, Dropbear, mg, CPython and zlib sources plus the DOOM shareware archive. Later builds reuse `build/tools` and `build/doom/cache` until `make clean`. If a tool download fails, the build script removes its partial file before the next attempt.

```sh
rustup target add x86_64-unknown-none
make demo
```

Choose **Start → Examples → Hardware**. Watch the heap graph fill in, then switch to **PCI devices** or **Activity**. The readings come from the running guest. For a local demo, use a fresh home without saved provider credentials. The demo bridge and the offline guest share the [same programs](bridge/examples). A paired guest still sends prompts to its provider.

### Try the desktop examples

| Start → Examples | What to try |
|---|---|
| Synth | Review the speaker registration, then play a note and compare it with concert A. Change the duration or replay the selected pitch. Waveforms appear on PCM devices. |
| Plasma | Approve the canvas module. Pause its two traces, change the phase step and resume. |
| Theme | Preview Fjord across the desktop. Enter keeps it and Esc reverts it. Run `/theme dusk` for the dark palette. |
| Room Mixer | Keep the app and move the output fader. Run `/app edit room-mixer add a balance slider` for stereo balance. A PC speaker has no mixer. |
| Network Watch and Offline Desk | Watch the packet counters and link journal. Offline Desk also changes the desktop on link loss and restores it on reconnect. |
| Stopwatch and Process Rescue | Keep the app and start the timer. In Process Rescue, **Test crash** exercises the restart rule and shows the recovery result. |
| Linux Text Tools | Enter text, choose a transformation and check the process status and output. Run `/linux program` to pass input to the boot-loaded ELF instead. |
| Audio Workspace | Review the Dusk palette, stereo faders and output-device widget together. Run `/setup undo` to revert the setup. |

Use `/widget`, `/widget memory` or `/widget output` in Run to show packets, free heap space or the audio device in the same taskbar slot. `/widget undo` restores the previous definition. **Start → Event Recorder** shows the last ten matching events with timestamps in seconds since boot.

`make check-examples` boots the eleven menu choices in separate QEMU guests with disposable state disks. It saves the captures under `build/examples/`.

### DOOM shareware

Choose **Start → Apps → DOOM shareware** or type `doom` in an idle Terminal. Press **Esc**, choose **New Game → Knee-Deep in the Dead**, then select a difficulty. The native doomgeneric process renders at 320×200. The default Compact window displays it at 640×400.

Quit through the menu or press **F10** and **Y** to return to Terminal. **Ctrl+C** stops the process immediately.

| Input | Action |
|---|---|
| Arrow keys | Move forward/back and turn |
| Ctrl | Fire |
| Space | Open doors, use switches or restart after death |
| Shift | Run while moving |
| Alt + Left/Right, or `,` / `.` | Strafe |
| 1–7 | Select weapon |
| Tab | Automap |
| Esc / Enter / Backspace | Menu open, select and back |
| F10, then Y | Quit |
| Mouse motion over the focused game client | Turn horizontally, move forward/back vertically |
| Left / right / middle mouse button | Fire / strafe modifier / move forward |

The pointer must stay inside the focused game window. There is no pointer capture or vertical mouse look. The game receives physical key presses and releases from PS/2 and USB keyboards.

`make run` and `make demo` provide Intel HD Audio in QEMU. The game mixes sound effects at 48 kHz in stereo. There is no music synthesizer. Without a supported HD Audio device, play continues silently.

The build verifies SHA-256 hashes for the [doomgeneric source](https://github.com/ozkl/doomgeneric/tree/e257a09527062bfb986b6e5e0780839b6cbd5b71), [Chocolate Doom's GPLv2-or-later checksum module](https://github.com/chocolate-doom/chocolate-doom/commit/4ffeb43fb33f5899f1aaf2b4bae484d2a3d71211), the Debian shareware archive and the extracted Episode 1 `doom1.wad`. The ISO includes that WAD, the patched GPL engine source, build instructions and separate notices under `/usr/share/doom/`. See [the distribution notes](assets/doom/README.txt) and [build script](scripts/build-doom.sh). No game data is tracked in Git.

`make check-doom` boots the production ISO in QEMU, uses both launch paths and checks the menus, E1M1 status bar, movement, turning, strafing, running, keyboard and mouse fire, a door, normal quit and Ctrl+C. It validates recorded stereo PCM and saves screenshots and `doom.wav` under `build/doom-check/`. QEMU uses KVM when available. Force software emulation with `KUI_TCG=1 make check-doom`, which saves to `build/doom-check-tcg/`.

On normal exit Terminal reports successful frame submissions per second of guest monotonic time, including menus. The game simulation runs at 35 ticks per second.

### Edit a running VM task

Type `/pulse` in Run. This local [OpenUI program](bridge/examples/pulse.oui) works offline. Press **Right** to review the second change, then **Enter** to load the interval module and schedule the pulse task. **Esc** discards both. The module measures elapsed timer ticks between calls. The desktop samples its result once a second.

[![Pulse asking for permission to pause a running VM task in QEMU](assets/pulse/review.png)](assets/pulse/fast.png)

Choose **Pause** and approve it. The call count holds steady. Choose **Resume**, then **10 Hz**, approving each change. Compare the last interval with the [10 Hz capture](assets/pulse/fast.png). The target is approximate because the desktop polls tasks. A pause counts towards the next measured interval. **Stop** removes the schedule and leaves the module loaded. Reopening the same approved patch in this boot never reinstalls it.

`Query("sys.tasks", {}, null, 1)` returns parallel arrays of names, modules, target rates (`hz`), pause flags (`paused`) and call counts (`runs`). For one task, check `present` before reading its fields.

```text
root = Window("Pulse control", 480, 200, [status, control])
task = Query("sys.task", {name: "pulse"}, null, 1)
status = Text(task.present ? task.runs + " calls" : "No pulse task")
pause = Mutation("task.pause", {name: "pulse"})
control = task.present && !task.paused ? Button("Pause", @Run(pause)) : null
```

Every `task.pause`, `task.resume`, `task.rate` (integer `hz` from 1 to 100), `task.stop` and `pit.set_hz` (20 to 1000) needs a fresh native approval through either `@Run` or `@Syscall`. A rejected edit cancels the remaining actions. A task or module replacement invalidates an open review. These changes last until reboot. They affect kui's bytecode scheduler or system timer. The interface exposes no raw kernel memory, native code loading or disk writes.

Run `python3 scripts/check-pulse.py` after `make iso` for the QEMU keyboard and framebuffer checks. Captures go to `build/pulse/`.

### Read the boot console

The console scrolls as messages arrive. From the desktop, press **F1** to see the newest boot messages. **Up** and **Down** move a page at a time while history is open. **Page Up** and **Page Down** also work. **Home** and **End** jump to the oldest and newest retained rows. **Esc** returns to the desktop.

The last 512 display rows stay in RAM until reboot, even if log export fails. Long lines wrap. The viewer hides Wi-Fi names by default. Only the lab flag `wifi-ssid=show` enables them on screen and in local F1 history. Run `make check-boot-console` with the lab test dependencies and ImageMagick to capture the live console and its history under KVM.

To compare names, press **E** on a lab entry, append `wifi-ssid=show` to its existing `cmdline:` and press **F10**. The live display and **F1** history now show quoted names (hex for binary names) until reboot. On a miss they show the requested length in bytes, first and last characters and the nearest observed length minus the requested length, including observations outside the list. A difference of zero means equal lengths only. Serial, USB and online logs omit names and hints. Redact the screen before sharing photos.

### Desktop and firmware clocks

Open **System → Clock** in Compact to compare the raw RTC, local desktop time and UTC used for HTTPS. Adjust the offset with the hour and 15-minute buttons. Leave **RTC is UTC** selected when the firmware clock shows UTC. Select **RTC is local** only if the firmware stores local time. The controls apply immediately until reboot and leave the firmware clock untouched. Network Watch records the raw RTC time for each link change and measures downtime using uptime.

For a persistent setting, add `utc-offset=+2` to the Limine entry’s `cmdline:` for a UTC clock and a desktop two hours ahead. With local-time firmware use `rtc=local utc-offset=+2` instead. The default is `rtc=utc utc-offset=+00:00`. Signed offsets range from `-12:00` to `+14:00`, including `-03:30` and `+05:45`. Adjust manually for daylight saving. Invalid clock arguments reset both settings to UTC. Run `make check-clock` for the QEMU comparison.

## OpenUI values and component checks

The Rust evaluator supports six pure calls in props, variables, action arguments and lazy query fallbacks. For example, `Text(Query("label", {}, @Upper("offline")))` displays **OFFLINE** when the host has no result.

| Call | Result |
|---|---|
| `@Upper(text)`, `@Lower(text)` | Unicode case conversion per character |
| `@Len(value)` | Unicode scalar count for text or item count for an array |
| `@Round(value, decimals?)` | Round a number or numeric list, ties away from zero. Decimal places default to zero and range from 0 to 15. |
| `@Join(strings, separator)` | Join an array of strings with a text separator |
| `@Contains(value, item)` | Case-sensitive substring test for text or exact membership for an array |

The [component table](openui-core/src/contracts.rs) defines required positions and maximum counts. Optional arguments can be skipped with `null`. Widths, heights, slider and progress values require finite numbers. Text styles and window titles require strings. Display fields such as `Text` and `Stat` accept text, numbers and booleans. The evaluator also checks switches, chart series, scalar lists, children and button actions. Reserved slots and host-specific payload objects remain opaque.

Monitor reports `unknown-component`, `wrong-arity` or `unexpected-token` with the zero-based byte offset of the statement. Expanded text, including generated separators and case conversions, shares the 128 KiB evaluation limit. Exceeding it reports `budget-exceeded`. These calls run in the evaluator without registering custom functions or invoking the integer VM.

## Run a window in a libretro frontend

The `openui-libretro` workspace member renders trusted local `.oui` programs with kui's Compact controls. The Python host uses `build/se98.rgba` for icons. Other frontends can load this file from their system directory. Packing requires ImageMagick. It sends a 640×480 software framebuffer at 60 Hz. On Linux, build it and run the Python standard-library host from the repository root.

```sh
mkdir -p build
python3 scripts/pack-se98.py build/se98.rgba
cargo build --locked --release -p openui-libretro
python3 openui-libretro/host.py target/release/libopenui_libretro.so --check
python3 openui-libretro/host.py target/release/libopenui_libretro.so openui-libretro/practice.oui --frames 60 --out build/practice
```

In [Ten tries](openui-libretro/practice.oui), name a drill and record hits and misses. After ten attempts, **Log set** updates the session counter and best score. The practice cue stays on screen for the next set.

`--check` drives the sample for 26 frames, writes a PNG per frame under `build/libretro/` and compares rendered pixels with known frames. The second invocation captures 60 idle frames. For RetroArch (tested headlessly with 1.22.2 and SDL2), run `retroarch -L target/release/libopenui_libretro.so openui-libretro/practice.oui`.

**Up / Down** or **Tab / Shift+Tab** moves focus and scrolls it into view. **A / Enter** activates a button, toggle or tab. **Left / Right** adjusts a slider or moves the caret. Type directly into a focused bound `TextField` or `Input`. **L / R** or **Page Up / Page Down** scrolls by a viewport with 32 pixels of overlap and clears focus.

`@Set` and `@Reset` edit local variables. `@Run` can call a named `Mutation("retro.increment", {})` to increment the session counter, read by `Query("retro.count", {}, 0)`. Resetting or unloading the core clears the session. Unknown queries use their defaults. Other mutations, kernel declarations, direct `@Syscall` and desktop or assistant actions have no effect. There is no network or saved state.

## OpenUI in Lua 5.4

The [Lua host](openui-lua/run.lua) runs complete local OpenUI programs without Rust, FFI or C modules. Its [language modules](openui-lua/vendor/README.md) reuse Paul Hrimiuc's MIT-licensed openui-lua. A shared cell layout drives a 48×14 terminal and a 32×9 grid on the smaller kui surface.

```sh
lua5.4 openui-lua/run.lua openui-lua/samples/practice.oui
lua5.4 openui-lua/run.lua openui-lua/samples/reading.oui --ascii
lua5.4 openui-lua/run.lua openui-lua/samples/pomodoro.oui
lua5.4 openui-lua/run.lua openui-lua/samples/ledger.oui --ascii
lua5.4 openui-lua/run.lua openui-lua/samples/practice.oui --surface > /tmp/practice.xrgb
lua5.4 openui-lua/test.lua
```

For **Ten flashcards**, use ten cards from your own deck. Mark each **Got it** or **Again** and set the misses aside. **Retry pile** counts just those cards in the next round. **Reading plan** calculates today's target from the page count, days left including today, and last page read. **Log today** advances to that target and subtracts one day. **Pomodoro** runs a 25-minute focus block: **Tick 5 min** advances the clock five minutes at a press, **Start** and **Pause** flip the status, **Lap** records the clock in the Block field and counts laps, and **Restart** clears the block. **Time ledger** adds 25-minute blocks, charges them at 20 or 60 per hour, and only moves **Running** minutes into **Settled** when you press **Keep**; **Discard** drops the running blocks. Every sample keeps state only for the session.

For keyboard input in a POSIX terminal at least 49 columns by 16 rows, use this subshell to restore the terminal on exit. **Tab / Shift+Tab** or **Down / Up** moves focus. Type into a field, use **Backspace** to erase, **Enter** to activate, **Page Up / Page Down** to scroll and **Ctrl-Q** to quit.

```sh
( saved=$(stty -g) || exit 1
  trap 'stty "$saved"' EXIT
  stty -icanon -echo -ixon min 1 time 0
  lua5.4 openui-lua/run.lua openui-lua/samples/practice.oui --interactive )
```

The terminal emits 24-bit SGR and box drawing. `--ascii` emits plain text. Content and editing use printable ASCII, with unsupported glyphs shown as `?`. The raw surface matches [kui_frame](userspace/kui.h) at 256×144, little-endian XRGB8888, 1,024 bytes per row and 147,456 bytes total. A C host can copy the Lua byte string into a frame and call `kui_present`. There is no Lua interpreter in the guest image.

This subset supports windows, cards, rows, columns, text, stats, progress, bound fields, toggles, buttons, scalar state, expressions and local `@Set` / `@Reset` actions. No streaming repair, tool calls or kernel effects. Limits are 32,768 source bytes, 256 statements, depth 24 and 2,048 nodes. Errors use zero-based byte offsets. The [broken sample](openui-lua/samples/broken.oui) reports `unexpected-token @byte 30`.

## OpenUI Gateway

The guest sends your prompt and kernel context to OpenUI Gateway over HTTPS. The desktop draws the window as the reply arrives.

1. Boot the release ISO, or run `make iso` and `./scripts/run.sh --no-bridge` from a checkout. The guest needs working IPv4, DNS, a correct UTC clock and RDRAND.
2. Choose **Start → Gateway setup** or run `gateway pair` in Terminal. On your phone, visit [kernelui.pages.dev/pair](https://kernelui.pages.dev/pair) and enter the eight characters shown on kui. The code expires after five minutes.
3. Check the code on both screens. Enter the Gateway key on the phone only. Compare the eight hexadecimal digits shown by kui with the first eight digits of the key’s SHA-256 digest. Anyone with the code can send the first encrypted message. If the fingerprint differs, choose **Forget** and start again.
4. Type a request in Run or try `gateway ask "make a network meter"`. Use `gateway status` to check storage, `gateway key` for the fingerprint alone and `gateway forget` to remove the local records. Forgetting a key does not revoke it at the provider.

The kernel generates a fresh X25519 keypair. The [guest client](userspace/gateway.c) decrypts the phone’s single-use reply with BearSSL and seals the key again with AES-256-GCM. The vault and its random wrapping key occupy separate root-only files under `/home/.kui-gateway`. With a persistent home volume they survive a reboot. With RAM-only home they last for one session. Anyone with a copy of the home disk can recover both files, and older filesystem generations can retain deleted data. This setup assumes a trusted local operator.

Run uses the paired Gateway first, then a Nebius key saved in kui. Without either, it uses a connected COM1 bridge or local demo windows. File viewer generation still uses the bridge. Input, battery and network support depend on the hardware.

### Save a Monid or Nebius key

Open **Start → Run**, type `/keys` and press Enter. Wait for **API keys** before typing any secret. Choose **Monid** or press Tab for **Nebius Token Factory**. Type just the key and press Enter to save. F2 shows or hides the current edit. The field starts masked and never loads an old key. Switching providers, submitting or pressing Esc clears the edit. Reopen `/keys` to replace a key or press Delete twice to forget the selected one.

This requires a persistent tagged home. The files `/home/.kui-keys/monid` and `/home/.kui-keys/nebius` are root-owned, mode `0600`, in a `0700` directory. **The disk is unencrypted.** Anyone with the image can recover secrets, including older snapshots after replacement or deletion. Keep it private. Forgetting a key does not revoke it.

- Open **Start → Apps → Reddit search** or type `/reddit` in Run. The same saved Monid key works with `/weather`, `/help` and `/issues`. The Terminal command `monid` prints a receipt. The separate Wi-Fi lab meter still uses its boot vault.
- With a saved Nebius key and no paired Gateway, Run sends the prompt and kernel context directly from kui to `https://api.tokenfactory.nebius.com/v1/chat/completions` using `deepseek-ai/DeepSeek-V4.1-Flash-1017`. This can spend credit. The guest needs network access and the account must support that model. After sending the request, kui waits up to 120 seconds per idle read until the first response chunk and 60 seconds thereafter. It never retries the POST automatically. The phone pairing page and `gateway ask` still target the OpenUI Gateway.
- To use a **host** key instead, boot an unpaired guest without a saved Nebius key. Set `OPENUI_API_KEY` on the host and run `make run`, or use `make iso` then `./scripts/run.sh --nebius`. The latter reads `~/.config/kui/nebius.env`, a regular file owned by you with mode `0600`. Give it three unquoted `NAME=value` lines for `OPENUI_API_KEY`, `OPENUI_BASE_URL` (`https://api.tokenfactory.nebius.com/v1` or `https://api.tokenfactory.us-north1.nebius.com/v1`) and `OPENUI_MODEL`. The bridge appends `/chat/completions`. Neither path copies keys between guest and host.

`make check-provider-keys` uses temporary credentials and local TLS servers to test masking, file permissions, reboot persistence and both guest clients in QEMU. It checks the direct Nebius model and the [dashboard example](bridge/examples/dashboard.oui) embedded in the shared prompt. It makes no paid requests. To test a slow first reply, run `python3 scripts/check-gateway.py --provider-keys --slow-first-chunk` after building the ISO. The local server waits 65 seconds before responding.

Run `make check-gateway` with Python’s `cryptography` package, OpenSSL, ImageMagick and QEMU for the [phone vector](scripts/test-gateway.c), local TLS fixture and reboot test. `make check-gateway-live` also needs Internet access. It tests the [deployed relay protocol](https://github.com/zeyadhost/kui-website/blob/4e3356f/DEPLOY.md) with synthetic data and makes no paid model request.

The desktop state disk defaults to `${XDG_DATA_HOME:-$HOME/.local/share}/kui/widgets.img`. Set `KUI_WIDGET_DISK` to use another image. Run `./scripts/run.sh --no-bridge` to reopen installed viewers offline. Saving an ordinary generated window only pins it for the current session.

### Resume a generated window

Type `/resume` in Run to reopen the latest completed OpenUI window with its edited fields. No bridge or new model request is needed. A persistent home volume keeps the window across reboots. RAM-only home loses it on shutdown. **Save** still pins a shortcut for the current desktop session.

kui stores one [framed message](https://github.com/thesysdev/openui/blob/59610d094a9075381c594b40d3d3753655df537e/spec/prompt.md#7-the-message-protocol) at `/home/.kui-openui/latest`. The program follows `]]>openui:content`. When there are variables, `]]>openui:context` carries their values as JSON under `formState`. The final line is `]]>openui:end`. The limits are 32 KiB of source, 16 KiB of JSON and 49 KiB for the whole message including framing. The file is root-only and unencrypted. Keep secrets out of generated fields. The next completed window replaces this one.

Resuming skips the original kernel declarations and fetches named queries again. A query shows its default until data arrives, keeps its last value during refresh and reports failures in the status bar. Changed arguments, `@Run(queryName)` and an optional interval in seconds trigger refresh. Inline queries and built-in dashboards still sample the host directly.

A named `Mutation` runs only through `@Run`. Its `status`, `data` and `error` are available to the window. Success refreshes the window’s named queries in dependency order. Failure stops the rest of that action list. The desktop polls local tools in Ring 0. A slow host call can still delay a frame.

## Plan a day, look up a compiler error or triage a repository

Type one of these commands in **Start → Run**. Each window opens on a labelled **Sample**. You can explore it offline. For a paid request, save a Monid key with `/keys`, enter up to 96 printable ASCII characters in the window and press **Enter** or click the priced button.

| Run | What to try | Listed price per request |
| --- | --- | --- |
| `/weather` | Enter a place. Adjust the high temperature limit with Up/Down and the rain limit with PgUp/PgDn. The planner picks the driest day within both limits across the seven-day forecast. Use Previous/Next to page through the table. | $0.000950 for Crawl4AI `/open-meteo/forecast` |
| `/help` | Type a diagnostic such as `implicit declaration`. Browse Stack Overflow questions with Up/Down. **Tab**, then **Enter** buys the selected question’s answers if available. The same keys return to the questions for free. | $0.000150 for LiteScrape `/stackoverflow/search`, plus $0.000150 if you request `/stackoverflow/answers` |
| `/issues` | Enter a public `owner/repo`. Browse open issues and pull requests with Up/Down. Tab toggles a shortlist entry. PgDn opens the save review. Enter approves, Esc discards. | $0.000150 for LiteScrape `/github/issues` |

The compiler assistant sends only the diagnostic you type and, separately, the selected question ID. Keep private details out of the field. It never reads the editor or command history and never runs retrieved code. The issue desk uses public data only. Approval creates `/home/worklist.md` with the selected numbers, types and escaped titles. It refuses to overwrite an existing file or save sample rows. Use a persistent home to keep the file across reboots.

Each window reads up to seven results from memory through a private OpenUI query. The Ring-3 client strips HTML tags, decodes common entities and limits display text to 320 ASCII characters per row. Provider strings stay out of model prompts and executable OpenUI. Filtering, browsing, reopening and `/resume` cannot buy a result. Edit the field before submitting the same search again.

The client checks the fixed USD price before each purchase and sets `maxCost` to that exact amount. A price change or metered quote stops at inspection. A missing saved key or exhausted boot budget stops before network access. The window separates the verified price from the reported charge and labels missing billing. Failures show **Sample** and a reason. Closing a window leaves its job running up to the 45-second deadline. There are no automatic retries. Check Monid runs after a timeout.

`make check-monid-tools` uses a local TLS fixture in QEMU and saves frames under `build/monid-tools/`. The fixture makes no paid calls.

On 18 December 2026 we also ran all four requests against live Monid from QEMU/KVM. `/weather` showed seven days for Cairo. In `/help`, `implicit declaration` brought up seven questions. We chose Stack Overflow question 8440816 and saw seven answer excerpts, including the accepted answer. `/issues` showed seven items from `rust-lang/rust`, with separate labels for issues and pull requests. Each reported charge matched the quote above, for a total of $0.001400.

## Search Reddit with Monid

Save your Monid key in Run with `/keys`, then open **Start → Apps → Reddit search** or type `/reddit` in Run. Enter a topic such as `linux kernel` and press **Enter** or click **Search**. The price on the button is for one search. The window shows up to 25 posts by relevance with each title, score, community and author. **PgUp** and **PgDn** browse those results for free. Edit the query to search again.

Each search sends the query (up to 96 printable ASCII characters) to Monid for ScrapeCreators `/reddit/search`. The app checks the fixed **$0.001880** price before sending one paid request with that exact `maxCost`. It rejects price changes and metered tools. The status line distinguishes the reported charge from a listed price. Closing the window leaves a submitted search running until completion or the 45-second deadline. Check Monid runs after a timeout.

The native app reads only the root-only Monid record saved by `/keys`. No model participates. The client requests trimmed results and limits the reply to 256 KiB and 8,192 JSON tokens. It displays provider text literally, replacing non-ASCII characters with `?`. It does not open links.

### Terminal and host checks

**This can spend credit.** On a Linux host, set `MONID_API_KEY` in the environment or put a single `MONID_API_KEY=…` line in `~/.config/kui/monid.env` outside the checkout. Use a regular file owned by your user with mode `0600`, without quotes or an `export` prefix. Keep the key out of command arguments, terminal history, screenshots and build images.

Run `make monid-smoke` to try the [cookbook’s Reddit search](https://github.com/thesysdev/burn-the-chat-cookbook/tree/main/monid/reddit-times). The host client does free discovery and price inspection, then sends one capped `scrapecreators` request to `/reddit/search`. The default host and Terminal search request `output=omit` so the result list can exceed 64 KiB while the receipt stays small. The client prints the status and reported USD charge, or labels the listed price if billing is absent. Repeating the host command can incur another charge.

For the Terminal command only, if no Monid key is saved in kui, provide `MONID_API_KEY` through a trusted launcher or provision `/home/monid.env` with the same format and permissions. The host key stays on the host. This file is plaintext and a persistent home disk can retain older copies. Run `monid` in Terminal for the same search, or `monid provider /endpoint /home/input.json` for a specific tool. Add `-w` immediately after `monid` to use a connected ESP-AT station. The input is a JSON object up to 4096 bytes with optional `queryParams`, `pathParams` and `body` objects. The client prints no provider data and runs independently of OpenUI.

All four Monid desktop apps and the guest CLI share one budget. Each attempt with a key reserves **$0.002** before contacting Monid. The [catalog](https://api.monid.ai/public/v1/endpoints?provider=scrapecreators&q=reddit) listed the example at $0.00188. The client accepts only fixed USD prices within the cap and always sends `maxCost`. [Monid applies that field to estimates](https://monid.ai/openapi.json), so the client refuses metered pricing. Five attempts use the **$0.01 per-boot budget**. Failures and timeouts retain their slots. Check Monid runs before retrying. Processes share exclusive reservation files in RAM under `/tmp`. This assumes a trusted operator who leaves those files intact. Set workspace controls separately to cover other clients or price changes.

The [command-line client](userspace/monid.c) allows 45 seconds total and buffers up to 64 KiB per response. Its [JSON reader](userspace/gateway-json.h) accepts up to 4096 tokens and 20 levels below the root. It checks the status, provider HTTP errors, `output.success` and billing. It skips tool-specific interpretation and never retries or polls. Run `make check` for offline fixtures and `make check-monid` for QEMU tests of the desktop app over local TLS and the Terminal command over an emulated ESP-AT module. Both tests use synthetic credentials.

### One metered receipt on the 8260 lab entry

**This can spend credit.** The lab looks up the latest public release of `zeyadhost/kui` through [litescrape /github/releases](https://api.monid.ai/public/v1/providers/litescrape/endpoints/%2Fgithub%2Freleases). The radio shuts down before Run opens. Authorize the call at boot and use `/monid` in Run to reopen the receipt without another charge.

1. Build with `make wifi-probe`. On CachyOS run `python3 scripts/setup-lab-log.py --monid` once. Enter the API key once, then enter a separate unlock phrase twice. The tool writes the encrypted key to `/boot/kui-monid.vault`. Keep credentials out of the command line, source tree, images and screenshots.
2. On the installed lab entry add `module_path: boot():/kui-monid.vault` and use `cmdline: intel-wifi=probe wifi-wpa2=prompt wifi-monid=prompt`. Leave out the Pages upload and HEAD flags. Persistent home and the Gateway vault stay offline. The lab has no DMA isolation for secrets in RAM.
3. Press F2. Enter the SSID, enter the Wi-Fi passphrase twice, then type `/monid` and press Enter at the quote. Enter the Monid vault phrase. All fields are hidden. Enter alone at the quote skips the call.
4. After DHCP the lab checks that its boot slot is free before contacting Monid. It reserves one of the five slots only after a free inspection confirms the fixed $0.000150 USD quote. A rejected quote leaves the slot free. A failed or timed-out run keeps it reserved. The pending card appears before one `/v1/run` with `maxCost` set to that quote. Each HTTPS exchange has a 15-second I/O deadline and a 64 KiB body limit. No retry. Check Monid runs after an ambiguous failure.
5. The desktop shows the quote beside the reported charge, or **Unreported** if billing is absent. Run time excludes inspection. The only provider text represented is a compact release tag (`v0.M.P`, M and P from 0 to 15, excluding 0.0.0). Other tags show as unavailable. Without a lease or key, or on failure, **Saved capture** shows the [saved public GitHub release](kernel/src/monid/capture.txt) and its UTC timestamp. This came directly from [GitHub](https://api.github.com/repos/zeyadhost/kui/releases/latest). It has no Monid charge record.

On the print host use the same revision. Type the eight characters from the window in place of CODE. The code carries the summary with a transcription check. It can repeat and provides no proof of payment. Printing is a separate operator action and makes no Monid request.

```sh
cargo run --locked -p openui-core --example openui-paper -- --monid CODE --file receipt.pwg
# To send one sheet instead, substitute your printer URI.
cargo run --locked -p openui-core --example openui-paper -- --monid CODE --printer ipp://printer.local/ipp/print
```

After `make wifi-probe`, run `python3 scripts/check-monid-lab.py` for a local TLS fixture with a fake key and simulated lease. The test writes the fixture and saved-capture sheets under `build/`. It bypasses the radio and never contacts Monid or a printer.

## Print a session receipt

### From kui Terminal (rung B)

Press **F3** and run `print 192.0.2.40 a4`, replacing the example address with the printer’s IPv4 address. **Enter sends one real job if the checks pass.** Choose `letter`, `a4` or `a5` to match the tray. The command prints the [practice log](openui-core/examples/openui-paper/receipt.oui) with a fresh eight-character base32 code. It does not register the code, read files or use an API key.

For the Latitude 5450, run `make wifi-probe` on CachyOS. Use the matching kernel and modules from `build/wifi-root/boot/` in the **kui (8260 desktop)** Limine entry, including the updated `bin.tar` that carries `/bin/print`. Keep the tagged home attached and set `intel-wifi=desktop wifi-wpa2=panel`. Boot that entry, join the printer’s LAN in **Start → Wi-Fi** and check that the connected row shows an IPv4 address before opening Terminal. The disposable probe shuts down its radio.

Terminal shows the destination, `Checking printer...`, then the code and `Sending … PWG bytes...`. Look for `IPP accepted job 31: processing` with the printer’s own job ID and state. Check the queue for **OpenUI receipt** and match the code on the sheet to the one on screen. Acceptance alone does not confirm paper output.

The Ring-3 command sends IPP 2.0 over plain HTTP to `/ipp/print` on port 631. Use `IPv4:port` for another port. Use a trusted LAN only. Get-Printer-Attributes has eight seconds to confirm `image/pwg-raster`, `sgray_8`, 600×600 dpi PWG support and the selected medium. A missing capability stops the command before Print-Job. Submission has 30 seconds. There are no redirects or automatic retries. If the reply is lost, check the queue before resubmitting. There is no IPPS, authentication, discovery, arbitrary file, PDF or PostScript printing, scanner or printer administration.

`make check-print` uses a local IPP fixture and QEMU. It checks all three full-page rasters, the job response and nine failure paths. With the CUPS `ippeveprinter` utility installed, `make check-print-ippeve` submits one A4 job from the QEMU guest to a local IPP Everywhere emulator and byte-compares the spooled raster with the host reference. A physical print from the Latitude 5450 to the HP LaserJet M15w over the 8260 remains unverified.

### From the host (rung A)

The host-only Rust example evaluates a trusted local OpenUI file and writes one 600 dpi PWG Raster page. The [sample](openui-core/examples/openui-paper/receipt.oui) prints a practice summary, a note and a large eight-character session code. Supply an existing handle with `--code` (uppercase A–Z and 2–7), or omit it to generate one from the host's random source. This tool does not register a session.

```sh
cargo build --locked -p openui-core --example openui-paper
paper=target/debug/examples/openui-paper
sample=openui-core/examples/openui-paper/receipt.oui
"$paper" "$sample" --media letter --code KUI7V2PM --file receipt.pwg
cargo test --locked -p openui-core --example openui-paper
```

`--file` never contacts a printer. Match `--media` to the loaded paper (`letter` by default, `a4` or `a5`). The receipt is compact, but the raster always covers the entire selected sheet. The tool uses kui's 8×16 bitmap glyphs with integer scaling and only black and white samples in `sgray_8`. It prints ASCII text, headers, stats and dividers, stacking rows and containers vertically. It rejects unsupported components and page overflow.

For the CachyOS queue, get the device URI and check the printer's advertised formats, media and resolution before printing. Use an `ipp://` or `ipps://` URI that accepts `image/pwg-raster`, `sgray_8` and 600 dpi.

```sh
uri=$(LC_ALL=C lpstat -v HP_LaserJet_M15w | awk '{print $NF}')
ipptool -T 5 -tv "$uri" get-printer-attributes.test
```

Choose **one** command below per sheet. The first uses the tool's IPP Print-Job client with curl for HTTP transport. The second sends the saved bytes independently with CUPS. Use the same media and code for a comparison. An accepted job ID and state mean the printer received a job. Check the queue before retrying a timeout.

```sh
"$paper" "$sample" --media letter --code KUI7V2PM --printer "$uri"
ipptool -tv -d filetype=image/pwg-raster -f receipt.pwg "$uri" print-job.test
```

## Use the shell

Press **F3** or choose **Start → Terminal**. Try `ls /bin`, `echo "hello kui" | uppercase`, or `sleep 30 &` followed by `jobs` and `fg PID`. Type `help` to list commands.

Both desktop targets use the [shared Rust terminal](kernel/src/ui/terminal/mod.rs). Commands wrap in the grid. Up and Down recall up to 64 commands and restore an unfinished draft. Use Page Up, Page Down, the mouse wheel or the scrollbar to browse up to 2,048 lines of shell output. Compact uses native 8×16 Terminus bitmaps. Classic keeps its original bitmap face.

The [VT screen](kernel/src/ui/terminal/vt.rs) uses Alacritty’s no_std `vte` parser for interactive program output. It supports cursor movement, scrolling regions, alternate screens, indexed and RGB colours. Cells display printable ASCII. Unsupported characters in the VT stream use a single `?` cell. Clipboard and device control strings have no handlers.

On [Xbox 360](docs/xbox360.md), an in-kernel command interpreter supplies literal output and the current USB path. On x86-64 the native shell runs in Ring 3. It builds pipelines with `pipe`, `fork`, `dup2`, `execve` and `wait4`. The desktop receives PIDs for job display and input routing. The shell still special-cases too many commands. For example, `ls /home` requests a listing from the desktop, while `ls -l /home` runs `/bin/ls`. File grants, volume controls and terminal UI commands also go through the desktop.

Pipelines support up to 16 stages. Use `>` for replacement and `>>` for append. Ctrl+C interrupts a foreground job. Ctrl+D sends EOF on an empty line. Ctrl+Z suspends a job and `bg PID` resumes it. A background reader waits for `fg PID`. Programs can use canonical and raw input, PTY pairs, window size queries and a subset of VT control sequences.

Choose **Start → Apps → Emacs (mg)** or run `emacs FILE` (or the `mg` alias) for mg 7.3, the portable OpenBSD Mg editor. It is not GNU Emacs and does not run elisp, but it keeps the core Emacs interface: multiple buffers, `C-x C-f` open, `C-x C-s` save, `C-x C-c` quit, `M-x` commands, movement, incremental search, mark, kill and yank. Meta uses Escape as a prefix: press Esc, then `x` for `M-x`. mg has no UTF-8 support, so treat Terminal editing as ASCII-oriented. Shell-command and subprocess features depend on kui's limited POSIX surface.

Type `login` to enter an interactive BusyBox ash login shell in the current local account. It inherits `PATH=/bin:/home/bin`, supports shell scripts, pipelines, redirection and job control, and returns to the native prompt on `exit`. Try `sleep 30 &`, `jobs`, `fg`, Ctrl+Z, `fg` and Ctrl+C. The ash login mode does not authenticate users.

### Unix command set

In addition to the original shell, file and text tools, `/bin` includes the BusyBox applets `base64`, `cksum`, `dd`, `du`, `expand`, `fold`, `hostname`, `md5sum`, `mktemp`, `more`, `nl`, `od`, `realpath`, `seq`, `sha1sum`, `strings`, `unexpand` and `which`. They use the normal pipeline, redirection, file permission and exit-status rules. `COMMAND --help` prints the exact BusyBox options. Unsupported options and unsupported kernel operations exit nonzero with a usage or error message.

`more FILE` is the interactive pager. Space shows the next page, Enter one line, `r` the rest and `q` quits. When output is not a terminal it copies input like `cat`. The pager reads keys through `/dev/tty`. In a desktop terminal window that device is a control descriptor routed to the window's input; in an SSH or PTY login session it opens the session's controlling terminal. Either form supports termios and window-size requests and intentionally rejects nonblocking opens. Programs without a terminal session cannot open it. `less` is not included because its poll-driven input loop does not match the terminal's blocked-reader input routing.

`realpath` resolves `.`, `..` and symbolic links in the kui VFS. `which` searches `PATH` for executable entries. `hostname` prints the fixed node name `localhost`; setting a host name is unsupported. `mktemp` creates the file or directory it prints, normally below writable `/tmp`. `timeout SEC COMMAND` sends SIGTERM when the time expires and itself returns 124. Use `-s SIGNAL` for another signal and `-k SECS` to follow with SIGKILL. Decimal durations accept `s`, `m`, `h` and `d` suffixes.

`df`, `free`, `timeout` and `uptime` are kui programs rather than BusyBox applets. `df`, `free` and `uptime` need kernel-backed counters, while `timeout` uses kui's direct-parent signal rules:

| Command | Exact behavior and limits |
| --- | --- |
| `df [-hkmb] [PATH...]` | With no path, reports `/home` and `/tmp`. Sizes come from the kernel's byte-granular capacity accounting: up to 2 MiB scratch in RAM, and the active home slot size for persistent or RAM home. Only those writable namespaces have free-space accounting; other paths print `no free-space accounting` and set a nonzero status. `-k` (default), `-m`, `-b` and `-h` select units. Human units are rounded to integers. There is no filesystem type selection or inode listing. |
| `free [-hkmb]` | Prints total, currently allocated and unallocated bytes in usable physical RAM, plus a zero swap row. kui has no swap and does not report Linux-style cache or shared-memory columns. Human units are rounded to integers. |
| `uptime` | Prints time since boot and the number of live Linux tasks. It does not print load averages because the kernel does not calculate them. |
| `timeout [-s SIGNAL] [-k SECS] SECS COMMAND...` | Runs the command and returns its status. If time expires, sends the signal (TERM by default; numeric and standard signal names are accepted), reaps the command and returns 124. `-k` follows with SIGKILL after another duration. Decimal durations accept `s`, `m`, `h` and `d` suffixes. Signals target the exec'd command process, not detached grandchildren. There is no `--preserve-status` or long-option form besides `--help`. |

Useful validated forms include `printf abc | base64`, `printf abc | sha1sum`, `du -b FILE`, `seq 40 > /tmp/long`, `printf abc | dd bs=1 count=2`, `strings /bin/busybox`, and `printf '\ta\n' | expand | unexpand | od -An -tx1`. Scratch files count against `/tmp`; persistent files count against `/home`. `make check-unix` exercises the new commands in the real QEMU terminal, including pager input and an unsupported-option error.

### Ask Wat about a failed command

Press **F3** and try this in the native shell with a folder that doesn't exist yet.

```sh
cd /home/sketch
wat
```

Wat opens a notebook over Terminal. Click **Review fix** to see the exact path and command. **Cancel** or **Esc** backs out. **Approve and run** creates the folder with mode `0700` and asks the same shell to run the original `cd` once. Click **Terminal** and type `pwd` to check where you landed. Pressing Enter in the notebook never approves a repair. On success the duck hops once.

Wat can create one missing directory for a plain `cd` or `ls` under `/home` or `/tmp`, or retry that command if the directory already exists. It also recognizes a few misspelled built-ins. Try `pdw` followed by `wat`. Other failures get an explanation only. There is no general shell tool, file deletion, process control or Git integration. The **Field guide** counts successful fixes by kind in `/home/.wat-guide` and offers a tip next time. The counters survive a reboot with a persistent home.

Typing `wat` uses a paired Gateway first, then a saved Nebius key if unpaired. A configured request can incur a provider charge. Without either, the window says **Sample / offline**. A failed or invalid reply also gets a labelled sample. **What is sent** shows the only failure details the model can receive — a command family, exit status, recognized diagnostic and Wat action. Wat matches diagnostics against the last 512 bytes of foreground stderr. Raw output, arguments, paths, history and source stay local. The model can write a card and reference the Wat action. Only kui supplies its arguments, rechecks the shell and target, and acts on a separate approval click.

This native port adapts [ChloeVPin/Wat](https://github.com/ChloeVPin/Wat)'s guarded cards, field guide and paper palette ([MIT notice](assets/Wat-LICENSE)). It started from upstream `e30a457` (the v0.1.6 landing commit) and incorporates the applicable v0.1.7 copy and presentation changes: Wat never calls a command safe, headings and labels are calmer, the successful-fix duck hops once, and commands open on the same paper surface in Wat's own typography.

The notebook uses **Shantell Sans** for prose and titles, **Geist Mono** for commands and facts, and Wat's drawn **Marks** for arrows and keyboard symbols. The title atlas applies Shantell's Informality axis at 40; interface text keeps it at zero. The pinned font files, OFL notices, MIT Marks notice, source metadata and [atlas builder](scripts/pack-wat-font.py) are under [assets/fonts/wat](assets/fonts/wat). Allo is used only by Wat's separate web landing page, not this panel, so it is not bundled or substituted for the notebook type.

The v0.1.7 terminal selection, find bar, right-click menu and screen restore depend on an xterm-style scrollback surface with selectable cells, native context menus and persisted full-screen detection. kui's Terminal has no such surface, and this port does not type into the shell or keep terminal screens off-screen, so those features are intentionally not claimed here. The existing Wat flow remains a fixed failure projection and one explicitly approved repair.

`make check-wat` exercises the shell, approval, success hop and reboot flow in QEMU and uses a local TLS fixture for streamed cards. Screenshots go to `build/wat/`.

### Local permissions

The desktop runs programs as kui (UID 1000). Prefix a pipeline with `guest` to run it as UID 1001. Use `runas 1042 COMMAND` to select a numeric identity from 1001 through 65534. Use `give 1042 /tmp/file` to transfer a session-owned file. These commands assume a trusted local operator. There is no login service or authentication.

## Open a file from a data disk

For file viewers, run `python3 scripts/make-data.py build/data.iso` once, then `KUI_DATA_DISK=build/data.iso make demo`. Choose **Start → Open file...**, select a file and approve the read-only grant. In **Log search**, combine a search with **Errors only**. In **CSV table**, filter the rows by typing a value such as `west`.

Reuse the same image with `KUI_DATA_DISK=build/data.iso ./scripts/run.sh --no-bridge` and reopen the viewer from **Start → Apps**. Regenerating the image changes its identity.

Try `cat /data/server.log | words` or `lines < /data/metrics.csv > /tmp/count`.

With the data image attached, type `/linux /data/server.log` in Run. The bundled Linux ELF previews the beginning and end of that file offline. The path is a read-only grant for that launch. A program supplied via `KUI_LINUX_ELF` receives the same path in `argv[1]`.

To include a local file, create a separate image with `python3 scripts/make-data.py build/extra.iso --include notes.txt` and set `KUI_DATA_DISK=build/extra.iso`.

In Run, `/linux /data/server.log | words` counts words and `/linux /data/metrics.csv | lines` counts newline characters, including the CSV header. These two commands use the bundled reader and text utility offline. The reader opens the file and the utility reads only from its stdin pipe. Run `make check-kernel` to exercise blocking, peer exit and pipe transfers in QEMU.

## Files and local programs

Back up older home images before upgrading. The kernel reads v1 and v2 images. On commit it writes v2 for slots up to 8 MiB and v3 for larger slots. Older kernels may be unable to read the new generation. A nearly full v1 disk may need free space for the new metadata.

`make run` and `make demo` create a separate 4 MiB volume at `${XDG_DATA_HOME:-$HOME/.local/share}/kui/home.img`. Set `KUI_HOME_DISK` to another path or `off`. Only a drive marked by [make-home.py](scripts/make-home.py) can back `/home`. Without a marked drive, home lives in RAM. `mount` shows the active mode. `/tmp` lasts until reboot.

On a 512-byte-sector NVMe drive, kui also recognizes a dedicated GPT partition with the same marker at its first sector. A blank 4 MiB image from `scripts/make-home.py` at the start of an otherwise zeroed 16 MiB partition gives kui the full 16 MiB. Keep the image off the whole system disk. Both GPT copies must agree and exactly one NVMe home may be tagged. Before each write batch kui checks the namespace size, partition tables and marker again. A mismatch stops I/O until reboot.

Unmount and remount with `umount /home` and `mount /home`. Close open files first.

Open `files` in the terminal or `files -g` in a desktop window. Both accept an optional directory and default to `/home`.

In the default Compact desktop, click an item to select it. Double-click or press Enter to open a folder or preview a regular file. Click a path segment to visit an ancestor, or use Ctrl+L to type a path. Alt+Left and Alt+Right step through history. Backspace goes up. Ctrl+F filters this folder. Click Name, Type or Size to sort. Switch between Details and Icons with 1 and 2, toggle Preview with P and refresh with Ctrl+R.

Use M for a folder, Ctrl+N for an empty text file, F2 to rename, Alt+Enter for properties and Delete to remove a file or empty folder. F2 still toggles the OpenUI monitor outside Files. Cut, Copy and Paste use Ctrl+X, Ctrl+C and Ctrl+V inside the window. You can also paste from Edit or by right-clicking empty space. Moving across volumes is blocked. Choose **Copy here** to keep the original and make a separate copy. Copies support regular files and directories without links or devices. Confirm replacements and permanent deletions explicitly. Q closes the window.

In terminal Files, use / to find the next match, S to sort by size or name and I for ownership and permissions. Enter opens a directory or previews a file. Backspace goes up. The keys `m`, `c`, `r`, `d` and `q` create a directory, copy, rename, delete and quit. Use `edit /home/notes` to write a text file. Ctrl+S saves it and Ctrl+Q exits.

Both writable directories support hard links to owned regular files, symbolic links and second-resolution access, modification and change times. Try `ln notes backup`, `ln -s notes shortcut` and `readlink shortcut`. Hard links stay on one volume and share contents and permissions. The kernel follows up to 40 symbolic links and supports local executable scripts with a single ELF interpreter such as `#!/bin/sh`.

Use `mount --bind /home/docs /tmp/view` with an existing source and an empty, session-owned target. List bindings with `mount` and remove one with `umount /tmp/view`. Open descriptors retain their backing files. The limit is 16 directory bindings. They last until reboot.

If media disappears, use `recover /home/draft /tmp/rescue` for each still-readable file. Recovery requires a new destination, free RAM and all source pages. It cannot fetch uncached pages from a missing disk.

For removable home storage, attach a tagged USB drive on an xHCI root port with an empty RAM home, then use `mount /home`. Run `umount /home` before unplugging it. Mount refuses to replace a populated RAM home. After `make iso`, `python3 scripts/check-hotplug.py` exercises two different drives in one boot.

To inspect a home image offline, stop the VM and run `python3 scripts/recover-home.py path/to/home.img`. Add `--extract recovered` to copy the newest intact snapshot into a new private directory or `--generation N` to select an older valid snapshot. The tool opens the image read-only and omits guest privileges on extracted files. It recreates validated hard links inside the destination and saves each symbolic link as a regular file containing its target text.

### Storage limits

| Storage | Behavior and limits |
| --- | --- |
| Home | IDE, AHCI, NVMe, VirtIO block and xHCI USB mass storage with 512-byte sectors. Two independent commit slots with flush barriers. Each slot reuses unchanged 4 KiB blocks, checksums each block and stores partial blocks inline with the catalog. Up to 128 MiB per slot depending on volume size. Mount validates pages for rollback. Reads fetch requested pages from disk and cache at most one 4 KiB page per file. Edits retain dirty pages until sync. Sparse extensions read as zeros. KUIHOME1 and KUIHOME2 remain readable. Volumes above the old limit switch to KUIHOME3 on commit. |
| Writable files | Up to 1,024 entries across home and scratch, 64 names per regular file, 16 MiB per file and 2 MiB of scratch storage. Paths are limited to 255 bytes with 64-byte components. |
| ISO9660 | `--include` accepts files or nested directories. The image supports 64 entries, 1 MiB per file and 4 MiB total. New images carry the KUI-DATA application ID. Set `KUI_DATA_BUS=virtio` to use a read-only block device, or use the default ATAPI transport, which also accepts legacy images with the kui-data serial. |
| FAT32 | Set `KUI_IMPORT_DISK` to an image with a FAT32 volume labeled `KUIIMPORT`. It can occupy the entire disk, a primary MBR FAT32 partition or a GPT partition (up to 256 standard 128-byte entries). The launcher attaches it as read-only VirtIO at `/media`. Import preserves valid VFAT long names within the component limit, falling back to lowercase short names. Limits are 64 entries, 1 MiB per file and 4 MiB total. |

### Build and install a program

The bootloader supplies a read-only USTAR volume mounted at `/bin`. Its directory and executable files come from [pack-bin.py](scripts/pack-bin.py). BusyBox applets share one binary. To add your own compatible ELF programs without editing kernel code, put them in a directory and run `KUI_BIN_DIR=path/to/programs make run`. Names must be unique. The archive accepts up to 256 entries, 8 MiB per executable and 12 MiB total. For installation inside a running system, use `pkg` instead.

The SDK includes musl headers, startup objects and a static library. [scripts/kui-cc.sh](scripts/kui-cc.sh) builds the same ABI on the host. Local packages are single x86-64 ELF files stored in `/home/bin`. Only install programs you trust. They get the session's filesystem and network permissions. Built-in commands take precedence.

A program launched directly from `/data` has restricted access. The interactive file browser can read the entire imported image. The viewer picker retains its separate file grants.

In Terminal, run these commands **inside kui**. In the editor, press Ctrl+S to save and Ctrl+Q to return to the shell.

```sh
cd /home
cp /usr/src/hello.c hello.c
edit hello.c
tcc -static -o hello hello.c
./hello
pkg install hello greet
pkg list
greet
pkg remove greet
```

Local exec resolves additional shared libraries in `/home/lib`, including versioned names like `libdemo.so.1`. Bundled libraries take precedence. The limited kui interpreter supports its own relocation and symbol format.

Rebuild the bundled browser with `tcc -static -o /tmp/files /usr/src/files.c` and run `/tmp/files /home`. The test image builds and runs this program from source.

### Run Python 3 in Terminal

`python3` is a genuine upstream CPython 3.11.18 interpreter, not a reimplementation or a Python subset. [build-python.sh](scripts/build-python.sh) downloads the official `Python-3.11.18.tar.xz` release and pins its SHA-256 to `9120e0a653868f6e3698d36cdd99e5a58903ec9469e448f21d98f7b16d8fa290`; the bundled zlib 1.3.1 source is pinned to `9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23`. The script builds a static x86-64 musl executable without AVX, links its core extension modules into the interpreter, strips it into `/bin/python3`, and compresses 811 upstream standard-library files into `/lib/python311.zip` for real `zipimport` loading. One unmodified landmark copy of `os.py` remains at `/lib/python3.11/os.py` because CPython needs it while constructing `sys.path`.

Try `python3 -c "print(2**20)"`, then `python3` for the interactive REPL. Scripts can import modules and use persistent files:

```sh
cat > /home/demo.py
import json, pathlib
pathlib.Path('/home/data.json').write_text(json.dumps({'kui': True}))
print(json.loads(pathlib.Path('/home/data.json').read_text()))
```

Press Ctrl+D on an empty line to finish the `cat` input, then run the script or a web server:

```sh
python3 /home/demo.py
cd /home
python3 -m http.server 8000
```

The packaged library covers the required core modules `sys`, `os`, `io`, `json`, `re`, `math`, `time` and `pathlib`. The [stdlib probe](userspace/python-matrix.py) also exercises compression archives, hashing including SHA-3 and BLAKE2, pickle, CSV, XML, plistlib, decimal and statistics, threads and queues, subprocess pipes, anonymous memory maps, IPv4 sockets, poll/select, zoneinfo, sysconfig, unicodedata and pyexpat. `asyncio` works with an explicit `selectors.PollSelector`; the default epoll selector is not implemented. The QEMU test separately verifies file persistence on a tagged home volume and serves `matrix.txt` and JSON through `python3 -m http.server` to the host.

Known gaps are explicit rather than hidden: `ssl`/TLS, SQLite, ctypes/libffi, bzip2, lzma, readline, curses, Tkinter, IDLE, turtle, the test suite, `ensurepip` and pip are not shipped or have no backing native module. Dynamic `.so` Python extensions are unsupported because the interpreter is static. `epoll` and `pselect6` remain absent; `select` and `poll` cover regular and home files, pipes, PTYs, local socket pairs and IPv4 sockets within kui's ABI. Anonymous `mmap` is private or shared memory only, never executable, and there is no file-backed `mmap`. `zoneinfo` ships without a time-zone database. Python sockets inherit kui's IPv4-only network stack; AF_UNIX support is limited to anonymous `socketpair` channels, not filesystem-bound Unix sockets. The ISO carries the Python, zlib, Expat, libmpdec, BLAKE2 and SHA-3 license notices in `/userspace-source` together with the pinned build script.

`make check-python` boots the production ISO, drives Terminal in QEMU, checks the exact version and imports, runs a script with exceptions and persistent file I/O, executes the stdlib probe, verifies a subprocess pipe and the REPL, fetches two files through a host-forwarded `http.server`, and finally reopens the home disk offline to verify both files. Captures, the serial log, `stdlib-matrix.txt` and machine-readable results are written under `build/python/`.

### Check a package before installation

For a local package catalog use `pkg bundle INDEX SHA256 NAME` from the directory containing the binaries. Each line in INDEX is a filename, its SHA-256 and up to eight dependency names separated by spaces. The catalog has a 16 KiB limit and holds up to 64 entries. Obtain its digest independently.

The installer resolves dependencies first and verifies each file as it copies it. Publication is atomic per file. An earlier dependency stays installed if a later file fails. Plain `pkg install FILE NAME` is for trusted local builds.

Use `pkg signed INDEX SIGNATURE PUBLIC_POINT NAME` for a signed local catalog. The signature must be a DER-encoded ECDSA signature over the exact catalog bytes with SHA-256 and P-256. Supply the trusted public point independently as a 65-byte uncompressed binary file. The installer checks the signature before parsing any entries. `make check-package` tests both a good catalog and a modified copy using a disposable test signer.

To install a trusted binary from a local HTTP server, enter `login` and use `wget http://10.0.2.2:8000/example` in `/home` with QEMU user networking.

Verify the digest against a value obtained independently, for example `pkg install example hello EXPECTED_SHA256`. Replace the placeholder with the trusted 64-digit hex digest. The bundled wget supports HTTP over IPv4. Use `fetch` for HTTPS. The installed program runs as `hello` after reboot when home is persistent.

## Display and input

The restartable Ring 3 `kui-wm` service selects the active and pointed window, handles drag and resize constraints, and computes visible regions for overlapping windows. The kernel keeps client state, draws the chrome and widgets, and handles final scanout. It draws directly at startup and if a frame cannot use the service. Killing `kui-wm` leaves clients open and the next frame starts a replacement.

The desktop can draw to the firmware framebuffer, flip Bochs display pages or use the VMware SVGA II FIFO for solid spans. The SVGA driver checks the changed pixel in video memory before using accelerated drawing. Use `standby` in the native shell to sync home and blank the screen. A key or pointer motion restores the display. Tasks continue running. This command does not suspend the machine.

Run `paint` for a userspace graphics example. Choose a color on the top strip, draw with the left button, erase with the right, press S to save `/home/sketch.ppm`, and Q to quit.

The application submits a 256 × 144 XRGB8888 surface using [kui.h](userspace/kui.h). The kernel retains window state and scanout while `kui-wm` chooses the pointer target and visible regions. The guest includes the source at `/usr/src/paint.c`.

Use `kui_window` with IDs 0 through 3 to present buffers up to 640 × 480. A new size replaces the old buffer. Use `kui_viewport` to track desktop resizing, `kui_input_for` or `kui_poll_window` (which also carries mouse-wheel deltas) for each window, `kui_window_title` for a short desktop/taskbar title and `kui_close` to withdraw it. Run `paint check` to exercise the API.

### QEMU graphics

Run `openui3d` for the native OpenUI 3D scene renderer. The default desk-fan scene combines repeated procedural blades, a clickable cage and motor, animated airflow particles, orbit controls, wireframe and exploded-view sliders. Press **N** for the heat-pump cutaway and primitive stress scene. The renderer is a fixed-memory CPU rasterizer written against `kui_window`; its bounded OpenUI scene dialect, backend hook and verification commands are documented in [docs/openui-3d.md](docs/openui-3d.md). Component concepts are adapted with attribution from the MIT-licensed `@openuidev/threejs-lang`, without a browser, Node, three.js or WebGL runtime.

Run `glmark2` to draw the horse with client arrays and then a vertex buffer, or `horse` for an interactive rotating view. Try `glmark2 cat`, `glmark2 cube` or `glmark2 asteroid-low` for other models. This kui demo uses models from glmark2 2023.01 and its own rendering loop inspired by the build scene. The guest includes the model converter, sources and GPLv3 license.

The optional host renderer uses Vulkan compute for desktop layers and OpenGL ES 2 for triangle scenes. `make run` enables it automatically when a render node and `glslangValidator` are available. Building the helper also needs a C++17 compiler and the EGL, GLES2 and Vulkan development libraries. Set `KUI_GPU=on` to require it or `KUI_GPU=off` to disable it.

Each accelerated VM gets a private 32 MiB shared-memory device. The host accepts only bounded pixel, matrix and mesh data and runs fixed local shaders, never guest-supplied code or host handles.

If the helper is unavailable or stops responding, the desktop and 3D application continue with their CPU rasterizers. `make check-gpu` requires hardware acceleration and ImageMagick. It rejects software Vulkan/GLES and tests occluded composition, both horse paths, renderer loss and offline rendering.

Reported frame rates include shared-memory transfers, GPU readback and window updates, so they are not comparable with native upstream glmark2 scores.

### Intel graphics on hardware

**Host GPU acceleration for QEMU is limited to the VM.** On bare metal, kui renders on the CPU. DMA and native GPU execution remain disabled.

**Latitude 5450 CPU baseline.** On bare metal at `fc32daf` with a 1280x720 desktop, the horse demo printed `GPU unavailable, using software rasterizer`. Three runs of the CPU rasterizer reported 1201 frames each at 238.3, 238.7 and 238.3 FPS, respectively. The [scene](userspace/glmark2.c) is 480x270. These results are not comparable to QEMU host-renderer numbers.

The [Meteor Lake driver](kernel/src/drivers/intel_gpu/mod.rs) recognizes five Intel display IDs and reads the always-on graphics and media IP registers without enabling bus mastering. It checks the pinned GuC 70.53.0 image and its submission ABI, then stages the firmware, RSA signature and scratch page in pinned RAM. It derives the GGTT layout from PCI, checks the bounds of firmware DMA and runtime buffer ranges, and encodes uncached Meteor Lake page table entries.

On a Dell Latitude 5450 running [`a3a7937`](https://github.com/zeyadhost/kui/commit/a3a793705c6d6f10caf3cc487fae7e6f8f8f5b41), System → Hardware identified the Intel Meteor Lake GPU as `8086:7d45` at `00:02.0` and reported graphics IP 12.70. kui staged the GuC firmware in RAM and rendered the desktop on the CPU.

[System → Hardware on the Dell Latitude 5450, 13 December 2026 (photograph)](assets/probe/meteor-lake-7d45-hardware.png)

Zeyad transcribed the following line from his boot recording. The photograph shows the same WOPCM and GGTT values in System → Hardware.

```text
intel-gpu: WOPCM ok 832 KiB  GGTT busy 254P/0Z
```

`WOPCM ok 832 KiB` means the [driver validated](kernel/src/drivers/intel_gpu/wopcm.rs) a locked 832 KiB GuC region. The [GGTT scan](kernel/src/drivers/intel_gpu/ggtt.rs) checked all 512 entries in the root GuC slot. `254P` counts entries with the present bit set. `0Z` gives the length of the longest run of all-zero entries. All 258 entries with the present bit clear still held nonzero values.

With no free entry on this boot, the probe stopped before writing to the GGTT. It had no test page to read back or restore. The [write and restore tests](openui-core/tests/intel_gpu.rs) use a RAM-backed table.

Both diagnostics are off by default. For a one-time check, edit the Limine kernel command line with `intel-wopcm=read intel-ggtt=probe`. The GGTT probe requires a run of zero entries large enough for the entire GuC upload before it can test a single entry. For an occupied slot with identical entries, the probe reports `uniform-present` when the present bit is set and `uniform-invalid` when it is clear.

If you see `RESTORE-FAIL`, reboot into your usual OS and report the result before trying the probe again.

`make check-hardware` includes an xHCI absolute USB tablet and a test that wakes the display with pointer motion. Boot diagnostics report constant battery, AC adapter and I²C HID IDs found in ACPI tables. Method-based discovery and generic device initialization remain incomplete. Only the matching Latitude 5450 profile enables its embedded controller battery reader and clickpad driver.

## Audio and networking

Use `audio test` to play a stereo test signal on Intel HD Audio. `audio FILE` accepts up to one second of 48 kHz interleaved signed 16-bit little-endian stereo samples. Playback replaces the previous clip. The C source is at `/usr/src/audio.c`.

`make check-dns` boots QEMU with VirtIO, RTL8139 and Intel e1000 in turn. Each guest obtains a DHCP lease and resolves a hostname through musl on an isolated network.

The experimental [I219-LM driver](kernel/src/drivers/i219/mod.rs) targets only Intel `8086:550a`. Physical link negotiation, DHCP and HTTPS on the Latitude 5450 still need a hardware test. Connect wired Ethernet before boot. Watch for `i219:` and `[net]` on the boot screen, then open System → Network and try **Ping Gateway**. Press F3 and run `resolve example.org` and `fetch https://example.org/`. If DHCP times out, the adapter stays unconfigured. Reboot with the cable connected to retry.

### SSH into kui

Dropbear 2026.95 is off at boot. Start it from Terminal (F3) to give a trusted
public key a shell as `kui` (UID 1000). The [build](userspace/dropbear-localoptions.h)
disables passwords, PAM, SFTP, agent, X11 and port forwarding. The guest needs
RDRAND and a persistent home volume to keep its identity across boots.

For a local QEMU session, use a fresh home disk and an Ed25519 client key.
The example assumes the public half is `~/.ssh/client_key.pub`. Only that
public file goes on the data image. Run the following commands on the host.

```sh
make iso
python3 scripts/make-home.py build/ssh-home.img --mib 8
python3 scripts/make-data.py build/ssh-data.iso --include "$HOME/.ssh/client_key.pub"
qemu-system-x86_64 -cpu max -smp 2 -m 512M \
  -drive file=build/kui.iso,if=none,id=boot,format=raw,media=cdrom,readonly=on \
  -device ide-cd,drive=boot,bus=ide.1,unit=0,bootindex=1 \
  -drive file=build/ssh-data.iso,if=none,id=data,format=raw,media=cdrom,readonly=on \
  -device ide-cd,drive=data,bus=ide.0,unit=0,serial=kui-data \
  -drive file=build/ssh-home.img,if=none,id=home,format=raw \
  -device virtio-blk-pci,drive=home \
  -netdev user,id=nic,restrict=on,hostfwd=tcp:127.0.0.1:2222-:22 \
  -device virtio-net-pci,netdev=nic,disable-legacy=on
```

On a fresh disk, run the following once in kui Terminal. Record the fingerprint
printed by `dropbearkey`. The redirection creates the authorized key list and
will overwrite an existing list.

```sh
mkdir /home/.ssh
chmod 700 /home/.ssh
cat /data/client_key.pub > /home/.ssh/authorized_keys
chmod 600 /home/.ssh/authorized_keys
dropbearkey -t ed25519 -f /home/.ssh/dropbear_ed25519_host_key
sync
```

Start the daemon in kui after each boot. Use the guest's actual IPv4 address
if it differs from the QEMU default. Add `-F` for foreground logging.

```sh
dropbear -p 10.0.2.15:22 -r /home/.ssh/dropbear_ed25519_host_key
```

On the host, compare the first connection's fingerprint with the one from
Terminal before accepting it. Use legacy SCP mode for file transfers.

```sh
ssh -i ~/.ssh/client_key -p 2222 kui@127.0.0.1
scp -O -i ~/.ssh/client_key -P 2222 notes.txt kui@127.0.0.1:/home/notes.txt
```

Keep the forward on loopback. Each login has the same access as local
`kui` programs, including access to the mode-0600 host key and the authorized
key list. Protect the home image and its backups. This is a single-user
development system with no privilege separation between logins. The build
uses classical key exchange and current OpenSSH clients may warn about it.

### HTTPS and Wi-Fi

Use `resolve example.org` to look up an IPv4 address or `fetch https://example.org/` to write a verified HTTP 200 response body to stdout. The client uses musl IPv4 lookup with the DHCP nameserver in `/etc/resolv.conf`. Supply `-r IPv4:port` for a direct DNS A query to a private resolver.

The BearSSL TLS 1.2 client checks the server name, certificate chain and RTC time. It requires RDRAND. The bundled trust store comes from [curl’s Mozilla CA snapshot](https://curl.se/ca/cacert-2026-12-03.pem). To use a private CA instead, run `fetch -c /home/ca.der https://service.example/`.

Jobs with a data grant cannot use the network. Responses need a content length or chunked framing without trailers. Redirects and TLS 1.3 are unsupported. Check the exit status before using a downloaded file.

The SDK includes `esp_at.h` with station status, DNS and TCP functions. Use `resolve -w example.org` to query the station resolver. Local applications take turns owning the serial interface.

An optional ESP32 with [ESP-AT](https://docs.espressif.com/projects/esp-at/en/latest/esp32/AT_Command_Set/Wi-Fi_AT_Commands.html) on COM2 at 115200 8N1 can use a previously configured station profile. Use `fetch -w` for status, `fetch -w reconnect` to rejoin and `fetch -w https://example.org/` for HTTPS with module DNS and TCP. The radio must support [passive receive](https://docs.espressif.com/projects/esp-at/en/latest/esp32/AT_Command_Set/TCP-IP_AT_Commands.html). Gateway tries the station when the guest has no readable resolver file, except when the Intel 8260 is selected. The standard ISO omits the native Intel 8260 driver. See the separate builds below for desktop Wi-Fi.

`make check-dns` exercises musl getaddrinfo with DHCP and DNS on an isolated virtual link. `make check-https` runs a local DNS and TLS server with a temporary CA, checks name and trust rejection, then boots without a NIC to test the emulated serial adapter. The test requires OpenSSL and a guest CPU with RDRAND. This test does not exercise a physical ESP32.

### Intel 8260 probe and experimental desktop mode

On a Dell Latitude 5450 (`8086:24f3`, build `1065dd0`), the Intel 8260 completed FLR, loaded INIT and REGULAR firmware, reported ALIVE twice and returned 15 PHY records. One passive scan received a channel 1 beacon at −79 dBm. The driver then verified DMA shutdown. See the [redacted photograph](assets/probe/latitude-5450-8260.png) and [boot excerpt](assets/probe/latitude-5450-8260.txt). The old `LOAD=ffffffff` line shows the final firmware section mask for both CPUs. ALIVE confirms startup.

**The lab entry now transmits.** Use a controlled radio environment where you have permission to test the strongest AP. `make wifi-probe` builds `build/kui-wifi.iso`. Select **kui (8260 probe)** to pass `intel-wifi=probe`. Only the opt-in kernel includes the [experiment](kernel/src/drivers/iwl8260/mod.rs).

The 8260 reads its board configuration during INIT. On cards with location-aware regulatory support (LAR), it then asks the running firmware for the current channel profile. A missing or invalid required profile stops the scan. A CHUB notice appears in F1 and leaves passive scans running. On LAR cards, kui asks for the current profile once more before joining if a notice arrived during the query or scan. A valid reply covers notices received during that refresh. The driver logs matching repeats during station setup and checks the selected channel against the new permissions. A failed refresh or a restricted channel blocks the join. Once authentication starts, any new notice stops transmission until a fresh scan. kui never sets a country or overrides firmware power limits.

The scan is passive. It covers permitted channels from 1–13 on 2.4 GHz (12 and 13 are listen-only) and 36, 40, 44, 48, 149, 153, 157, 161 and 165 on 5 GHz. Each nonempty pass gets up to five seconds. **Listen only** means kui can hear that channel but will not join. Joining requires a 20 MHz primary with active operation allowed by the board and any required firmware profile. DFS and radar channels are excluded. For indoor-only channels, add `wifi-indoor=confirmed` to the entry only when operating indoors. This flag cannot grant any other permission. Channel 14, DFS channels and 6 GHz are outside the scan. A short passive scan can also miss a beacon.

On 16 December, the [Latitude 5450](docs/evidence/2026-12-16-wifi-online-latitude.md) found the requested network on channel 40 and associated with it. Use only an access point and channels you are permitted to use.

With only `intel-wifi=probe`, the probe selects the strongest eligible infrastructure beacon with a visible SSID and compatible basic rates. It uses the lowest basic rate for Open System authentication, then sends an association request only after a successful local TX completion and a matching transaction 2 response with status zero. It stops after the response or a bounded failure. There is no second AP attempt.

An unanswered Open System authentication request gets one retry after a successful TX completion and a 500 ms matching-response timeout. Each attempt reports its number. A timeout distinguishes zero received frames from frames that failed the match. The firmware notification length alone cannot identify an auth reply. A delayed transaction 2 from the same AP can satisfy the second attempt because there is no request identifier. A failed TX or explicit rejection ends the attempt.

Open System replies are unauthenticated. A matching response with status zero does not prove who sent it or whether it belongs to this exchange. Check the AP log independently before claiming that the AP accepted the station.

On `0f72f5a` the Latitude found a channel 7 beacon at −52 dBm. The driver stopped while checking the time-event ADD reply, before authentication TX. The probe now waits for a successful START notification with the same event UID and MAC context before transmitting.

**Private online boot logs.** Both lab entries default to local history. For an upload, use a clean Git build of `make wifi-probe`. Keep the dedicated token out of chat, Limine arguments, screenshots, shell history and the ISO.

1. In Cloudflare Pages, add `KUI_LOG_TOKEN` as a production **Secret** under **Settings → Variables and Secrets** and redeploy. Use a random 32–64 character value from letters, digits, hyphens and underscores. The [Pages instructions](https://github.com/zeyadhost/kui-website/blob/main/DEPLOY.md#private-lab-logs) describe the KV binding and authenticated GET.
2. On CachyOS with the ESP mounted at `/boot`, run `python3 scripts/setup-lab-log.py` as your normal user from the checkout. Enter the same token once at the hidden prompt and choose a separate vault phrase (12–63 printable US ASCII characters). Confirm the phrase. Run the command again to rotate the token. It uses Cargo and sudo and writes only the encrypted [lab vault](kernel/src/drivers/iwl8260/log_record.rs) to `/boot/kui-log.vault`.
3. Include `module_path: boot():/kui-log.vault` on the installed WPA2 entry. The file must exist for Limine to load it. Use `cmdline: intel-wifi=probe wifi-wpa2=prompt wifi-log=online`. Optional `wifi-ssid=show` stays local. Do not combine online upload with the USB or HEAD flags.
4. Boot the entry, press **F2**, enter the SSID, enter the Wi-Fi passphrase twice and unlock the lab vault with its separate phrase. Press **Enter** after each hidden field. **Esc** cancels. With no vault module or a zero-filled 104-byte record, the probe skips the upload and reports `lab-log: ERROR no stored token, upload skipped` after DHCP. An unreadable or oversized vault module, invalid record or incorrect unlock phrase stops the probe before radio DMA starts.

**Recover a damaged lab vault.** Setup refuses to replace an unrecognized file, including one with a bad header or the wrong size. On CachyOS, confirm that the ESP is mounted at `/boot` and that `/boot/kui-log.vault` is your damaged lab vault. If you cannot identify it, leave it alone and use a local lab entry without the vault module or `wifi-log=online`.

Move the damaged file to an unused name before repeating step 2. For example, run `sudo mv -nT /boot/kui-log.vault /boot/kui-log.vault.damaged`. If the backup name already exists, the move skips the file. Choose another name and confirm the original path is clear before running `python3 scripts/setup-lab-log.py`. Recreate the module before booting the online entry.

The fixed-size record uses PBKDF2-HMAC-SHA256 with a random salt and 600,000 iterations, then AES-256 key wrap with padding. Use a strong, independent phrase because someone with the ESP can test guesses offline. The probe wraps the credential again in RAM for the session. The session key also lives in RAM and cannot protect against arbitrary DMA. Saved home and the Gateway vault stay offline.

After a verified DHCP ACK, kui sends one HTTPS POST to `https://kernelui.pages.dev/api/lab-logs`. The body contains up to 60 KiB of redacted text through the ACK, including hardware details and the assigned address. The header `X-Kui-Build` identifies the Git revision. DNS, TCP and TLS share a 15-second deadline. A timeout can leave delivery uncertain. There is no automatic retry or USB fallback.

Check **F1** for the final HTTP status or failure line. The guest waits for complete response headers before reporting HTTP 201. It shows a complete first JSON line only for recognized Pages replies and hides incomplete or unexpected content to prevent credential reflection. The same credential permits reads and writes. GET with `?limit=1` returns the newest available record. KV replication can delay visibility. Records expire after 24 hours. Pages receives the boot banner and the successful attempt through the DHCP ACK. Prompt messages, failed attempts and shutdown diagnostics stay local even when a second attempt succeeds.

**Optional USB fallback.** Add `wifi-log=usb` instead of `wifi-log=online`. Boot the lab kernel from the internal ESP or another device. The [exporter](kernel/src/drivers/lab_log.rs) only considers USB mass storage that reports removable media on xHCI. It never selects an internal drive.

1. Before powering on, attach one writable FAT32 volume with the exact filesystem label `KUI-LOG`, a free root directory entry and at least 1 MiB free. Use a spare stick. No boot files are required. The volume can occupy the whole stick, a primary FAT32 MBR partition (type 0x0b or 0x0c) or a GPT Basic Data or EFI System partition. The driver requires 512-byte sectors.
2. Select **kui (8260 probe)** or **kui (8260 wpa2)**. Check that `intel-wifi=probe wifi-log=usb` is on the command line. The dedicated `make lab-usb` image includes both flags. The second also enables the hidden prompts described below. Wait for the desktop, power off, then remove the stick.
3. On CachyOS keep the stick unmounted until you can mount it read-only. With one `KUI-LOG` volume attached, this copies the readable text from `/mnt/kui-log/KUIBOOT.LOG` to your home directory and unmounts the stick.

```sh
sudo mkdir -p /mnt/kui-log && sudo mount -t vfat -o ro,nodev,nosuid,noexec,uid=$(id -u) /dev/disk/by-label/KUI-LOG /mnt/kui-log && tr -d '\000' </mnt/kui-log/KUIBOOT.LOG >"$HOME/KUIBOOT.LOG" && sudo umount /mnt/kui-log
```

Each boot takes one of 16 preallocated 64 KiB slots in `KUIBOOT.LOG`. Each slot holds an ASCII header (sequence, build, entry and UTC epoch seconds when available), the boot banner and probe messages, then NUL padding. The log keeps firmware versions, status codes, AID, MIC results and register dumps. It excludes keyboard input and serial traffic. Sensitive lines are redacted before buffering. A long record ends with `[boot log truncated]`. After a power loss, a partially written slot stays occupied.

On first use kui creates the 1 MiB file in the root directory, updating the FAT and directory metadata. Keep the stick plugged in during creation. If power fails during allocation, check the filesystem before reuse. On later boots kui writes only unused log sectors, flushes and reads them back. Duplicate targets, a full file, a failed allocation or a write error produce `lab-log: ERROR`. The allocation search checks at most 524,288 clusters. After 16 boots, archive the log and remove the file to start a fresh one.

On success and failure, the lab console shows the USB sector size, LBA 0 signature, four MBR entries and whether LBA 1 contains `EFI PART`. A protective MBR requires a valid GPT. After a match, an append error identifies the transfer when available. Check the filesystem and media before retrying. The writer verifies the mirrored allocation chain and root directory when creating a file.

If no volume matches, look for the red **log export failed, no volume matched** banner before the desktop starts. The screen and serial console show the requested label, xHCI connection and storage counts, and which USB devices were skipped. The read-only inventory shows FAT32 and exFAT labels when it can read them. These diagnostics stay out of `KUIBOOT.LOG`. A failed export pauses for up to five seconds. Plug the stick in before boot. If no volume matches, kui retries discovery three times about 350 ms apart, rescanning unbound xHCI root ports each time. It never retries a write.

The optional [lab image builder](scripts/make-lab-usb.py) still produces a bootable image with the log preallocated. Run `make check-lab-log` with KVM, QEMU with io_uring, OVMF, `sfdisk`, `dosfstools`, `exfatprogs` and `mtools` to test disposable images. Set `OVMF_DIR` to the directory containing `OVMF_CODE.4m.fd` and `OVMF_VARS.4m.fd` if it differs from `/usr/share/edk2/x64`.

The probe runs before storage initialization. With `intel-wifi=probe` the lab kernel uses a RAM-only `/home` for the entire session, even if the radio is absent. It skips the saved Gateway vault and refuses later USB home mounts. Reboot into plain **kui** to use your saved files. The probe has no IOMMU isolation.

Ordinary probe failures return to the desktop. If two attempts to disable PCI bus mastering cannot confirm that DMA is off, the lab kernel keeps the ring and firmware pages reserved and halts before desktop networking starts. This halt precedes USB initialization, so the register dump is available only on screen and serial. Power off and select plain **kui** on the next boot to skip the probe.

On `ae6e3f7` the Latitude reported a matching START, TX status `0x01` for both management frames, Open System transaction 2 with status zero, association status zero with AID 1 and a clean DMA stop.

**Optional WPA2 lab exchange.** We recommend an isolated access point you control and a disposable passphrase for each test. If you use a disposable passphrase, remove or rotate it on the access point after every attempt, including failed or interrupted tests. The probe sends message 2 before it can verify the AP in message 3. A matching SSID alone cannot establish the AP's identity.

On the probe entry, press **E**, append `wifi-wpa2=prompt` to the existing `cmdline: intel-wifi=probe` line and boot with **F10**. If both flags are already set, just boot the entry. Check Caps Lock and the US keyboard layout first. The built-in keyboard uses Shift for capitals and ignores Caps Lock during the prompt. To check the layout in plain **kui**, press **F3** and try harmless sample characters. Never type the passphrase in Terminal or put it in a boot entry. USB keyboards start later.

Press **F2**, type the SSID (1–32 printable ASCII characters) and press **Enter**. Type the passphrase twice, pressing **Enter** after each entry. Use 8–63 printable ASCII characters. All spaces count. Each field is hidden and times out after 120 seconds. **Esc** cancels.

You have three passphrase attempts in total. A mismatch discards both entries and asks again without transmitting. If the four-way exchange fails, including a missing message 3, kui first verifies DMA is off and releases the old buffers. If an attempt remains, press **F2** for one fresh exchange or **Esc** to stop. Enter the passphrase twice again. The SSID and any wrapped upload token carry over. The probe repeats the scan and association with a fresh nonce. Setup and shutdown failures never trigger a retry.

At the lab WPA2 prompt, kui first matches the exact SSID across both passes, including spaces and case. It reports which bands heard the name, including incompatible beacons. It then selects the strongest matching infrastructure AP with compatible basic rates, valid beacon timing and WPA2-PSK with CCMP and no mandatory management frame protection. If the network is missing or none of its APs qualify, kui tells you which happened and stops before authentication. It never switches to a different name.

The scan list holds up to 64 access points with channel, RSSI and match status. Selection runs independently of that limit. The selected AP can be weaker than the strongest observation for its name. Network names stay on the local display. Redact them before sharing photos.

The probe uses RDRAND for a fresh station nonce. During the exchange it accepts only EAPOL-Key traffic from that AP to this station. It checks the replay counter, nonce and message 3 MIC, then verifies the wrapped RSN element and group key field. The prompt and handshake use temporary buffers that are wiped on drop.

The [host tests](openui-core/tests/iwl8260.rs) use synthetic frames. On a [Latitude 5450 with a phone hotspot](assets/probe/latitude-5450-8260-wpa2.txt), the operator saw the message 3 MIC verify and message 4 transmit successfully on build `05d857e`. The screen reported a log append, but the file read back empty. A message 4 TX completion cannot confirm that the AP accepted it. Check the AP log separately.

**CCMP and DHCP lab.** With the same WPA2 flags, a successful message 4 transmit result now starts a [single DHCP transaction](kernel/src/drivers/iwl8260/ccmp.rs). The driver submits the pairwise temporal key and group key to the 8260. It asks the device to encrypt DISCOVER and REQUEST and requires CCMP decryption and MIC success on replies. It rejects replayed packet numbers. A matching OFFER triggers REQUEST. Only a matching ACK prints the assigned address. After any requested HTTPS exchange, the probe shuts down without configuring a desktop interface or renewing the lease.

On the Latitude 5450, build `8da3ff7` [received a DHCP ACK](assets/probe/latitude-5450-8260-dhcp.txt) from a phone hotspot over CCMP and stopped with DMA off. This proves the lab exchange on that pairing. The probe releases the radio before desktop startup.

**Pair over desktop Wi-Fi on the Latitude 5450 (experimental).** Boot, Wi-Fi join, pairing and a complete Gateway reply from this image remain unverified on the Latitude. It keeps the 8260 running with DMA active and a writable home. The standard release ISO does not include this entry.

1. Install the [build dependencies](#run-from-source) plus `sfdisk`, `dosfstools` and `mtools`. Run `make desktop-usb`. It builds the Wi-Fi kernel with the Intel firmware, packs the userspace modules and uses [make-home.py](scripts/make-home.py) to create a blank tagged 4 MiB home in partition 2. The builder refuses to overwrite an existing image. Move the old image aside before rebuilding.
2. In GNOME Disks, select a spare USB stick with 512-byte sectors. Use **Restore Disk Image** to write `build/kui-8260-desktop.img` to the **whole stick**. This erases its contents. Leave the second partition unformatted if another OS asks. Eject the stick, unplug Ethernet and connect only this stick directly to the Latitude. Press **F12** at power-on and choose the UEFI USB device. Select **kui (8260 desktop)** or wait five seconds. Leave the stick in until shutdown.
3. Look for `desktop mode. Tagged /home mounted`. At the Wi-Fi prompt press and release **F2**. On the built-in keyboard enter the exact SSID, the passphrase, then the same passphrase again. Press **Enter** after each hidden field. Use the US layout and Shift for capitals. Each step allows 120 seconds. **Esc** cancels. There is no lab vault prompt.
4. Wait for `[net] Intel 8260 online, DHCP bound`. Open **Start → Gateway setup**. Check for `Network: Intel 8260` and `Keys will be saved in /home across reboots.` Pairing starts automatically on first use. Use **Pair** to try again. On your phone open [kernelui.pages.dev/pair](https://kernelui.pages.dev/pair), enter the eight characters within five minutes, choose **Check code** and compare both screens. Enter the Gateway key on the phone only and choose **Encrypt and send**. Keep the code private.
5. Check the SHA-256 fingerprint as described [above](#openui-gateway) and look for `Key saved in /home.` Keep the stick private because it contains both vault files. Restart from the same stick **without reflashing**, reconnect with **F2**, then open **F3** Terminal and run `gateway status`. Expect the same fingerprint and `(persistent)`. Open **Start → Run**, enter a prompt and press **Enter**. A real request can spend credit. Look for a generated window.

If you see `[net] Intel 8260 offline`, press **F1** to read the last Wi-Fi stage. Gateway reports `Intel 8260: Wi-Fi link down` and cannot switch to another NIC. A missing or ambiguous USB home disables the radio before firmware startup. Check that the stick is connected, has the original partition layout and is the only desktop image attached. Check the UTC clock if certificate validation fails.

The entry uses `intel-wifi=desktop wifi-wpa2=prompt home=desktop-usb`. It only accepts the image's two-partition USB layout and home marker. Custom entries with a separate tagged home can still use `intel-wifi=desktop wifi-wpa2=prompt`. The disposable probe keeps persistent storage offline. Mixing the two modes skips the radio.

This mode supports one association and one lease at a time. Lease expiry, a detected disconnect or a radio error takes the interface offline. After a clean stop, open **Start → Wi-Fi** and press **R** to scan again. A failed stop with bus mastering off keeps the DMA pages reserved and requires a restart. There is no DHCP renewal, group rekey or roaming. Shutdown checks PCI bus mastering before freeing DMA pages. Unconfirmed containment halts the machine with the pages reserved.

For offline verification, install the [Gateway test dependencies](#openui-gateway) and OVMF (set `OVMF_DIR` to the directory containing `OVMF_CODE.4m.fd` and `OVMF_VARS.4m.fd`). After `make iso` and `make desktop-usb`, run:

```sh
python3 scripts/check-wifi-boot.py
python3 scripts/check-gateway.py --desktop-wifi
python3 scripts/check-gateway.py --desktop-usb
```

The USB test boots a copy of the production image without an 8260 and checks storage selection and offline behavior. A separate fixture exercises the keyboard, pairing, reboot and rendered replies with a virtio stand-in, synthetic lease, simulated phone and local TLS server.

**Connect from the desktop (experimental).** For an internal Limine entry, use the kernel and modules from `make wifi-probe` and set `intel-wifi=desktop wifi-wpa2=panel`. Use a tagged NVMe home partition or attach a separate tagged home disk before boot and leave it connected until shutdown. Boot from Limine. The desktop checks for a mounted, persistent home before starting the radio. Leave `home=desktop-usb` off this entry. That option selects the two-partition boot image above.

The Wi-Fi window opens and scans automatically. With the existing `wifi-wpa2=prompt` entry you can still use **F2** at boot, or cancel the early prompt with **Esc** and open **Start → Wi-Fi**. The disposable probe has no desktop connector.

- Click a network or use **Up / Down** and **Enter** to see its band, channel, signal and security. **R** scans again while disconnected. Use **Page Up / Page Down**, **Home / End** or the arrow buttons to browse up to 64 access points by signal. Hidden names get a placeholder. Details show why a row is view-only, including WPA3-SAE or required management frame protection. A transition network can join only through compatible WPA2-PSK/CCMP.
- For WPA2-PSK with CCMP, type the passphrase once (8–63 printable US ASCII characters). **Show** or **F2** reveals it locally. **Enter** connects. **Esc** goes back and clears the field. Keep the window private.
- Different access points can share a name, even on the same channel. On **Connect**, kui scans again and requires a fresh beacon from the same AP on the selected band and channel. If it moved or is no longer eligible, scan again and choose a row. Check the channel in **F1** or in the connected row. If a scan fails, the window marks the previous list as stale. **Esc**, then **R** starts a fresh scan from the details view.
- The desktop pauses while the radio works. An M3 timeout can mean a mistyped passphrase or a weak signal. M4 transmission alone cannot tell us whether the AP accepted it. **DHCP OFFER timeout** means no matching offer arrived. **DHCP ACK timeout** means an offer arrived but the server never confirmed the lease. **DHCP NAK** means the server explicitly refused it.
- Press **F1**, then **End** to see the last attempt. The public lines also go to serial. The scan summary counts beacons, rejected frames, distinct BSS entries, hidden names and security types. A plus sign means the table filled up. Each DHCP attempt counts received frames on the channel, EAPOL-Key frames, verified CCMP frames, IPv4 payloads and candidate replies on UDP 67 → 68. Drop counters separate missing PHY data, decryption, integrity, replay and protocol checks. Only a verified reply matching the transaction advances the exchange.
- The first DISCOVER requests a broadcast reply. After a confirmed transmission with no offer, the existing second DISCOVER requests a unicast reply. Both go to the broadcast address through the AP. REQUEST keeps the successful DISCOVER’s reply preference. F1 separates verified pairwise and group frames, ARP, IPv6 and unrelated UDP traffic. Group traffic alone cannot confirm authorization.
- The connected row stays at the top. Select it for IPv4 and DNS. Signal and nearby networks reflect the scan at connection time. Open **Start → Gateway setup** to pair, then **Run** to ask. **D** or **Disconnect** stops the radio. After a clean stop press **R**, select a row and type the passphrase again. The old lease, resolver, sockets and keys do not carry over.

After `make iso`, run `python3 scripts/check-gateway.py --desktop-panel` with the Gateway test dependencies. QEMU uses a separate tagged USB home, synthetic beacons and a simulated radio with a local Gateway. It saves redacted window captures in `build/wifi-panel/`. The fixture reads synthetic board and region data, selects channel 40 at 20 MHz, changes both halves of the simulated PCI BAR across resets and exercises repeated scans after failed joins. It checks the tray icon through DHCP, disconnect and rejoin, then sends a Run request immediately after pairing. It also checks the F1 report when the client exits mid-request.

The desktop path still needs a Latitude 5450 test from Wi-Fi join through pairing to a complete Gateway reply. An earlier build (`c0f14881`) reached pairing on channel 9 but stopped before the first reply. A [previous lab boot](docs/evidence/2026-12-16-wifi-online-latitude.md) obtained a lease on 5 GHz channel 40.

The desktop Wi-Fi icon follows the radio link and DHCP lease. Pairing saves a key. Each Run request starts a fresh Gateway client and HTTPS connection. If a request stops, press **F1**, then **End**. The `gateway:` rows show the last stage, client exit or fault, and network state when the desktop processed the event. Check for a nearby `wifi: Intel 8260 offline` line.

**Pair and ask on an 8260 lab boot.** Use the kernel and modules from `make wifi-probe` in a separate **kui (8260 Gateway)** entry with `intel-wifi=probe wifi-wpa2=prompt wifi-gateway=pair`. Keep the other entries for regular use. This mode keeps home and the saved vault offline, rejects log export flags and uses a session key in RAM. It sends **one** fixed request for a six-word greeting to `google/gemini-4-neon-free` after phone approval. The Gateway account may be charged. Do not share or photograph the code.

1. Press and release **F2**. Enter the exact SSID, passphrase and passphrase again. Press **Enter** after each hidden field. Each prompt waits 120 seconds. A passphrase typo can be corrected within three pairs of entries.
2. Look for both firmware ALIVE lines, scan results (up to five seconds per band), association status 0, M3 MIC verified, M4 TX, both CCMP installs and a verified DHCP ACK with an address. M3 timeout can mean a wrong password or a lost reply. An OFFER or ACK timeout means no lease. Each DHCP receive waits 3–5 seconds. After a confirmed transmission and a missing reply, kui retries that phase once. A NAK or transmission failure stops it immediately.
3. Two independent DNS/TCP/TLS checks send anonymous `HEAD /v1/models` requests to `api.thesys.dev`. A 401 here proves HTTP connectivity. Each check and the separate relay publish have a 15-second limit. Check DNS, TCP refusal, or TLS and UTC at the step named. A rejected publication shows the HTTP status.
4. After `publish HTTP 200`, open [kernelui.pages.dev/pair](https://kernelui.pages.dev/pair) on your phone. Enter the large eight-character code (`XXXX-XXXX`), select **Check code**, compare the code, then enter your Gateway key on the phone and select **Encrypt and send**. The guest polls at three-second intervals for up to five minutes from key creation. The code bypasses serial and F1 history. A relay 404 means the session is no longer available. A failed pre-prompt attempt can offer **F2** once after DMA stops. This starts a fresh association with the same SSID and asks for the passphrase twice again. **Esc** declines.
5. Expect `TLS ready, prompt sent`, `prompt HTTP 200`, then `first model chunk received`. Allow up to 60 seconds for the model exchange. A prompt 401 indicates the credential was refused. An empty or cut-off reply and an unsupported statement have separate diagnostics. No model POST is retried. On success the radio stops, the desktop opens **Gateway reply**, and **F1** shows `first statement rendered, done`. Use **Up/Down** for history and **Esc** to return.

The [bounded client](kernel/src/drivers/iwl8260/gateway.rs) accepts one literal `root = Text("...")` with up to 96 printable ASCII bytes, without escapes or further statements. It uses the existing phone protocol and SSE reader, a 64 KiB HTTP read ceiling, an 8 KiB relay body limit and at most 4,096 protected data transmissions including DHCP. The packet number continues across TX ring wraps. This leaves the desktop without a wireless interface.

After `make wifi-probe`, run `python3 scripts/check-wifi-https.py --gateway` with Python cryptography, OpenSSL, ImageMagick and QEMU. The fixture uses a temporary CA, a simulated phone and a local streaming server. It checks the rendered text pixels and keeps the synthetic state disk unchanged. It cannot verify physical queue wrap, AP behaviour during the wait, live relay availability or model output.

**Optional HTTPS test.** Add `wifi-https=check` to the WPA2 lab entry to send one `HEAD /` to `kernelui.pages.dev` after the ACK and before radio shutdown. The [lab client](kernel/src/drivers/iwl8260/https.rs) uses the DHCP subnet, router and DNS server. It gives DNS, TCP and TLS a shared 15-second deadline and limits the exchange to 249 additional TX slots. It requires valid UTC. The kernel builds the same pinned BearSSL sources as Gateway with freestanding flags. Only the lab image links [smoltcp 0.14.0](assets/smoltcp-LICENSE) with IPv4, Ethernet, TCP and DNS. Keeping the boot connection local to the probe lets the normal NIC and userspace sockets start independently after shutdown.

Run `python3 scripts/check-wifi-https.py` after `make wifi-probe` with QEMU and OpenSSL. The disposable guest uses virtio, a synthetic DNS answer and a local TLS 1.2 server. It checks a successful HEAD, rejects a wrong hostname and unlocks a synthetic vault, checks 103 followed by 201 and a chunked 401, suppresses a reflected credential on 502, rejects cut-off headers, and hides truncated diagnostics. A simulated first handshake failure exercises the retry prompt and verifies that only the successful attempt reaches the server. Missing, placeholder, damaged and oversized vaults open no connection. Set `KUI_PAGES_DIR` to a checkout of kui-website with Node 22 installed to pass the 201 and 401 cases through the Pages handler and read back the accepted log from in-memory KV. The [frame tests](openui-core/tests/iwl8260/protected_data.rs) cover CCMP framing, replay and queue limits separately. On the Latitude 5450, the [online lab boot](docs/evidence/2026-12-16-wifi-online-latitude.md) uploaded its log over HTTPS and displayed HTTP 201.

## Processes and memory

Try these in Terminal with the bridge off.

```sh
dyncheck
supervise /bin/echo recovered
supervise /bin/dyncheck | uppercase
```

`dyncheck` runs a position-independent executable linked against `libkui-demo.so`. The userspace interpreter `/lib/ld-kui.so` resolves symbols and applies eager x86-64 RELA relocations. The kernel maps up to seven named boot libraries and a total of 4,096 ELF pages including the interpreter.

The dynamic ABI supports freestanding programs. Static executables can use musl. The loader runs preinit, dependency constructors and executable constructors after relocation. The test resolves both versions of a function from the same DSO using GNU version requirements and definitions. Library TLS and lazy binding remain unsupported.

`supervise` runs a noninteractive command with up to three attempts. It forks, redirects the child's stdout and stderr through a pipe, calls `execve` and collects its status with `wait4`. A missing executable returns 127 immediately. The self-test ISO deliberately faults the first attempt and checks the replacement's output. The desktop ISO runs the command normally.

| Facility | Implemented behavior |
| --- | --- |
| Processes | Copy-on-write fork, parent and thread IDs, wait for one or any child, nonblocking wait, exit status, group exit and orphan cleanup. Exec accepts a bundled program, a permitted local executable or the explicitly granted file, up to 32 arguments and 32 environment strings of 255 bytes each, subject to a shared 4 KiB initial stack frame. |
| Scheduling | Timer preemption and bounded time slices weighted by nice value or batch/idle policy. Secondary CPUs run preemptible Ring-3 slices of Linux processes, threads and native workers using bounded work queues with stealing. Workers answer getpid, getppid and gettid from pinned task metadata. The boot CPU joins each batch before handling other calls and faults. |
| Memory | Up to 128 MiB of anonymous memory per address space. Private pages allocate on first write. Shared pages survive fork. Anonymous mappings support protection changes and private pages support MADV_DONTNEED. A frame reserve protects kernel allocations. There is no swap. |
| Threads | The supported clone flags share memory and signal dispositions. Threads have separate stacks, FS-based TLS (including static ELF TLS initialization), x87 and SSE state, private futex wait/wake and clear-on-exit TIDs. musl pthread creation, joining, TLS, mutexes and shared descriptors are exercised in the guest. CLONE_FILES mutations propagate to sibling tables under the scheduler lock. On AVX-capable CPUs with standard XSAVE layout, context switches and signal returns also preserve the upper halves of YMM registers. AVX-512 and a full pthread runtime are unsupported. |
| IPC | 64 descriptors per table, local scatter/gather I/O, reference-counted pipes, dup/dup2/dup3, per-descriptor close-on-exec, shared append and nonblocking status with fcntl, local stream, datagram and sequenced-packet socket pairs. Private System V queues support typed send/receive and removal. Each process can hold eight queues of up to 16 messages of 1 KiB each. |
| Signals | Simple handlers with a userspace restorer, interruptible waits, default termination and ignore. Stop and continue work across process groups within a terminal job. Ordinary signals target the same thread group or direct children. Signal masks, pending queries and up to eight nested handlers are supported. Full POSIX signal frames remain unsupported. |

## Build both desktops

From the same checkout on an x86-64 Linux host, install the [Xenon toolchain and packaging tools](docs/xbox360.md) alongside the PC build dependencies. Run `rustup component add rust-src` for the PowerPC standard library build.

- `make all-targets` builds `build/kui.iso`, `build/kui-xenon.elf` and XeLL DVD and USB media under `build/xenon-dist/`.
- `make check-all` runs repository, x86 desktop, FAT import and kernel checks, compares six PowerPC QEMU frames with the host renderer, runs the USB emulation tests and packages Xenon media. Install QEMU for x86 and PowerPC, ImageMagick, dosfstools, mtools and sfdisk.
- `make check-xenon-all` adds direct ELF and XeLL boots in the [local Xenon emulator lab](docs/xbox360.md). CI runs the portable QEMU tests.

### Where to change shared behavior

| Concern | Common code | Host responsibilities |
| --- | --- | --- |
| Windows, focus and input | [Window manager](kernel/src/ui/wm.rs), [events and HID keys](kernel/src/input.rs) | Compositing, device queues and client size limits |
| Desktop and apps | [Taskbar](kernel/src/ui/desktop.rs), [Start](kernel/src/ui/launcher.rs), [Run](kernel/src/ui/run.rs), [built-in views](kernel/src/ui/builtins.rs), [OpenUI renderer](kernel/src/ui/renderer.rs) | Installed commands, services, telemetry and app dispatch |
| Background work and memory | [VM scheduler](kernel/src/vm_tasks.rs), [heap](kernel/src/heap.rs) | Clock, interrupt masking, memory map and native process support |
| Terminal I/O | [PTYs](kernel/src/pty.rs), [pipes](kernel/src/pipe.rs), [stream loops](userspace/stream.h) | Executable formats, system call numbers and process scheduling |
| Media and networking | [FAT32 reader](kernel/src/storage/fat32.rs), [Ethernet](kernel/src/net/eth.rs), [IPv4](kernel/src/net/ipv4_wire.rs), [TCP](kernel/src/net/segment.rs) | Device transport, write permissions, network queues and connection policy |

Both builds compile the common source directly. A change there takes effect after rebuilding each target. The [PC host](kernel/src/os/mod.rs) and [Xbox host](kernel/src/arch/xenon/shell.rs) supply different services. Xbox runs six [bundled PowerPC programs](docs/xbox360.md#native-user-mode) with private address spaces, pipelines and background jobs. Its shell and OpenUI VM still run in the kernel. Linux executables require the PC build.

## Run the checks

Run `make check` for the repository checks. See the [Contributor instructions](AGENTS.md) and [Compact design](DESIGN.md) for Compact controls and colour roles. Use `make icons` with librsvg and ImageMagick to regenerate icons. For the Compact font source and tool versions see [source.json](assets/fonts/compact-ui/source.json) and [pack-ui-font.py](scripts/pack-ui-font.py).

`make check-shell` tests the Terminal in QEMU with ImageMagick 7. `make check-python` tests native CPython, zipimport, persistent file I/O, subprocesses, select/poll, asyncio through the poll selector, sockets and `http.server` in the same environment. `make check-unix` exercises the expanded Unix command set, terminal pager input, capacity reporting and unsupported-option errors there too. `make check-emacs` verifies mg editing, saving, buffer switching and persistent `/home` recovery in QEMU. `make check-desktop` exercises Start, generated windows, Files and file viewers in QEMU. `make check-doom` proves interactive shareware DOOM gameplay, clean process exit and HD Audio PCM output in QEMU.

`make check-ssh` needs OpenSSH `ssh`, `ssh-keygen` and `scp -O` on the host.
It boots twice with temporary disks and keys, checks public-key rejection,
command and interactive sessions, Ctrl-C and Ctrl-D, a binary SCP round trip,
and the host key's mode and identity after reboot.

Run `make check-boot` with OVMF installed to present the production ISO as a read-only USB drive to BIOS and UEFI guests. The test requires the desktop, all four CPUs, a USB keyboard and the tablet. It uses a temporary copy of the firmware variables. The ISO build installs both the optical and removable-media boot paths.

Run `make check-kernel` to boot the test ISO on one and four CPUs. Use `KUI_TCG=1 make check-kernel` for software emulation. After building the test ISO, `KUI_NO_ACPI=1 python3 scripts/check-kernel.py` exercises the single-CPU PIC fallback. The standard boots check that the timer uses the I/O APIC. The [Linux compatibility issue](https://github.com/zeyadhost/kui/issues/2) tracks remaining executable support.

Run `make check-power` to open the Power menu in disposable QEMU guests and verify cancellation, ACPI shutdown and restart. The kernel uses the firmware's constant `_S5` package and legacy System I/O registers. It masks general-purpose events and clears pending wake status before power-off. It does not execute AML methods such as `_PTS`, so firmware-specific shutdown behavior still needs hardware testing.

### Device checks

`make check-install` uses an isolated local HTTP endpoint to test the interactive ash shell, compilation, a checksum-verified download, package installation and offline execution after reboot. `make check-home` tests permissions, links, file browsing, compiling, reboot persistence and offline recovery. Its NVMe test uses `sfdisk` on temporary GPT images and checks partition boundaries and refusal after a layout change.

`make check-fat` uses dosfstools, mtools and sfdisk to test whole volumes, partitioned images and malformed partition tables. `make check-paint` sends pointer and keyboard events and checks the saved image.

`make check-hardware` exercises Bochs display page flips, HDA playback, modern VirtIO networking, DHCP and IPv4 TCP client and server connections and UDP datagrams. These desktop checks use QEMU and ImageMagick 7.

## Prepare a release

From a clean checkout of the release tag, run `make release-assets` with Python 3, QEMU, the ISO build tools and the [Xenon toolchain](docs/xbox360.md) installed. The build uses a private copy of the tagged source and boots the PC ISO to capture Compact. From v0.5.0, `build/release/<tag>/` contains the PC ISO, desktop PNG, captures ZIP, Xbox 360 ZIP and `SHA256SUMS`. The Xbox archive includes the matching commit ID, XeLL boot files, USB image, DVD ISO and artwork licences. The captures ZIP records the kui commit, pinned Limine revision and ISO hash. The build ignores local `KUI_*` overrides, including `KUI_BIN_DIR`. Move any previous bundle aside before rebuilding.

Run `make verify-release-assets` locally and inspect the screenshots. Both remote checks, `make verify-release-upload` and `make verify-published-release`, require GitHub CLI 2.54 or newer. Check `gh --version` and sign in to GitHub before running them.

Push the release tag and upload all staged files to a draft on `github.com/zeyadhost/kui`. Run `make verify-release-upload` immediately before publishing. The check resolves the GitHub tag to the recorded commit and checks the draft and asset IDs before and after downloading. It streams each asset through SHA-256 without writing it to disk and stops at the first byte beyond the staged size, even when the GitHub CLI omits digest metadata. Keep the draft unpublished if verification fails.

Keep one editor in charge from verification through publication. The check cannot lock the draft. A change after verification could go public when you click Publish. If anyone edits the draft or you lose track of its state, verify again before publishing.

After publishing, run `make verify-published-release` before announcing the release. This checks the public files against the same local bundle. These maintainer checks require the build record in newly generated archives. For v0.2.1, use the checksum instructions in the [release notes](https://github.com/zeyadhost/kui/releases/tag/v0.2.1).

## Website and artwork

The [kui website](https://github.com/zeyadhost/kui-website) has its own repository. Edit the download page, boot guide and site assets there.

This repository’s [assets directory](assets/) is the canonical source for the light and dark `kui-wordmark-*.svg` banners and their 2× PNGs. Update them here first, then copy all four files unchanged to the website.

## Licenses

The Compact terminal uses [Terminus 4.49](https://deb.debian.org/debian/pool/main/x/xfonts-terminus/xfonts-terminus_4.49.orig.tar.gz) under the [SIL Open Font License 1.1](assets/fonts/terminus/OFL.txt). [pack-terminus.py](scripts/pack-terminus.py) extracts printable ASCII from the regular and bold BDF files.

The terminal uses [vte](https://github.com/alacritty/vte), arrayvec and memchr under their MIT terms. Their [notices](assets/terminal-LICENSES) ship in the PC ISO and the Xbox media’s `artwork.zip`.

The [Compact font proof](docs/compact/helvetica.png) uses X.Org’s bitmap Adobe Helvetica. The [Adobe Systems and Digital Equipment Corporation copyright and permission notice](assets/fonts/helvetica/COPYING) accompanies the [source record](assets/fonts/helvetica/source.json) here and on the ISO.

Icons from SE98 are licensed under GPL-2.0, not MIT.
See the [SE98 licence](assets/icons/se98/LICENSE) and [icon sources](assets/icons/se98/README.md) for the Compact artwork.

The kernel and the kui logo use [MIT](LICENSE). Compact loads [native icon pairs](assets/icons/se98/README.md) as a separate Limine module. Adobe Helvetica carries the [Adobe and Digital Equipment notice](assets/fonts/helvetica/COPYING). Classic Papirus artwork uses [GPL-3.0](assets/icons/papirus/LICENSE) and its [source catalog](assets/icons/catalog.tsv) lists the original icons. Inter glyph atlases use the [SIL Open Font License 1.1](assets/fonts/compact-ui/OFL.txt).

The probe build embeds the unmodified [Intel 8260 firmware](assets/firmware/iwl8260/source.json) under [Intel’s firmware license](assets/firmware/iwl8260/LICENCE.iwlwifi_firmware). The probe ISO includes the notice and metadata under `/firmware-source/iwl8260`. The normal build excludes this firmware.

The repository and ISO include the unmodified Intel Meteor Lake GuC 70.53.0 binary (320,320 bytes) under [Intel’s separate firmware license](assets/firmware/mtl/LICENSE.i915). The build checks the [pinned SHA-256](assets/firmware/mtl/source.json) and ships the notice and source metadata in `/firmware-source` alongside the binary in `/boot`.

The ISO includes sources and license notices for BusyBox, musl, TinyCC, Dropbear and mg in `/userspace-source` alongside the build and SDK packaging scripts. It also carries the pinned Python build script and license notices for CPython, zlib, Expat, libmpdec, BLAKE2 and SHA-3. mg is the portable OpenBSD editor; its notice is `/userspace-source/mg/NOTICE` on the ISO.
