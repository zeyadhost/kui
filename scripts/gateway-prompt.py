"""Embed the bridge's static instructions and offline examples, never host settings."""
import json
import os
import re
import runpy

os.environ.clear()
bridge = runpy.run_path("bridge/bridge.py")
for name, value in [
    ("model", bridge["MODEL"]),
    ("instructions", bridge["SYSTEM_PROMPT"]),
    *[("demo_" + name, bridge["DEMO_FALLBACKS"][name])
      for name in ("synth", "plasma", "inspector", "theme")],
]:
    print(f"static const char {name}[] = {json.dumps(value, ensure_ascii=False)};")

# Only fixed examples can emit code here. Guest context supplies decimal revisions,
# never program text. Use the same selection and layouts as the serial demo.
print("static int demo_command(const char *command, const char *ctx) {")
for command in (
    "room mixer", "network watch", "stopwatch", "protect stopwatch", "workspace offline",
    "linux tools", "linux program", "setup audio", "theme dusk", "widget", "widget memory",
    "widget output", "widget undo", "app edit room-mixer add a balance slider",
    "app edit stopwatch rename the controls", "app edit network-watch show downtime in minutes",
):
    source = bridge["pick_demo_fallback"](command, None)
    parts = re.split(r"\{(installed|widgets):([a-z-]+)\}", source)
    calls = [f"content({json.dumps(parts[0])})"]
    for i in range(1, len(parts), 3):
        registry, ident, tail = parts[i:i+3]
        calls.extend([f'demo_revision(ctx, ";{registry}=[", "{ident}@")', f"content({json.dumps(tail)})"])
    print(f'    if (!strcasecmp(command, "{command}")) return ' + ' && '.join(calls) + ';')
print("    return -1;\n}")
