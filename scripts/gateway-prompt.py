"""Embed the bridge's static instructions and offline examples, never host settings."""
import json
import os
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
