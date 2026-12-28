# AGENTS.md

- First read `~/.capy/drive/captain-bugatti/handoffs/kui-bridge.md`.
- Milestones: `~/kui-bridge/t3 log "change" "passed" "next" "blocked"` under `## From T3 Code`. Use `push` for main or `~/kui-bridge/t3 notify "change"` after a separate push. No secrets or personal data.
- Track work in GitHub issues. No plans or PR notes in Git.
- Prefer GPT-6.3 Astra for delegates. Any GPT on all three accounts. Conserve other Business usage. Devin SWE 2.1 only, Gemini models only on Gemini, Pi any model.
- Compact colors, focus, seams and bounds: [ControlStyle](kernel/src/gfx/controls.rs). Preserve [Classic chrome and hits](kernel/src/gfx/win95.rs).
- Run `make check`.
- README is for users. Guides go in docs/. Omit logs and prompts.

## UI text
- Show only what users need.
- Never put implementation details, platform claims or features from the task prompt into the UI.
- No decorative separators (/, |, •, —) or taglines.
- Don't add new on-screen text unless I ask for it. If unsure, leave it out.
