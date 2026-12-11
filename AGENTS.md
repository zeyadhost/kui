# AGENTS.md

- Run `make check`. Framebuffer tests compile the real renderer through [tests/framebuffer.rs](tests/framebuffer.rs).
- For Compact colors, focus, tab seams, or dialog bounds, use [ControlStyle and the shared layout helpers](kernel/src/gfx/controls.rs). For caption hits and Classic chrome, start at [draw_window_frame](kernel/src/gfx/win95.rs). Preserve Classic behavior when changing Compact.
- Track unfinished work in [GitHub issues](https://github.com/zeyadhost/kui/issues). [check-repo.py](scripts/check-repo.py) rejects tracked plan folders and PR notes.
