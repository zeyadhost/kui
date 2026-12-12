# AGENTS.md

- Read `~/.capy/drive/captain-bugatti/handoffs/kui-bridge.md` at session start. Log each milestone under `## From T3 Code` via `~/kui-bridge/t3 log "change" "passed" "next" "blocked"`. Use `push` instead of `log` for main pushes. After a separate main push run `~/kui-bridge/t3 notify "change"`. Keep all fields free of keys, tokens and personal data.
- Run `make check`. [Framebuffer tests](tests/framebuffer.rs) use the real renderer.
- Compact colors, focus, seams and dialog bounds use [ControlStyle and layout helpers](kernel/src/gfx/controls.rs). Preserve Classic. Caption hits and Classic chrome start at [draw_window_frame](kernel/src/gfx/win95.rs).
- Track unfinished work in [GitHub issues](https://github.com/zeyadhost/kui/issues). No tracked plans or PR notes.
- All delegations, including nested ones, prefer GPT-6.3 Astra. Any GPT on the three accounts is allowed. Conserve other Business usage. Devin only SWE 2.1 at any effort. Gemini only Gemini models. Pi (Qoder) any model.
