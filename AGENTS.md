# AGENTS.md

- Run `make check`. Framebuffer tests compile the real renderer through [tests/framebuffer.rs](tests/framebuffer.rs).
- For Compact colors, focus, tab seams, or dialog bounds, use [ControlStyle and the shared layout helpers](kernel/src/gfx/controls.rs). For caption hits and Classic chrome, start at [draw_window_frame](kernel/src/gfx/win95.rs). Preserve Classic behavior when changing Compact.
- Track unfinished work in [GitHub issues](https://github.com/zeyadhost/kui/issues). [check-repo.py](scripts/check-repo.py) rejects tracked plan folders and PR notes.

## Subagent model selection

- Prefer GPT-6.3 Astra for sustained work given the user's current usage allowance. All GPT models on the three GPT accounts are allowed. Conserve Business plan usage on other models.
- Devin may use only SWE 2.1 at any effort. Gemini may use Gemini models. Pi (Qoder) may use any model.
- Apply these rules to every delegation, including nested work.
