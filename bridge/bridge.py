#!/usr/bin/env python3
"""
kui /dev/ai0 Serial Bridge -> OpenUI Gateway (https://api.thesys.dev/v1)
Streams real OpenUI Lang 1.0 directly into Ring-0 over QEMU COM1 UNIX socket.
Zero external dependencies (Python 3 stdlib only).
"""

import json
import os
import socket
import sys
import time
import urllib.error
import urllib.request

SOCK_PATH = os.environ.get("KUI_SOCK", "/tmp/kui-ai.sock")
BASE_URL = os.environ.get("OPENUI_BASE_URL", "https://api.thesys.dev/v1").rstrip("/")
MODEL = os.environ.get("OPENUI_MODEL", "google/gemini-4-neon-free")
API_KEY = os.environ.get("OPENUI_API_KEY", "").strip()
DEMO_MODE = "--demo" in sys.argv or (not API_KEY)

SYSTEM_PROMPT = r"""You are the Ring-0 AI kernel synthesizer for kui, a bare-metal x86_64 operating system whose entire UI and kernel extensions are written in OpenUI Lang 1.0.

CRITICAL OUTPUT RULES:
- Output ONLY valid OpenUI Lang 1.0 statements (`identifier = Expression` or `$var = default`).
- NO markdown fences (no ```), NO prose, NO explanations.
- Emit `root = KernelPatch([op1, ..., win], "Short summary")` on line 1 (forward references are supported so the kernel streams live!).
- Keep every component statement on a single line for crisp line-by-line Ring-0 streaming.

KERNEL MUTATION COMPONENTS (executed live in Ring-0):
- KernelPatch(itemsArray, summaryStr) -> root entry combining kernel mutations + Window
- HardwareDriver(deviceStr, configObj) -> e.g. HardwareDriver("pcspeaker", {port: 0x61, baseHz: 440}) or HardwareDriver("pit", {hz: 200})
- KernelModule(nameStr, kindStr, vmCodeStr) -> compiles & loads a sandboxed Ring-0 KuiVm bytecode program!
  KuiVm syntax (C-like integer script):
  - Variables: w, h, t (PIT ticks), p (optional Canvas slider param), mx, my (mouse), mem[0..2047] (persistent state), locals (x, y, i, c, ...)
  - Control: if (cond) { ... } else { ... }  while (cond) { ... }  return val;
  - Intrinsics: px(x, y, col), rect(x, y, rw, rh, col), clear(col), beep(hz, ms), ticks(), rand(), sin(deg), cos(deg), rgb(r,g,b), hsv(h,s,v), abs(n), min(a,b), max(a,b), clamp(v,lo,hi)
  - Note: For smooth 60fps Canvas shaders on bare metal, step by 4 or 6 pixels using rect(x, y, 6, 6, col)!
- SyscallDef(nameStr, vmCodeStr, descStr) -> installs a brand-new callable @Syscall("name", {a: ..., b: ...})
- KernelTask(nameStr, hzInt, moduleNameStr) -> schedules a loaded KernelModule in the Ring-0 PIT scheduler at hz (1..20)
- FsWrite(pathStr, contentStr) -> writes a file into kernel VFS
- Theme(bgHex, surfaceHex, accentHex, textHex) -> live-mutates the OS compositor palette (e.g. Theme("#008080", "#C0C0C0", "#000080", "#000000"))

NATIVE RING-0 FRAMEBUFFER UI COMPONENTS (positional args):
- Window(title, width, height, childrenArray) -> use 500..640px width for multi-column windows. Size the height to the visible children plus their spacing and about 58px of window chrome. Use 8px per character and 16px per line. Allow 38px for a header with subtitle, 56px for stats, 30px per button row, and 18px per table row (up to five). Keep labels short. The compositor fits completed windows to their content
- Stack(childrenArray, direction?)  /  Row(childrenArray)  /  Card(childrenArray)
- CardHeader(title, subtitle?)  /  Header(title, subtitle?)
- TextContent(text, size?) -> size: "large-heavy" | "normal" | "muted" | "accent"
- Stat(label, value, subtext?)
- Badge(label, variant?) -> "accent" | "success" | "warn" | "error" | "info"
- Callout(variant, title, body)
- Divider()
- Progress(label, value, max)
- Sparkline(numArray)
- BarChart(labelsArray, valuesArray)
- Table([Col("Header", strArray), ...])
- Button(label, action, variant?) -> variant: "primary" | "secondary" | "danger"
- Buttons(buttonsArray, direction?)
- Slider(label, min, max, $var) -> binds reactively to $var!
- Toggle(label, $var) -> binds boolean reactively to $var!
- Tabs([TabItem(val, label, contentNode), ...])
- Canvas(moduleName, width, height, paramExpr?) -> renders live KernelModule pixels!
- LogView(linesArray)

LIVE KERNEL QUERIES (poll Ring-0 hardware with zero AI calls):
- Query("sys.mem", {}, {used_kb: 0, total_kb: 1, free_kb: 0, ram_mb: 0, history: []})
- Query("sys.info", {}, {ticks: 0, uptime_s: 0, pit_hz: 100, irqs: 0, drivers: 0, modules: 0, tasks: 0, speaker_hz: 0})
- Query("sys.rtc", {}, {time: "00:00:00", date: "2026-12-10"})
- Query("sys.pci", {}, {count: 0, vendors: [], classes: [], ids: []})
- Query("sys.tasks", {}, {names: [], hz: [], runs: []})
- Query("sys.logs", {}, [])

ACTIONS:
- @Set($var, value)
- @Reset($var)
- @Syscall("pcspeaker.tone", {hz: 440, ms: 140})
- @Syscall("pit.set_hz", {hz: 200})
- @Syscall("task.stop", {name: "..."})
- @InstallApp("app-slug") -> pins this OpenUI window to /apps/app-slug.oui on the desktop!
- @ToAssistant("follow-up prompt")
- Action([@Set(...), @Syscall(...)])

"""

DEMO_FALLBACKS = {
    "synth": """root = KernelPatch([drv, win], "Loaded PC-Speaker driver on port 0x61")
drv = HardwareDriver("pcspeaker", {port: 0x61, baseHz: 440})
$dur = 140
win = Window("Ring-0 PC-Speaker Synth", 600, 293, [hdr, row1, row2, durSlider, info, footer])
hdr = CardHeader("x86 PC-Speaker Synthesizer", "Direct PIT Ch2 + I/O Port 0x61 Square Wave")
row1 = Buttons([Button("C4", @Syscall("pcspeaker.tone", {hz: 262, ms: $dur}), "primary"), Button("D4", @Syscall("pcspeaker.tone", {hz: 294, ms: $dur}), "primary"), Button("E4", @Syscall("pcspeaker.tone", {hz: 330, ms: $dur}), "primary"), Button("F4", @Syscall("pcspeaker.tone", {hz: 349, ms: $dur}), "primary")], "row")
row2 = Buttons([Button("G4", @Syscall("pcspeaker.tone", {hz: 392, ms: $dur}), "primary"), Button("A4", @Syscall("pcspeaker.tone", {hz: 440, ms: $dur}), "primary"), Button("B4", @Syscall("pcspeaker.tone", {hz: 494, ms: $dur}), "primary"), Button("C5", @Syscall("pcspeaker.tone", {hz: 523, ms: $dur}), "primary")], "row")
durSlider = Slider("Note Duration (ms)", 40, 400, $dur)
info = Callout("success", "Ring-0 Audio Driver Online", "Clicks trigger real x86 port 0x61 tones with zero AI roundtrips.")
footer = Buttons([Button("Pin Synth to /apps", @InstallApp("synth"), "secondary"), Button("Stop Tone", @Syscall("pcspeaker.stop", {}), "danger")], "row")
""",
    "plasma": """root = KernelPatch([shader, win], "Compiled & loaded Ring-0 plasma shader VM")
shader = KernelModule("plasma", "canvas", "y = 0; while (y < h) { x = 0; while (x < w) { v = sin(x * 3 + t * p) + cos(y * 3 - t * 2) + sin((x + y) * 2 + t); hue = (v + 3000) / 8; rect(x, y, 8, 8, hsv(hue, 235, 255)); x = x + 8; } y = y + 8; }")
$speed = 4
win = Window("Ring-0 Plasma VM", 580, 385, [hdr, canvas, speedSlider, footer])
hdr = CardHeader("Hot-Loaded KuiVm Shader", "Compiled to Ring-0 bytecode & drawing straight to framebuffer")
canvas = Canvas("plasma", 480, 200, $speed)
speedSlider = Slider("Shader Speed", 1, 12, $speed)
footer = Buttons([Button("Pin to /apps", @InstallApp("plasma"), "primary")], "row")
""",
    "theme": """root = KernelPatch([th, win], "Mutated OS compositor to Dark Classic theme")
th = Theme("#303840", "#C0C0C0", "#000080", "#000000")
win = Window("Theme Patched", 540, 184, [hdr, callout, btns])
hdr = CardHeader("Compositor Palette Mutated", "Applied live across Ring-0 desktop & windows")
callout = Callout("success", "Dark Classic Active", "Background #303840  |  Accent #000080")
btns = Buttons([Button("Restore Classic", @Syscall("theme.set", {bg: "#008080", accent: "#000080"}), "primary"), Button("Pin Theme Switcher", @InstallApp("themes"), "secondary")], "row")
""",
    "inspector": """root = KernelPatch([win], "Opened live Ring-0 Kernel Inspector")
mem = Query("sys.mem", {}, {used_kb: 0, total_kb: 1, ram_mb: 0, history: []})
info = Query("sys.info", {}, {ticks: 0, uptime_s: 0, pit_hz: 100, irqs: 0, modules: 0})
pci = Query("sys.pci", {}, {vendors: [], classes: [], ids: []})
$pit = 100
win = Window("Ring-0 Kernel Inspector", 620, 435, [hdr, stats, spark, tbl, pitRow, footer])
hdr = CardHeader("Live Hardware Telemetry", "Polled directly from x86 memory, PIT, and PCI bus")
stats = Row([Stat("Heap KB", mem.used_kb, mem.ram_mb + " MB RAM"), Stat("Uptime", info.uptime_s + "s", info.pit_hz + " Hz PIT"), Stat("Total IRQs", info.irqs, info.modules + " VMs")])
spark = Sparkline(mem.history)
tbl = Table([Col("Vendor", pci.vendors), Col("Class", pci.classes), Col("Device", pci.ids)])
pitRow = Buttons([Button("PIT 100Hz", @Syscall("pit.set_hz", {hz: 100}), "secondary"), Button("PIT 250Hz", @Syscall("pit.set_hz", {hz: 250}), "primary"), Button("Pin Inspector", @InstallApp("inspector"), "secondary")], "row")
footer = Callout("info", "Live Syscalls", "All values refresh in Ring-0 with zero model calls.")
""",
}


# Give the gateway the same layout examples that run in offline demo mode.
SYSTEM_PROMPT += "\nPC-Speaker Synth example\n" + DEMO_FALLBACKS["synth"]
SYSTEM_PROMPT += "\nLive pixel shader example\n" + DEMO_FALLBACKS["plasma"]


def pick_demo_fallback(prompt: str) -> str:
    low = prompt.lower()
    if any(k in low for k in ["synth", "speaker", "sound", "music", "audio", "piano", "beep"]):
        return DEMO_FALLBACKS["synth"]
    if any(k in low for k in ["plasma", "shader", "canvas", "visual", "life", "matrix", "star"]):
        return DEMO_FALLBACKS["plasma"]
    if any(k in low for k in ["theme", "cyber", "purple", "color", "palette", "dark"]):
        return DEMO_FALLBACKS["theme"]
    return DEMO_FALLBACKS["inspector"]


def send_line(sock: socket.socket, text: str) -> None:
    sock.sendall((text + "\n").encode("utf-8", errors="ignore"))


def stream_openui_gateway(sock: socket.socket, prompt: str, os_ctx: str) -> None:
    if DEMO_MODE:
        print(f"[BRIDGE][DEMO] Streaming local OpenUI Lang demo for {prompt!r}")
        send_line(sock, "KUI_BEGIN")
        for line in pick_demo_fallback(prompt).splitlines():
            send_line(sock, "OUI:" + line)
            time.sleep(0.08)
        send_line(sock, "KUI_END")
        return

    url = f"{BASE_URL}/chat/completions"
    payload = {
        "model": MODEL,
        "stream": True,
        "temperature": 0.35,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {
                "role": "user",
                "content": f"Current kui kernel state: {os_ctx}\nUser request: {prompt}",
            },
        ],
    }
    data = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {API_KEY}",
            "User-Agent": "kui-Ring0-Bridge/0.1",
        },
    )

    print(f"[BRIDGE] POST {url} model={MODEL} prompt={prompt!r}")
    send_line(sock, "KUI_BEGIN")
    line_buf = ""
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            for raw_line in resp:
                decoded = raw_line.decode("utf-8", errors="ignore").strip()
                if not decoded.startswith("data:"):
                    continue
                body = decoded[5:].strip()
                if body == "[DONE]":
                    break
                try:
                    ev = json.loads(body)
                except json.JSONDecodeError:
                    continue
                choices = ev.get("choices") or []
                if not choices:
                    continue
                delta = choices[0].get("delta") or {}
                chunk = delta.get("content") or ""
                if not chunk:
                    continue
                sys.stdout.write(chunk)
                sys.stdout.flush()
                line_buf += chunk
                while "\n" in line_buf:
                    one_line, line_buf = line_buf.split("\n", 1)
                    one_line = one_line.rstrip("\r")
                    if one_line.strip() and not one_line.strip().startswith("```"):
                        send_line(sock, "OUI:" + one_line)
            if line_buf.strip() and not line_buf.strip().startswith("```"):
                send_line(sock, "OUI:" + line_buf.rstrip("\r"))
        print("\n[BRIDGE] Stream finished -> KUI_END")
        send_line(sock, "KUI_END")
    except urllib.error.HTTPError as e:
        err_body = e.read().decode("utf-8", errors="ignore")[:180]
        print(f"[BRIDGE][HTTP {e.code}] {err_body}")
        send_line(sock, f"KUI_ERR:HTTP {e.code}")
        send_line(sock, "KUI_END")
    except Exception as e:
        print(f"[BRIDGE][ERR] {e}")
        send_line(sock, f"KUI_ERR:{str(e)[:80]}")
        send_line(sock, "KUI_END")


def main() -> None:
    mode = f"LIVE OpenUI Gateway ({MODEL} @ {BASE_URL})" if not DEMO_MODE else "DEMO MODE (set OPENUI_API_KEY for live OpenUI Gateway)"
    print(f"[BRIDGE] kui /dev/ai0 Serial Bridge starting — {mode}")
    print(f"[BRIDGE] Waiting for QEMU serial socket at {SOCK_PATH} ...")

    sock = None
    for _ in range(120):
        try:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.connect(SOCK_PATH)
            sock = s
            break
        except OSError:
            time.sleep(0.25)

    if sock is None:
        print(f"[BRIDGE] Could not connect to {SOCK_PATH}")
        sys.exit(1)

    print("[BRIDGE] Connected to kui COM1 (/dev/ai0)!")
    send_line(sock, "KUI_PONG")

    buf = b""
    while True:
        try:
            chunk = sock.recv(4096)
            if not chunk:
                print("[BRIDGE] QEMU closed serial socket. Exiting.")
                break
            buf += chunk
            while b"\n" in buf:
                raw, buf = buf.split(b"\n", 1)
                line = raw.decode("utf-8", errors="ignore").strip()
                if not line:
                    continue
                if line == "KUI_HELLO" or line == "KUI_PING":
                    send_line(sock, "KUI_PONG")
                elif line.startswith("KUI_PROMPT:"):
                    rest = line[len("KUI_PROMPT:") :]
                    if "|||" in rest:
                        prompt, os_ctx = rest.split("|||", 1)
                    else:
                        prompt, os_ctx = rest, ""
                    stream_openui_gateway(sock, prompt, os_ctx)
                else:
                    print(f"[KERNEL] {line}")
        except KeyboardInterrupt:
            break
        except OSError as e:
            print(f"[BRIDGE] Socket error: {e}")
            break


if __name__ == "__main__":
    main()
