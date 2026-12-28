# AGENTS.md

- First read `~/.capy/drive/captain-bugatti/handoffs/kui-bridge.md`.
- Log each milestone under `## From T3 Code` with `~/kui-bridge/t3 log "change" "passed" "next" "blocked"`. For main pushes use `push` instead of `log`. After a separate main push run `~/kui-bridge/t3 notify "change"`. Keep keys, tokens and personal data out of all fields.
- Track unfinished work in [GitHub issues](https://github.com/zeyadhost/kui/issues). No tracked plans or PR notes.
- Prefer GPT-6.3 Astra for all delegations, including nested ones. Any GPT on the three accounts is allowed. Conserve other Business usage. Devin only SWE 2.1 at any effort. Gemini only Gemini models. Pi (Qoder) any model.
- Keep Compact colors, focus, seams and dialog bounds in [ControlStyle and layout helpers](kernel/src/gfx/controls.rs). Preserve Classic. For Classic chrome and caption hits see [draw_window_frame](kernel/src/gfx/win95.rs).
- Run `make check`. [Framebuffer tests](tests/framebuffer.rs) use the real renderer.

## UI text
- Show only what the user needs to use the program.
- Never put implementation details, platform claims or features from the task prompt into the UI.
- No decorative separators (/, |, •, —) or taglines.
- Don't add new on-screen text unless I ask for it. If unsure, leave it out.
