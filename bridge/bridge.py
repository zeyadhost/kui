#!/usr/bin/env python3
"""
kui /dev/ai0 Serial Bridge -> OpenUI Gateway (https://api.thesys.dev/v1)
Streams real OpenUI Lang 1.0 directly into Ring-0 over QEMU COM1 UNIX socket.
Zero external dependencies (Python 3 stdlib only).
"""

import json
import os
import re
import socket
import stat
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

SOCK_PATH = os.environ.get("KUI_SOCK", "/tmp/kui-ai.sock")
BASE_URL = os.environ.get("OPENUI_BASE_URL", "https://api.thesys.dev/v1").rstrip("/")
MODEL = os.environ.get("OPENUI_MODEL", "google/gemini-4-neon-free")
API_KEY = os.environ.get("OPENUI_API_KEY", "").strip()
DEMO_MODE = "--demo" in sys.argv or (not API_KEY)
HOST_QMP = os.environ.get("KUI_HOST_QMP", "")

SYSTEM_PROMPT = r"""You write OpenUI Lang 1.0 programs for kui, an x86_64 kernel with a classic Win95 desktop compositor.

OUTPUT RULES:
- Output ONLY valid OpenUI Lang 1.0 statements (`name = Expression` or `$var = default`).
- No markdown fences (no ```), no prose, no explanations.
- For a window or kernel patch, start with `root = KernelPatch([op1, ..., win], "Short summary")` on line 1.
- For a taskbar widget, appearance request, installed desktop app, or system change use the matching command below as the root.
- Keep each statement on one line.

TASKBAR WIDGETS:
- Install with `root = TaskbarWidget("network-meter", 0, "Net", net.rx + " RX")`.
  On the next line: `net = Query("sys.net", {}, {rx: 0, tx: 0})`.
- Use a stable lowercase ID (letters, digits, hyphens, up to 24 characters). For an update,
  reuse the ID and replace 0 with its current revision from the widgets=[id@revision] context.
  The label is at most 18 characters. Keep the combined label and value short enough for a taskbar.
- A widget response is one widget command plus up to four named read-only Query bindings.
  Allowed queries: sys.net, sys.mem, sys.info, sys.rtc and sys.hw. Use empty query args and scalar
  fallback fields. The value can be a scalar expression referencing fields of these bindings.
- Undo with `root = UndoWidget("network-meter", 2)`, using the current revision in context.
  Undoing the initial install removes the widget. Widget commands take effect on complete replies.
- Use widget_error context to correct a previous rejected widget operation.

DESKTOP THEMES:
- For a change to desktop, window, or title bar colors, output exactly one statement:
  root = DesktopTheme("Pine", "#547180", "#D5D1C8", "#254F3E", "#151815")
- Arguments are name, desktop, window surface, active title bar, and body text.
  Use four #RRGGBB colors and body text that contrasts with the surface.
- The theme=[desktop,surface,accent,text] context shows the current palette.
  Copy those colors for roles the user asks you to retain. kui previews the whole
  desktop and provides its own Keep and Revert buttons.

DESKTOP SETUPS:
- When the user asks for a theme, app, and taskbar widget together, return one DesktopSetup.
  The desktop reviews and saves all three changes together and offers one Undo.
- Use this order and these binding names. Use the current revision from the installed and
  widgets context for each existing ID, or 0 for a new ID. All three components are required.
  root = DesktopSetup("Audio Workspace")
  theme = DesktopTheme("Dusk", "#292740", "#38364D", "#644779", "#F3EFF5")
  app = DesktopApp("room-mixer", 0, Mixer("Room Mixer", [Fader("level", "Output Level", 0, 100, 25), Fader("balance", "Balance", -100, 100, 0)]))
  widget = TaskbarWidget("activity", 0, "Net", net.rx + " RX " + net.tx + " TX")
  net = Query("sys.net", {}, {rx: 0, tx: 0})
- For /setup audio, propose the Audio Workspace shown here with the current revisions.
  Extra statements may only be read-only widget Query bindings.

INSTALLED DESKTOP APPS:
- Use one statement for Room Mixer and Network Watch installations or edits. Examples:
  root = DesktopApp("room-mixer", 0, Mixer("Room Mixer", [Fader("level", "Output Level", 0, 100, 25)]))
  root = DesktopApp("network-watch", 0, NetworkWatch("Network Watch", false))
- Install with revision 0. For an edit, including `/app edit ID ...`, take the ID and current revision
  from installed=[id@revision,...] and use edit_source=[current statement] in context when available.
  Output the full updated definition. Keep the ID, layout kind, and existing fader keys.
- A Mixer is a saved set of controls, with one to three faders. Fader arguments are key, label,
  integer minimum, maximum, and default. Keys are lowercase letters, digits and underscores,
  start with a letter, and are at most 16 characters. Bounds are within -1000..1000.
  To add balance use Fader("balance", "Balance", -100, 100, 0) alongside the existing fader.
  Room Mixer's "level" and "balance" control AC'97 output. Keep these ranges and keys.
- NetworkWatch tracks real link changes while the window is closed. Its second argument enables
  a downtime column measured in minutes. Keep the ID "network-watch". The kernel stores the log separately.
- To open an offline workspace on Ethernet link loss and restore the desktop on reconnect, include
  a DesktopTheme as the third NetworkWatch argument:
  root = DesktopApp("network-watch", 0, NetworkWatch("Offline Desk", true, DesktopTheme("Offline Desk", "#381D27", "#382D36", "#962D40", "#FFF1E4")))
  This palette applies only while the Ethernet link is down.
- For a native stopwatch front end, use:
  root = DesktopApp("stopwatch", 0, Stopwatch("Stopwatch", "Elapsed", "Start", "Pause", "Reset"))
  The arguments are the window title, elapsed time label, and the labels for start, pause, and reset.
  The controls call a native Ring-3 process. A layout edit can change the labels while that process runs.
  To protect that native process against faults, add a final true argument:
  root = DesktopApp("stopwatch", 0, Stopwatch("Process Rescue", "Elapsed", "Start", "Pause", "Reset", true))
  The approved rule relaunches the faulted process from its most recent stopwatch report.
  Use /protect stopwatch for that rule, and /workspace offline for the offline workspace above.
- For a front end for kui's Linux text utility, output one installed app:
  root = DesktopApp("linux-tool", 0, LinuxTool("Text Tools", [Tool("Count words", "words"), Tool("Uppercase", "uppercase")]))
  LinuxTool takes a title and one to three Tool(label, mode) controls. Valid modes are
  "words", "uppercase", and "reverse". Pick and order only the controls the user requested.
  The installed app already provides a writable stdin text field, process status, and stdout.
  The button launches the bundled Linux ELF inside kui, without calling the gateway again.
  If the user wants a panel for the ELF supplied through KUI_LINUX_ELF, use
  Tool("Run program", "program"). It passes the field to that boot-loaded ELF's stdin.
  The "program" control takes no arguments and cannot select a different binary.
  Use ID "linux-tool" and its revision from installed=[id@revision] for updates.
- Use short plain ASCII titles and labels. The desktop provides Keep and Revert and retains settings
  and history across edits. Ordinary temporary apps continue to use KernelPatch.

SYSTEM CHANGES:
- To change the kernel PIT timer, output exactly one statement such as `root = SystemChange("timer", 250)`.
  Supported rates are 100 and 250 Hz. The desktop reviews the change before applying it.
- To connect or disconnect this VM's virtual Ethernet cable, output exactly one statement
  `root = SystemChange("cable", true)` for connect or `root = SystemChange("cable", false)` for disconnect.
  The host supports this when its QEMU control connection is enabled. Never include another operation.

DESIGN & COPY RULES (write like a real 1995 desktop app, NOT an AI demo):
- Short, plain window titles: "Synth", "Plasma", "Hardware", "Calculator", "Theme". Never write "Ring-0", "Hot-Loaded", "AI-Powered", or "KuiVm" in UI text.
- Short, plain button labels: "C4", "Stop", "Reset", "100 Hz", "Close".
- Use variant "secondary" for regular buttons and button grids (like piano keys). Use "primary" for at most ONE main action button per window.
- Do NOT add a "Pin" or "Save to /apps" button inside the window body; the window status bar already has a Save button.
- Do NOT add boastful Callout boxes explaining how the kernel works. Use Callout only for real warnings or helpful tips.
- Group related controls cleanly with GroupBox("Title", [...]), Tabs([TabItem(...)]), and Row([...]).

KERNEL PATCH COMPONENTS:
- KernelPatch(itemsArray, summaryStr)
- HardwareDriver(deviceStr, configObj) -> e.g. HardwareDriver("pcspeaker", {port: 0x61, baseHz: 440}) or HardwareDriver("pit", {hz: 200})
- KernelModule(nameStr, kindStr, vmCodeStr) -> compiles & loads a sandboxed integer bytecode program:
  - Vars: w, h, t (PIT ticks), p (Canvas slider param), mx, my (mouse), mem[0..2047], locals
  - Control: if (c) { ... } else { ... }  while (c) { ... }  return val;
  - Builtins: px(x,y,col), rect(x,y,rw,rh,col), clear(col), beep(hz,ms), ticks(), rand(), sin(deg), cos(deg), rgb(r,g,b), hsv(h,s,v), abs(n), min(a,b), max(a,b), clamp(v,lo,hi)
  - For smooth Canvas rendering, draw blocks with rect(x, y, 8, 8, col).
- SyscallDef(nameStr, vmCodeStr, descStr) -> adds callable @Syscall("name", {a: ..., b: ...})
- KernelTask(nameStr, hzInt, moduleNameStr) -> runs module at hz (1..20)
- FsWrite(pathStr, contentStr) -> writes a file into VFS

UI COMPONENTS (positional args):
- Window(title, width, height, childrenArray) -> width 440..600; compositor auto-fits height
- Stack(childrenArray, direction?)  /  Row(childrenArray)  /  GroupBox(title, childrenArray)  /  Card(childrenArray, title?)
- Header(title, subtitle?)  /  CardHeader(title, subtitle?)
- TextContent(text, size?) -> "large-heavy" | "normal" | "muted" | "accent"
- Stat(label, value, subtext?)
- Badge(label, variant?) -> "accent" | "success" | "warn" | "error" | "info"
- Callout(variant, title, body)
- Divider()
- Progress(label, value, max)
- Sparkline(numArray)
- BarChart(labelsArray, valuesArray)
- Table([Col("Header", strArray), ...])
- Button(label, action, variant?) -> "secondary" (default) | "primary" | "danger"
- Buttons(buttonsArray, direction?)
- Slider(label, min, max, $var)
- Toggle(label, $var)
- Tabs([TabItem(val, label, contentNode), ...])
- Canvas(moduleName, width, height, paramExpr?)
- LogView(linesArray, header?)

KERNEL QUERIES:
- Query("sys.mem", {}, {used_kb: 0, total_kb: 1, free_kb: 0, ram_mb: 0, history: []})
- Query("sys.info", {}, {ticks: 0, uptime_s: 0, pit_hz: 100, irqs: 0, drivers: 0, modules: 0, tasks: 0, speaker_hz: 0})
- Query("sys.rtc", {}, {time: "00:00:00", date: "2026-12-10"})
- Query("sys.pci", {}, {count: 0, vendors: [], classes: [], ids: []})
- Query("sys.tasks", {}, {names: [], hz: [], runs: []})
- Query("sys.procs", {}, {pids: [], names: [], rings: [], ticks: [], syscalls: [], switches: 0, total_syscalls: 0})
- Query("sys.net", {}, {ip: "0.0.0.0", gateway: "0.0.0.0", mac: "-", rx: 0, tx: 0, ping_label: "Not tested"})
- Query("sys.hw", {}, {cpus_online: 1, cpus_total: 1, usb_ports: 0, usb_connected: 0, audio_name: "AC97 PCM"})
- Query("sys.logs", {}, [])
- Query("sys.widgets", {}, {count: 0, ids: [], labels: [], values: [], revisions: []})
- Query("sys.widget", {id: "network-meter"}, {label: "Network", value: "--", revision: 0})

ACTIONS:
- @Set($var, value)  /  @Reset($var)  /  @CloseWindow()
- @Syscall("audio.play", {hz: 440, ms: 200, wave: 0}) -> wave: 0=sine, 1=triangle, 2=square, 3=chord (Intel AC97 48kHz stereo PCM, falls back to PC speaker)
- @Syscall("audio.stop", {})
- @Syscall("pcspeaker.tone", {hz: 440, ms: 140})  /  @Syscall("pcspeaker.stop", {})
- @Syscall("proc.spawn", {name: "worker"})  /  @Syscall("proc.kill", {pid: 2})
- @Syscall("net.ping", {ip: "10.0.2.2"})
- @Syscall("pit.set_hz", {hz: 200})
- @Syscall("task.stop", {name: "..."})
- @ToAssistant("follow-up prompt")
- Action([@Set(...), @Syscall(...)])

"""

DEMO_FALLBACKS = {
    "synth": """root = KernelPatch([drv, win], "Loaded PC speaker driver")
drv = HardwareDriver("pcspeaker", {port: 0x61, baseHz: 440})
sys = Query("sys.info", {}, {speaker_hz: 0})
$dur = 140
win = Window("Synth", 520, 310, [keys_box, ctrl_box, footer])
keys_box = GroupBox("Keyboard", [row1, row2])
row1 = Buttons([Button("C4", @Syscall("pcspeaker.tone", {hz: 262, ms: $dur}), "secondary"), Button("D4", @Syscall("pcspeaker.tone", {hz: 294, ms: $dur}), "secondary"), Button("E4", @Syscall("pcspeaker.tone", {hz: 330, ms: $dur}), "secondary"), Button("F4", @Syscall("pcspeaker.tone", {hz: 349, ms: $dur}), "secondary")], "row")
row2 = Buttons([Button("G4", @Syscall("pcspeaker.tone", {hz: 392, ms: $dur}), "secondary"), Button("A4", @Syscall("pcspeaker.tone", {hz: 440, ms: $dur}), "secondary"), Button("B4", @Syscall("pcspeaker.tone", {hz: 494, ms: $dur}), "secondary"), Button("C5", @Syscall("pcspeaker.tone", {hz: 523, ms: $dur}), "secondary")], "row")
ctrl_box = GroupBox("Output", [Slider("Duration (ms)", 40, 400, $dur)])
footer = Buttons([Button("Stop", @Syscall("pcspeaker.stop", {}), "primary"), Button("Close", @CloseWindow(), "secondary")], "row")
""",
    "plasma": """root = KernelPatch([shader, win], "Loaded plasma shader")
shader = KernelModule("plasma", "canvas", "y = 0; while (y < h) { x = 0; while (x < w) { v = sin(x * 3 + t * p) + cos(y * 3 - t * 2) + sin((x + y) * 2 + t); hue = (v + 3000) / 8; rect(x, y, 8, 8, hsv(hue, 235, 255)); x = x + 8; } y = y + 8; }")
$speed = 4
win = Window("Plasma", 520, 330, [canvas, Slider("Speed", 1, 12, $speed), footer])
canvas = Canvas("plasma", 488, 196, $speed)
footer = Buttons([Button("Reset", @Reset($speed), "secondary"), Button("Close", @CloseWindow(), "primary")], "row")
""",
    "theme": 'root = DesktopTheme("Pine", "#547180", "#D5D1C8", "#254F3E", "#151815")',
    "theme dusk": 'root = DesktopTheme("Dusk", "#292740", "#38364D", "#644779", "#F3EFF5")',
    "inspector": """root = KernelPatch([win], "Opened Hardware monitor")
mem = Query("sys.mem", {}, {used_kb: 0, total_kb: 1, ram_mb: 0, history: []})
info = Query("sys.info", {}, {ticks: 0, uptime_s: 0, pit_hz: 100, irqs: 0, modules: 0})
pci = Query("sys.pci", {}, {vendors: [], classes: [], ids: []})
win = Window("Hardware", 560, 410, [stats, Sparkline(mem.history), tbl, footer])
stats = Row([Stat("Heap", mem.used_kb + " KB", mem.ram_mb + " MB RAM"), Stat("Uptime", info.uptime_s + "s", info.pit_hz + " Hz"), Stat("Interrupts", info.irqs, info.modules + " modules")])
tbl = Table([Col("Vendor", pci.vendors), Col("Device", pci.classes), Col("ID", pci.ids)])
footer = Buttons([Button("100 Hz", @Syscall("pit.set_hz", {hz: 100}), "secondary"), Button("250 Hz", @Syscall("pit.set_hz", {hz: 250}), "secondary"), Button("Close", @CloseWindow(), "primary")], "row")
""",
}


# Give the gateway the same layout examples that run in offline demo mode.
SYSTEM_PROMPT += "\nPC-Speaker Synth example\n" + DEMO_FALLBACKS["synth"]
SYSTEM_PROMPT += "\nLive pixel shader example\n" + DEMO_FALLBACKS["plasma"]


def current_revision(os_ctx: str, registry: str, app_id: str) -> str:
    prefix = f"{registry}=["
    for part in os_ctx.split(";"):
        if part.startswith(prefix) and part.endswith("]"):
            for entry in part[len(prefix):-1].split(","):
                name, _, version = entry.partition("@")
                if name == app_id and version.isascii() and version.isdecimal():
                    return version
    return "0"


def demo_widget(prompt: str, os_ctx: str) -> str:
    if prompt not in ("widget", "widget memory", "widget undo"):
        return ""
    revision = current_revision(os_ctx, "widgets", "activity")
    if prompt == "widget undo":
        return f'root = UndoWidget("activity", {revision})'
    if prompt == "widget memory":
        return (
            f'root = TaskbarWidget("activity", {revision}, "Memory", mem.used_kb + " KB")\n'
            'mem = Query("sys.mem", {}, {used_kb: 0})'
        )
    return (
        f'root = TaskbarWidget("activity", {revision}, "Net", net.rx + " RX " + net.tx + " TX")\n'
        'net = Query("sys.net", {}, {rx: 0, tx: 0})'
    )


def demo_app(prompt: str, os_ctx: str) -> str:
    if prompt == "linux program":
        revision = current_revision(os_ctx, "installed", "linux-tool")
        return f'root = DesktopApp("linux-tool", {revision}, LinuxTool("Linux Input", [Tool("Run program", "program")]))'
    if prompt == "linux tools":
        revision = current_revision(os_ctx, "installed", "linux-tool")
        return (
            f'root = DesktopApp("linux-tool", {revision}, LinuxTool("Text Tools", '
            '[Tool("Count words", "words"), Tool("Uppercase", "uppercase"), Tool("Reverse", "reverse")]))'
        )
    if prompt in ("protect stopwatch", "if this stopwatch crashes, bring it back where it left off."):
        revision = current_revision(os_ctx, "installed", "stopwatch")
        return f'root = DesktopApp("stopwatch", {revision}, Stopwatch("Process Rescue", "Elapsed", "Start", "Pause", "Reset", true))'
    if prompt in ("workspace offline", "when ethernet drops, open an offline workspace. restore my desktop when it comes back."):
        revision = current_revision(os_ctx, "installed", "network-watch")
        theme = 'DesktopTheme("Offline Desk", "#381D27", "#382D36", "#962D40", "#FFF1E4")'
        return f'root = DesktopApp("network-watch", {revision}, NetworkWatch("Offline Desk", true, {theme}))'
    if prompt == "stopwatch":
        return 'root = DesktopApp("stopwatch", 0, Stopwatch("Stopwatch", "Elapsed", "Start", "Pause", "Reset"))'
    if prompt == "app edit stopwatch rename the controls":
        revision = current_revision(os_ctx, "installed", "stopwatch")
        return f'root = DesktopApp("stopwatch", {revision}, Stopwatch("Stopwatch", "Time elapsed", "Go", "Hold", "Clear"))'
    if prompt in ("room mixer", "app edit room-mixer add a balance slider"):
        faders = 'Fader("level", "Output Level", 0, 100, 25)'
        revision = "0"
        if prompt.startswith("app edit"):
            revision = current_revision(os_ctx, "installed", "room-mixer")
            faders += ', Fader("balance", "Balance", -100, 100, 0)'
        return f'root = DesktopApp("room-mixer", {revision}, Mixer("Room Mixer", [{faders}]))'
    if prompt in ("network watch", "app edit network-watch show downtime in minutes"):
        editing = prompt.startswith("app edit")
        revision = current_revision(os_ctx, "installed", "network-watch") if editing else "0"
        downtime = "true" if editing else "false"
        return f'root = DesktopApp("network-watch", {revision}, NetworkWatch("Network Watch", {downtime}))'
    return ""


def pick_demo_fallback(prompt: str, os_ctx: str = "") -> str:
    low = prompt.lower()
    command = low.lstrip("/").strip()
    if command == "setup audio" or command.startswith("set up an audio workspace"):
        theme = DEMO_FALLBACKS["theme dusk"].replace("root =", "theme =", 1)
        mixer = demo_app("app edit room-mixer add a balance slider", os_ctx).replace("root =", "app =", 1)
        widget = demo_widget("widget", os_ctx).replace("root =", "widget =", 1)
        return "\n".join(('root = DesktopSetup("Audio Workspace")', theme, mixer, widget))
    if command in ("timer 100", "timer 250"):
        return f'root = SystemChange("timer", {command.split()[1]})'
    if command in ("cable connect", "cable disconnect"):
        up = "true" if command == "cable connect" else "false"
        return f'root = SystemChange("cable", {up})'
    widget = demo_widget(command, os_ctx)
    if widget:
        return widget
    app = demo_app(command, os_ctx)
    if app:
        return app
    if command == "theme dusk":
        return DEMO_FALLBACKS["theme dusk"]
    if any(k in low for k in ["synth", "speaker", "sound", "music", "audio", "piano", "beep"]):
        return DEMO_FALLBACKS["synth"]
    if any(k in low for k in ["plasma", "shader", "canvas", "visual", "life", "matrix", "star"]):
        return DEMO_FALLBACKS["plasma"]
    if any(k in low for k in ["theme", "cyber", "purple", "color", "palette", "dark"]):
        return DEMO_FALLBACKS["theme"]
    return DEMO_FALLBACKS["inspector"]


def send_line(sock: socket.socket, text: str) -> None:
    sock.sendall((text + "\n").encode("utf-8", errors="ignore"))


def set_virtual_cable(up: bool) -> str:
    if not HOST_QMP:
        return "disabled"
    try:
        with socket.socket(socket.AF_UNIX) as qmp:
            qmp.settimeout(2)
            qmp.connect(HOST_QMP)
            with qmp.makefile("rb") as incoming:
                def receive():
                    raw = incoming.readline(8192)
                    if not raw:
                        raise ValueError("QMP closed the connection")
                    return json.loads(raw)

                def execute(name, arguments=None):
                    request = {"execute": name, "id": name}
                    if arguments is not None:
                        request["arguments"] = arguments
                    send_line(qmp, json.dumps(request))
                    for _ in range(16):
                        response = receive()
                        if response.get("id") != name:
                            continue
                        if "return" in response:
                            return response["return"]
                        break
                    raise ValueError(f"QMP command failed: {name}")

                if "QMP" not in receive():
                    return "failed"
                execute("qmp_capabilities")
                kvm = execute("query-kvm").get("enabled", False)
                execute("set_link", {"name": "kui-net", "up": up})
                return "kvm" if kvm else "tcg"
    except (OSError, ValueError) as error:
        print(f"[BRIDGE][QMP] {error}")
        return "failed"


def stream_openui_gateway(sock: socket.socket, prompt: str, os_ctx: str) -> None:
    if DEMO_MODE:
        print(f"[BRIDGE][DEMO] Streaming local OpenUI Lang demo for {prompt!r}")
        send_line(sock, "KUI_BEGIN")
        for line in pick_demo_fallback(prompt, os_ctx).splitlines():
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
    done = False
    finish_reason = None
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            print(f"[BRIDGE][HTTP {resp.status}]")
            for raw_line in resp:
                decoded = raw_line.decode("utf-8", errors="ignore").strip()
                if not decoded.startswith("data:"):
                    continue
                body = decoded[5:].strip()
                if body == "[DONE]":
                    done = True
                    break
                try:
                    ev = json.loads(body)
                except json.JSONDecodeError:
                    continue
                choices = ev.get("choices") or []
                if not choices:
                    continue
                finish_reason = choices[0].get("finish_reason") or finish_reason
                delta = choices[0].get("delta") or {}
                chunk = delta.get("content") or ""
                if not chunk:
                    continue
                line_buf += chunk
                while "\n" in line_buf:
                    one_line, line_buf = line_buf.split("\n", 1)
                    one_line = one_line.rstrip("\r")
                    if one_line.strip() and not one_line.strip().startswith("```"):
                        send_line(sock, "OUI:" + one_line)
            if finish_reason not in (None, "stop") or (not done and finish_reason != "stop"):
                send_line(sock, "KUI_ERR:Incomplete response")
                send_line(sock, "KUI_END")
                return
            if line_buf.strip() and not line_buf.strip().startswith("```"):
                send_line(sock, "OUI:" + line_buf.rstrip("\r"))
        print("\n[BRIDGE] Stream finished -> KUI_END")
        send_line(sock, "KUI_END")
    except urllib.error.HTTPError as e:
        # A provider error can echo the Authorization header.
        e.close()
        print(f"[BRIDGE][HTTP {e.code}]")
        send_line(sock, f"KUI_ERR:HTTP {e.code}")
        send_line(sock, "KUI_END")
    except Exception as e:
        print(f"[BRIDGE][ERR] {type(e).__name__}")
        send_line(sock, "KUI_ERR:Bridge request failed")
        send_line(sock, "KUI_END")


VIEWER_TITLE_MAX_LEN = 24
VIEWER_MAX_RESPONSE_BYTES = 16384
VIEWER_TIMEOUT_SECONDS = 30
VIEWER_FIXTURES = {
    "log": 'root = FileViewer("Log viewer", Lines(), [Search(), ErrorsOnly()])',
    "csv": 'root = FileViewer("CSV viewer", Csv(), [Search()])',
}
VIEWER_SPECS = {
    "log": (
        re.compile(
            r'^root *= *FileViewer\( *"([^"\\]{1,24})" *, *Lines\( *\) *, *\[ *Search\( *\) *, *ErrorsOnly\( *\) *\] *\)$'
        ),
        "Lines(), [Search(), ErrorsOnly()]",
    ),
    "csv": (
        re.compile(
            r'^root *= *FileViewer\( *"([^"\\]{1,24})" *, *Csv\( *\) *, *\[ *Search\( *\) *\] *\)$'
        ),
        "Csv(), [Search()]",
    ),
}
VIEWER_SYSTEM_PROMPT = (
    "You write one single-line OpenUI Lang 1.0 FileViewer definition for kui.\n"
    "Output ONLY one line. No markdown fences, no prose, no explanations, no extra statements.\n"
    "Exact allowed forms:\n"
    '- log: root = FileViewer("<title>", Lines(), [Search(), ErrorsOnly()])\n'
    '- csv: root = FileViewer("<title>", Csv(), [Search()])\n'
    "Title rules: 1 to 24 printable ASCII characters, no quotes or slashes."
)
VIEWER_USER_PROMPTS = {
    "log": 'Generate one FileViewer definition for kind "log".',
    "csv": 'Generate one FileViewer definition for kind "csv".',
}


def is_safe_viewer_title(title: str) -> bool:
    return (
        1 <= len(title) <= VIEWER_TITLE_MAX_LEN
        and title == title.strip()
        and all(0x20 <= ord(ch) <= 0x7E and ch not in ('"', "\\", "/") for ch in title)
    )


def parse_viewer_request(line: str) -> tuple[str, str] | None:
    if not line.startswith("KUI_VIEWER:"):
        return None
    request_id, sep, kind = line.removeprefix("KUI_VIEWER:").partition(":")
    if sep != ":" or not (request_id.isascii() and request_id.isdecimal() and len(request_id) <= 20):
        return None
    return request_id, kind


def validate_viewer_source(kind: str, raw_text: str) -> str | None:
    spec = VIEWER_SPECS.get(kind)
    if spec is None or not isinstance(raw_text, str):
        return None
    text = raw_text.strip()
    if not text:
        return None
    lines = text.splitlines()
    if (
        len(lines) == 3
        and lines[0].strip().startswith("```")
        and lines[2].strip() == "```"
    ):
        lines = [lines[1]]
    if len(lines) != 1:
        return None
    candidate = lines[0].strip()
    pattern, canonical_tail = spec
    match = pattern.fullmatch(candidate)
    if match is None:
        return None
    title = match.group(1)
    if not is_safe_viewer_title(title):
        return None
    return f'root = FileViewer("{title}", {canonical_tail})'


def request_viewer_gateway(kind: str, request_id: str) -> str | None:
    user_prompt = VIEWER_USER_PROMPTS.get(kind)
    if user_prompt is None:
        return None
    url = f"{BASE_URL}/chat/completions"
    payload = {
        "model": MODEL,
        "stream": False,
        "temperature": 0.2,
        "max_tokens": 96,
        "messages": [
            {"role": "system", "content": VIEWER_SYSTEM_PROMPT},
            {"role": "user", "content": user_prompt},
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
    print(f"[BRIDGE][VIEWER] POST {url} model={MODEL} id={request_id} kind={kind}")
    try:
        with urllib.request.urlopen(req, timeout=VIEWER_TIMEOUT_SECONDS) as resp:
            raw_body = resp.read(VIEWER_MAX_RESPONSE_BYTES + 1)
        if len(raw_body) > VIEWER_MAX_RESPONSE_BYTES:
            print(f"[BRIDGE][VIEWER][ERR] id={request_id} response exceeded {VIEWER_MAX_RESPONSE_BYTES} bytes")
            return None
        body = json.loads(raw_body.decode("utf-8"))
    except urllib.error.HTTPError as e:
        e.close()
        print(f"[BRIDGE][VIEWER][HTTP {e.code}] id={request_id}")
        return None
    except Exception as e:
        print(f"[BRIDGE][VIEWER][ERR] id={request_id} {type(e).__name__}")
        return None

    if not isinstance(body, dict):
        print(f"[BRIDGE][VIEWER][ERR] id={request_id} non-object JSON response")
        return None
    choices = body.get("choices")
    if not isinstance(choices, list) or not choices or not isinstance(choices[0], dict):
        print(f"[BRIDGE][VIEWER][ERR] id={request_id} missing choices")
        return None
    choice = choices[0]
    finish_reason = choice.get("finish_reason")
    if finish_reason not in (None, "stop"):
        print(f"[BRIDGE][VIEWER][ERR] id={request_id} incomplete finish_reason={finish_reason!r}")
        return None
    message = choice.get("message")
    content = message.get("content") if isinstance(message, dict) else None
    validated = validate_viewer_source(kind, content) if isinstance(content, str) else None
    if validated is None:
        print(f"[BRIDGE][VIEWER][ERR] id={request_id} rejected invalid viewer definition for kind={kind}")
        return None
    print(f"[BRIDGE][VIEWER] id={request_id} kind={kind} -> {validated}")
    return validated


def build_viewer_reply(request_id: str, kind: str) -> str:
    if kind not in VIEWER_FIXTURES:
        print(f"[BRIDGE][VIEWER][ERR] id={request_id} rejected unsupported viewer kind")
        return f"KUI_VIEWER_REPLY:{request_id}:ERROR"
    if DEMO_MODE:
        source = VIEWER_FIXTURES[kind]
        print(f"[BRIDGE][DEMO][VIEWER] id={request_id} kind={kind} fixture: {source}")
        return f"KUI_VIEWER_REPLY:{request_id}:{source}"
    source = request_viewer_gateway(kind, request_id)
    if source is None:
        return f"KUI_VIEWER_REPLY:{request_id}:ERROR"
    return f"KUI_VIEWER_REPLY:{request_id}:{source}"


def handle_serial_line(sock: socket.socket, line: str) -> None:
    if line == "KUI_HELLO" or line == "KUI_PING":
        send_line(sock, "KUI_PONG")
    elif line.startswith("KUI_SYNC:"):
        send_line(sock, "KUI_SYNCED:" + line.removeprefix("KUI_SYNC:"))
    elif line.startswith("KUI_HOST_CABLE:"):
        sequence, _, up = line.removeprefix("KUI_HOST_CABLE:").partition(":")
        if sequence.isascii() and sequence.isdecimal() and len(sequence) <= 20 and up in ("0", "1"):
            result = set_virtual_cable(up == "1")
            send_line(sock, f"KUI_HOST_RESULT:{sequence}:{result}")
    elif line.startswith("KUI_VIEWER:"):
        parsed = parse_viewer_request(line)
        if parsed is None:
            print("[BRIDGE][VIEWER][ERR] Ignoring malformed viewer request")
            return
        request_id, kind = parsed
        send_line(sock, build_viewer_reply(request_id, kind))
    elif line.startswith("KUI_PROMPT:"):
        rest = line[len("KUI_PROMPT:") :]
        if "|||" in rest:
            prompt, os_ctx = rest.split("|||", 1)
        else:
            prompt, os_ctx = rest, ""
        stream_openui_gateway(sock, prompt, os_ctx)
    else:
        print(f"[KERNEL] {line}")


def nebius_settings(path):
    """Read the host-only bridge profile without sourcing shell commands."""
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        info = os.fstat(f.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                or stat.S_IMODE(info.st_mode) != 0o600 or not 0 < info.st_size <= 8192):
            raise ValueError
        data = f.read(8193)
    if len(data) != info.st_size:
        raise ValueError
    settings = {}
    for line in data.decode("ascii").splitlines():
        if not line or line.startswith("#"):
            continue
        name, sep, value = line.partition("=")
        if not sep or name in settings or not re.fullmatch(r"[!-~]+", value):
            raise ValueError
        settings[name] = value
    if set(settings) != {"OPENUI_API_KEY", "OPENUI_BASE_URL", "OPENUI_MODEL"}:
        raise ValueError
    url = settings["OPENUI_BASE_URL"].rstrip("/")
    if url not in (
        "https://api.tokenfactory.nebius.com/v1",
        "https://api.tokenfactory.us-north1.nebius.com/v1",
        "https://api.studio.nebius.com/v1",
    ):
        raise ValueError
    model = settings["OPENUI_MODEL"]
    if not re.fullmatch(r"[a-zA-Z0-9./_:-]{1,160}", model):
        raise ValueError
    return settings["OPENUI_API_KEY"], url, model


class NoRedirect(urllib.request.HTTPRedirectHandler):
    # Do not forward a Bearer header to a redirect target.
    def redirect_request(self, *args, **kwargs):
        return None


def main() -> None:
    global API_KEY, BASE_URL, MODEL, DEMO_MODE
    if "--nebius" in sys.argv:
        if "--demo" in sys.argv:
            sys.exit("Choose --demo or --nebius")
        try:
            API_KEY, BASE_URL, MODEL = nebius_settings(Path.home()/".config/kui/nebius.env")
        except (OSError, ValueError):
            sys.exit("Check ~/.config/kui/nebius.env (private mode 0600, key, base URL and model)")
        urllib.request.install_opener(urllib.request.build_opener(NoRedirect()))
        DEMO_MODE = False
    mode = f"LIVE ({MODEL} @ {BASE_URL})" if not DEMO_MODE else "DEMO MODE (set OPENUI_API_KEY for live OpenUI Gateway)"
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
                handle_serial_line(sock, line)
        except KeyboardInterrupt:
            break
        except OSError as e:
            print(f"[BRIDGE] Socket error: {e}")
            break


if __name__ == "__main__":
    main()
