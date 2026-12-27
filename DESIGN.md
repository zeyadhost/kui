---
name: Charcoal
scope: Compact
status: approved
colour:
  desktop: "#1A3033"
  edge: "#0C0E10"
  shadow: "#212427"
  face: "#373B3F"
  light: "#53595F"
  highlight: "#777F85"
  field: "#14181B"
  inactive_title: "#2A2E32"
  ink: "#F3F5F6"
  secondary: "#C1C8CC"
  disabled: "#9BA3A9"
  accent: "#006B68"
  bright: "#32D4C2"
  hover: "#475055"
  press: "#303438"
  checked: "#27514F"
  plot: "#080C0E"
  grid: "#243639"
type:
  interface: Adobe Helvetica
  terminal: JetBrains Mono
  line: 16
spacing:
  unit: 4
  gap: 8
  dialog: 12
  menu_row: 23
  menu_width: 206
  title: 22
  taskbar: 30
  action: 24
  focus: 1
  symbol: 16
  shortcut: 32
  shortcut_pitch: 65
---

# Charcoal · Compact desktop

**Compact design.** The layout and [icon sheet](docs/compact/actions.png) are approved. The [Helvetica desktop](docs/compact/helvetica.png) is the 1280×720 approved proof at 1×. [Real QEMU captures](docs/compact/before/00-desktop.png) record the original renderer. The header records the running renderer for the [framebuffer tests](tests/framebuffer.rs), [symbol tests](kernel/src/gfx/icons/tests.rs) and [QEMU colour reader](scripts/compact_pixels.py).

## Palette

| Role | sRGB | Role | sRGB | Role | sRGB |
| --- | --- | --- | --- | --- | --- |
| desktop | `#1A3033` | edge | `#0C0E10` | shadow | `#212427` |
| face | `#373B3F` | light | `#53595F` | highlight | `#777F85` |
| field | `#14181B` | inactive title | `#2A2E32` | ink | `#F3F5F6` |
| secondary | `#C1C8CC` | disabled | `#9BA3A9` | accent | `#006B68` |
| bright | `#32D4C2` | hover | `#475055` | press | `#303438` |
| checked | `#27514F` | plot | `#080C0E` | grid | `#243639` |

Windows sit on a dark petrol desktop. Raised controls catch light from the upper left. Editable surfaces catch it from the lower right. Teal identifies the active caption, selected content and keyboard focus. White labels and the direction of the bevel carry the same information without colour. No radii, glow, blur, soft shadows, decorative gradients, emoji, title stripes or fractional scale. Colour in native icons and application content belongs to the artwork.

## Geometry and paint order

1. **Shared palette.** All colours are opaque sRGB. Use the exact target values above. The following abbreviations apply throughout. [ControlStyle](kernel/src/gfx/controls.rs) and [chrome](kernel/src/gfx/win95.rs) own the roles. Check `workbench_palette_and_metrics_follow_design_without_recolouring_classic_or_custom()`.

   | Role | Use |
   | --- | --- |
   | K edge, S shadow, F face, L light, H highlight | Five neutral steps for depth. F is both window and control face. |
   | E field, N inactive title, P press, U hover | Input and list interiors, inactive captions, held faces and hover fills |
   | A accent, T bright, Z checked | Deep teal selection, bright teal focus and data, dark teal latched tasks |
   | W ink, M secondary, D disabled | Main labels, secondary labels, unavailable labels |
   | Plot, grid | Terminal or graph background and plot divisions |

   Default Compact alone gets this mapping. For a custom palette preserve its desktop, face, field, text, accent, active and inactive titles and title text. Use the left title endpoint as a solid fill on both bars. Map K/S/L/H to dark shadow, shadow, light and highlight. Use muted for M, mix face toward text by 43% for D. Mix face toward accent by 12%, 24% and 36% for U, P and Z, rounding each channel to nearest. Use accent for A and T. Use field for Plot and shadow for grid. Prefer supplied ink on custom fills. If contrast falls below 4.5:1, use the higher contrast of black and white for that label only. Use an ink focus line if accent has less than 3:1 against its adjacent fill. Preserve Classic's existing palette, typography, frame, hit targets and icon pack.

2. **Edge primitives.** [ControlStyle](kernel/src/gfx/controls.rs) owns Compact drawing. Verify against [framebuffer tests](tests/framebuffer.rs), including `compact_window_has_two_one_pixel_container_rings()` when rebaselining the frame. All rectangles are integer, half-open. For one ring let l,t be its first pixel and r,b its last. Fill first. In order draw top (l…r−1,t), left (l,t…b−1), bottom (l…r,b), right (r,t…b). Thus bottom/right own the two shared corners. Inset one pixel on every side for the next ring. Entries give top and left / bottom and right, outside first.

   | Recipe | Outer | Inner | Default fill |
   | --- | --- | --- | --- |
   | Raised | H / K | L / S | F |
   | Container | L / K | H / S | F |
   | Recess | S / H | K / L | E |
   | Held | K / H | S / L | P |
   | Shallow | S / H | none | F |
   | Lift | H / S | none | F |
   | Flat | none | none | F |

   Etched horizontal rule is S above H, vertical rule S left of H. Fill, rings, selected mark, artwork, text, caret, focus, then pointer. Clip all drawing and hits to the parent and restore its clip. Skip empty rectangles. Stop rings below 2×2. Below 4×4 draw the outer ring alone. Keep seams inside the owner except the selected tab's explicit overlap.

3. **Type and spacing.** [Metrics](kernel/src/gfx/typography.rs), [rasterizer](kernel/src/gfx/framebuffer.rs) and [field editing](kernel/src/ui/text_edit.rs) must measure the same advances. Check `compact_atlas_fits_the_line_and_preserves_digit_alignment()` and `clipped_labels_reserve_the_suffix_and_restore_the_parent_clip()`.

   Use X.Org [font-adobe-75dpi 1.0.4](https://www.x.org/releases/individual/font/font-adobe-75dpi-1.0.4.tar.xz), ISO10646-1 BDF files at native 12 px and 75 dpi. The [source manifest](assets/fonts/helvetica/source.json) pins the archive and individual files. Keep the unmodified [Adobe Systems and Digital Equipment Corporation notice](assets/fonts/helvetica/COPYING) in the repository and at `/font-source/assets/fonts/helvetica/COPYING` on the ISO.

   | Role | Face | Metrics |
   | --- | --- | --- |
   | UI text | Adobe Helvetica Medium, `helvR12.bdf` | 11 ascent, 3 descent, 1 spare row above and below |
   | UI emphasis | Adobe Helvetica Bold, `helvB12.bdf` | Same baseline, own bitmap and advances |
   | Terminal content | [JetBrains Mono](assets/fonts/terminal/OFL.txt) 2.304 Regular | Existing 8×16 cells. Proof uses the same 112/255 threshold and 17 px row pitch as before. |

   Place the baseline at line top +12. For BDF `BBX w h xoff yoff`, draw at (pen+xoff, baseline−h−yoff), most significant bit first, ignoring row padding. Advance by the horizontal `DWIDTH`. Use the original one-bit pixels at 1×. No filtering, antialiasing, scaling, synthetic weight or font substitution. The terminal caption follows the UI face.

   Both faces cover all 107 current Compact code points. These are U+0020–007E, 00B0, 00B7, 00D7, 2013, 2014, 2018, 2019, 201C, 201D, 2022, 2026 and 2212. The ellipsis is one glyph, 11 px advance in regular and 12 px in bold. U+25AA is absent in both. Its only occurrence is an alias in the [legacy bitmap fallback](kernel/src/gfx/font.rs), outside the Compact set. Flag missing required glyphs before extending the repertoire. Keep arbitrary user content distinct from the guaranteed UI character set.

   Centre a line at y + floor((h−16)/2), text at x + floor((w−advance)/2). Count blank rows. Use emphasis for active title, selected tab, active task, Start, group titles, primary and destructive actions. For truncated text, reserve the native U+2026 advance first. Keep whole glyphs only. If even the ellipsis cannot fit, omit the label. Never overprint captions. Keep text editing on UTF-8 boundaries. Regular grid 4, paired gap 8, panel inset 12, tight gap 4, edge corrections 1 or 2. Height under 16 clips vertically to the parent.

## Windows and desktop

4. **Frame.** [Frame and caption hits](kernel/src/gfx/win95.rs), [window input](kernel/src/os/mod.rs) and [shell](kernel/src/os/desktop.rs) must use one layout result. Check `title_hits_resize_corner_and_run_actions_fit_the_frame()` and `default_windows_clear_each_other_and_the_taskbar_at_600p_and_above()`.

   - For width w, height h draw Container F. Title (4,4,w−8,22). Active or moving active A/W bold, inactive N/M regular. Icon (7,7,16,16), title origin (27,7), leave 4 before the first caption hit. Streaming reserves another 12 for a 6×6 W indicator centred vertically. Client begins at (4,28) and ends 4 from the right and bottom. General content inset 8. A 20 px status row at h−24 and 4 px gap reduce client height by 24. Height without status is h−32.
   - Minimize, maximize/restore, close faces are 16×16 at y=7 and x=w−62, w−44, w−23. Hits use those x spans and full title height. Gaps remain draggable. Hide the group as a unit if its first x is below 31. Faces Raised F/W at rest, Raised U/W hovered, Held P/W pressed with glyph offset (1,1). Disabled Raised F/D, no hover. Inactive windows retain the same buttons. No coloured close button.
   - In 16 px local coordinates minimize is (4,10,7,2). Maximize is a single 8×8 outline at (4,4) with an extra top row at y=5. Restore draws 7×7 outlines at (6,3) then (3,6), filling the front with face first. Close draws two 7 px diagonals from (4,4) to (10,10) and (4,10) to (10,4), repeated one pixel right.
   - Ordinary press raises. Capture the pointer offset on a free title, clamp the whole window to the work area, retain active colours during motion. Caption commands fire only on release in the original target. Retain lower-right resize. Keep the pointer offset to the corner, clamp the opposite edges to the remaining work area and preserve the top-left origin. Grip is 16×16 inset 3 from the bottom/right, or the rightmost 16×20 of status. From the grip's bottom-right minus (3,3), draw H diagonals from (−n,0) to (0,−n) for n=3,7,11 and S one pixel farther out. No grip or resize while streaming or maximized. Maximized fills the work area, retains the frame, shows Restore and cannot be dragged. Fixed windows omit grip. No new snap gestures.
   - Default minimum 320×96. Overrides in outer pixels are System 320×370, Run 320×172, Gateway 320×240, power and theme/control previews 320×148, setup preview 320×204, Wi-Fi 564×446, Desk 680×510, Wat 660×420, Reddit 600×380, native file picker 536×320, viewer 480×240 and mutation review 464×248. A smaller available span bounds that axis. A caption press captures without raising. Maximize or restore focuses on matching release.
   - Status panes Shallow F/M, 20 high, 6 horizontal padding, 2 gap, last pane reserves 16 for grip. Bound every pane to the available width. Shorten text before clipping a command.

5. **Desktop, tasks and tray.** [Desktop](kernel/src/os/desktop.rs) and [task buttons](kernel/src/gfx/win95.rs). Check `task_indicator_survives_press_and_hover_keeps_the_bevel()` and [Start captures](scripts/check-start.py).

   - Desktop fill #1A3033. At 1280×720 work area ends at y=690. Shortcut cells 96×65 starting (4,8), columns every 100. Icon 32×32 at (+32,+4), centred label at +40. Keep a second line for long names by increasing the entire column pitch to 76 when any label wraps. Hover Flat U behind label, held Flat P, selected A/W, focus inset dots. No text shadow. New columns precede overflow.
   - Taskbar F, 30 high, L then H across its first two rows. Start (4,4,76,23). Vertical S/H rule at x=85 from +5 for 21. Tasks begin x=92, y=4, height 23, maximum width 151 and 3 gaps. Divide remaining width evenly with cumulative rounding. Below 44 wide use only a centred 16 px icon, below 18 clip the icon to the hit box. Icon +6,+3 and label +27,+3 otherwise. Clip text 4 before end.
   - Start and idle tasks Raised F/W, hover Raised U/W, held Held P/W, open Start Held P/W, active task Held Z/W bold even on hover, active press Held Z with T inner top. Offset content (1,1) when down or latched. Start icon +6 and text +31 before that shift. Minimized task uses M and clicking restores it. Active click minimizes. Release must match the pressed task.
   - Tray Shallow F anchored 4 from right, y+4, 164×23 plus 48 if battery is present. Native 16 px link, speaker and activity at x+8,+30,+52 and y+3. S/H divider at +75 spanning 16, clock centred in remaining 88. Speaker hover Lift U, held Shallow P, muted swaps artwork. Activity segments 2×2 every 3 below the mark, T lit and S off. Battery uses text with a plus when charging.

6. **Start and other menus.** [Launcher](kernel/src/os/launcher.rs) and [pointer and keyboard checks](scripts/check-start.py). Container F, width 206 limited to work width minus 8, x=4, bottom flush with taskbar. Inset 3, rows 23, gaps 8 with etched rule at +3 inset 6 from frame. Default height 283 for 11 items and three gaps. Icon at frame x+9 and row y+3. Text at frame x+35 and row y+3. Reserve 26 on the right. Page indicator is a W right triangle of columns 9,7,5,3,1, starting 16 from the right at y+7. Back has its own icon. Use the same rows for example, app and power pages.

   Rest Flat F/W, hover or selected Flat A/W, held Flat Z/W, disabled Flat F/D. Hover can coexist with a separate keyboard selection. Keep the keyboard focus dots on its own row. Release over the original command only. Escape and Back restore parent selection. Drop group gaps before scrolling. Scroll whole rows, reserve 8 on the right for a 4 px M thumb over N, height max(4,floor(track×visible/count)), position proportional to the first visible index. Do not split an icon across rows.

## Controls

7. **State resolution.** [Input and drawing](kernel/src/gfx/controls.rs) and [focus dispatch](kernel/src/os/mod.rs). Check `disabled_and_clipped_controls_do_not_accept_pointer_state()` and `focus_and_selection_are_independent_and_buttons_show_input_precedence()`.

   | State | Rule shared by all controls unless a more specific row follows |
   | --- | --- |
   | Rest | Use the recipe and ink specified for the control. |
   | Hover | Only inside the clipped hit box with pointer up. Change the fill to U and keep the rings. |
   | Down | A press must start and remain on the same enabled target. Use Held P, translate the foreground by (1,1) for buttons only. Leaving disarms, returning rearms. Release outside cancels. |
   | Selected or checked | Retain the mark through hover and focus. Temporary press takes precedence over selection fill, selection over hover. |
   | Focus | Draw last, independently of selection. One pixel every other pixel on a rectangular perimeter inset 3, starting at upper left, where local x+y is even. T on neutral, W on A or Z. Skip if either dimension is under 9. Fields use a solid inner line instead. |
   | Disabled | Highest priority. Resting geometry, D ink, no hover, activation, offset or focus. Keep latent values and checks visible. Disabled icons mix each opaque channel 50% toward the actual background, rounding up, retaining alpha. |

   Every press, focus and hit rect comes from the same layout. Pointer hover never clears keyboard focus. Keyboard activation shares the held recipe. Distinguish selection, default action and focus even when all are present. No hover on passive labels, plots, separators, progress or status text.

8. **Buttons and dialogs.** [Shared bounds and roles](kernel/src/gfx/controls.rs), [Run](kernel/src/os/desktop.rs) and [system windows](kernel/src/os/system_windows.rs). Check `dialog_buttons_are_equal_and_fit_even_when_narrow()` and `gateway_retry_line_clears_both_actions_after_resize()`.

   | Kind | Rest | Hover | Down | Disabled |
   | --- | --- | --- | --- | --- |
   | Normal | Raised F/W | Raised U/W | Held P/W | Raised F/D |
   | Default / primary | K perimeter then Raised F/W inset 1 | K then Raised U/W | K then Held P/W | Normal disabled |
   | Destructive | Raised F/W bold, explicit verb | Raised U/W bold | Held P/W bold | Normal disabled |
   | Toolbar | Flat F/W | Lift U/W | Shallow P/W | Flat F/D |
   | Latched toolbar | Shallow Z/W | Shallow Z/W | Held P/W | Shallow F/D |

   Standard height 24, minimum width max(64, label + 16), fixed dialog width 88 unless a longer label requires more. Centre label. An optional native 16 px symbol precedes text by 4. Paired actions align right, gap min(8, row width), width min(preferred, floor((width−gap)/2)), odd pixel on the left. Zero widths have no hits. For overflow, wrap a generated button row at whole controls with 4 px row gap. Titles and confirmation copy must identify destructive consequences. Keep Cancel the default for destructive confirmations.

   Run reference box 600×172. Place 32 px prompt icon at (18,44), heading (64,41), instruction (64,62), field (16,88,w−32,26), quick examples starting (16,130) with 4 gaps and equal 83 px widths at 600. Keep at least 12 clear before the trailing actions at x=w−200 and w−104. Feedback occupies the instruction line with 16 px status icon and a 4 gap, never the action row. Use the current 184 px startup allocation on 600-high stacked layouts. The Compact minimum is 172. For the 172-high specimen use 16 bottom spacing plus 2 edge pixels. At larger heights move the action row to h−42. Drop the entire quick group before any button collides. Disable blank Run. Gateway keeps 240 minimum and reserves a full retry line. About and fixed reviews omit grip. Trust, price, scope and approval copy must remain visible.

9. **Editors and list wells.** [Field painter](kernel/src/ui/text_edit.rs), [Files](kernel/src/os/files.rs) and [C client](userspace/files-window.h). Check `selected_file_uses_selection_instead_of_primary()` and [Files interactions](scripts/check-files.py).

   | Control | Rest | Hover | Down / editing | Disabled or read-only |
   | --- | --- | --- | --- | --- |
   | Field | Recess E/W | Recess E, inner K/H | Recess E/W, focus replaces inner ring with T/T | Recess P/D disabled, Recess N/M read-only |
   | Row | Flat E/W | Flat U/W | Flat Z/W | Flat E/D |
   | Selected row | Flat A/W if window active, L/W if inactive | Keep selection | Flat Z/W | Flat P/D |
   | Header | Raised F/W | Raised U/W when sortable | Held P/W if actionable | Raised F/D |

   Single-line field 24 high (26 in Run, 22 in the address strip), 7 inset, vertically centred. Placeholder M. In active focus caret 1×16 T, clipped to the inner rectangle. Selection A/W, inactive L/W. Scroll by glyph advances so the insertion edge is visible. Masked entries retain their security behaviour. Do not displace text on drag. A read-only field permits selection without a caret.

   Recess E around lists, 20 px header and rows. Header text inset 6, icon inset 6, text 4 after icon, numeric right padding 8. Vertical seams belong to the preceding column. Header sort indicator 7×4 centred 8 from the right, W triangle ascending or descending. Reserve 12 for it. Toolbar tool width 60, height 38, 16 px icon centred at +2 and centred label at +20. Address label lane 64. The Files proof uses a 488 px inner width, seven illustrative rows and two status panes. The Files [surface](kernel/src/os/surface.rs) has a 488×268 buffer with all nine visible rows. Reserve at least 496×300 including the frame for the native client. Centre at 1×, leaving F margins. OpenUI 3D also keeps a 1× canvas for its [shared native controls](userspace/compact-ui.h). If the screen is too small, clip and scroll the content. Keep pointer and wheel mapping aligned with the visible pixels. If height is limited use the 28 px icon-only toolbar with accessible command labels, 22 address, 20 header, nine 20 px rows, 18 status. These total 268. Draw borders inside those allocations. The 20 px rows of the picker and viewer use the same state table. Empty, disabled Copy, cancelled press, replacement and grant prompts remain distinct.

10. **Tabs, panels, groups and tables.** [Layout and seams](kernel/src/gfx/controls.rs), [System](kernel/src/os/system_inspector.rs) and [generated layout](kernel/src/ui/renderer.rs). Check `narrow_tabs_have_shared_contiguous_hit_edges()`, `only_the_selected_tab_opens_the_panel_seam()`, `compact_tab_sides_join_both_page_edges_without_notches()` and `generated_tables_reserve_a_full_continuation_line_without_overflow()`.

   - Tab allocation 24 high. Unselected Raised P/M at y+2, height 22. Hover Raised U/W, held Held P/W, disabled Raised P/D. Selected Raised F/W bold at y, 24 high, no hover displacement, keep the seam while held. Page Raised F starts y+22. Keep the full 24 px hit boxes. Paint unselected tabs only through y+21 so the page owns both top strokes beneath them. Draw the selected tab last, open at the bottom. Carry its H/L left edge and S/K right edge straight through y+23, with F between them. Leave the page untouched from y+24 onward. Focus dots remain inside. For a disabled selected tab keep F and the seam with D ink. No double hit on the seam. Preferred width max(64, widest label weight +20), cumulative proportional rounding if narrow. General, Processes, Network, Hardware, Widgets, Clock use 78/88/78/84/76/64 in the specimen.
   - Panels Raised F. Group title W bold, line height 16. Etched rule at +7, starting 12 after the label or aligned to the next 4 px grid position. Group content begins at +24. Unlabelled dividers have 3 px clear above and below. Panels inset 12. Table uses the field/list recipes, left-align strings and right-align numbers. Five data rows maximum in generated previews. Reserve one full 20 px continuation row when more remain. Empty uses a full row with “No rows”.
   - System General specimen has two property columns with a 20 gap. Fall back to a single column when labels and values cannot each retain 8 clearance. Plot has a 72 px axis lane and 92 px well. Separate footer actions by 8. Keep Clock settings and the resize minimum in [Clock captures](scripts/check-clock.py).

11. **Checks, sliders and indicators.** [ControlStyle](kernel/src/gfx/controls.rs) and [OpenUI widgets](kernel/src/ui/renderer.rs). Check [generated scenes](scripts/check-generated.py) and [Pulse](scripts/check-pulse.py).

   - Checkbox, Toggle and Switch share a 20 px row. Box 14×14 at (0,3), label x=20. Unchecked Recess E, hover Recess N, down Recess P, disabled Recess F. Checked adds a T tick through local (3,7), (6,10), (11,4) with a second line one pixel above. Disabled tick D. Focus dots around the label plus 2 breathing room, or the whole row when unlabelled. Toggle on matching release. If a three-state value is supplied, replace tick with an 8×2 horizontal bar centred in the box.
   - Slider hit row 24. Track height 6 centred, Recess E, 2 px T interior up to thumb centre. Thumb 12×20 at y+2, x=round(clamped fraction×(width−12)). Raised F, Raised U on hover, Held P on drag, Raised F/D disabled with D track fill. A central S/H upright groove spans 8. Focus the entire row. Keep capture while dragging and clamp the value at endpoints.
   - Scrollbar lane 16, track Shallow N, end buttons 16 square with normal button states. W up/down triangles of rows 1,3,5,7 centred, D when disabled. Thumb at least 16 high, otherwise floor(available×visible/total), bounded by available. Same states as slider. Track press fills the requested page P. Hide when all entries fit. Start has its own passive indicator in rule 6.
   - Progress 16 high Recess E, fill T from (2,2) width floor((w−4)×clamped fraction), height 12. Empty leaves well clear, complete fills the interior. Disabled uses D. Unknown value shows a static 12 px Z segment at the start and a pending label. No decorative motion. Badge 20 high, Shallow N/M with 6 side padding. Status uses W and an explicit word or icon. No secondary interface accent.
   - Plot Recess Plot, grid 1 px every 16 at offset 3, trace 1 px T clipped 3 inside. Second series W with alternating 3 on / 2 off and a text key. Bars use T or M, 2 px gap. Stat label M above bold W value with 4 gap. Empty plot states use a text label. Keep client artwork, plots of user-supplied colours and interactive canvas pixels within their own clip.

12. **Generated and built-in content.** [OpenUI](kernel/src/ui/renderer.rs), [desktop](kernel/src/os/desktop.rs), [native windows](kernel/src/os/system_windows.rs) and [review handling](kernel/src/os/mutations.rs). Check [mutation review](scripts/check-mutation-review.py), [messages](scripts/check-openui-messages.py) and [viewers](scripts/check-viewers.py).

   - Stack, Column, Row and Form use 8 gaps, 12 outer padding. FormControl label and control gap 4. Cards use the panel recipe. Headers 20 high, emphasis in the same native face. Body line 16, maximum six lines for a clipped paragraph, ellipsis on the last visible line. Badge and Callout never rely on colour alone. Callout Shallow F with 3 px T left rule, 8 inset, native information, warning or error mark 16, gap 6, bold W title, M body. Error rows use explicit cause and recovery text. LogView and Terminal Recess Plot/W, time and metadata M. Terminal cells stay fixed. Keep a complete bottom row visible.
   - Loading uses “Building window…” with “Streaming…” in status. No Save hit until complete. Save row height 24, 8 clear above it, outside content. Saved uses disabled styling. Keep existing clipping and continuation behaviour. VM scheduling, pause/resume, stop, review, replay, failure and recovery use the same controls.
   - Display trusted preview, app, setup, theme, network and power controls outside generated clips. Group Back/Next separately from Approve/Discard. Preserve Keep/Revert, retry countdowns and the price of network actions. Reuse the same geometry for System, Run, OpenUI, Files, terminal frame, viewers, Wat, Desk, Reddit, Gateway, conditional Wi-Fi, About, power and every generated window. Preserve Wat's notebook typography, client buffers, user themes, and Classic. Distinct text data or user artwork never changes the chrome recipe.

13. **Icons.** [Reference sheet](docs/compact/actions.png), [origins](assets/icons/se98/origins.tsv), [current loader](kernel/src/gfx/icons.rs), [menu](kernel/src/os/launcher.rs) and [boot modules](kernel/limine.conf). Check `classic_pack_still_ends_at_activity_in_both_sizes()`, [ISO contents](scripts/check-compact-assets.py) and [Start](scripts/check-start.py).

   - Preserve the current kui Workstation Stack. Use its existing 16/32 Compact pixels with theme accent ink, unchanged silhouette and unchanged [logo source](assets/logo.svg). Keep the Classic logo and pack intact. Other Compact artwork uses the approved SE98 selection and matching native drawings. The [source record](assets/icons/se98/README.md) lists substitutions. Caption marks, checks, grips and submenu triangles are geometric control parts.
   - Native 16 for caption, menu, toolbar, row, feedback and tray. Native 32 for desktop and dialog illustration. No reconstruction of one size from the other. Render unfiltered with original alpha. Centre the whole image, including transparent pixels. Keep a 2 px minimum clearance to nearby bevels where geometry permits. The sheet associates actions with artwork even when the actual button uses text alone.
   - Build-time conversion only. Resolve symlinks inside the pinned upstream tree, verify native dimensions and source hashes, reject broken or duplicate slots. Emit distinct Limine files for Compact and Classic. Each file contains ASCII KUIICON1 then N consecutive 16×16 RGBA8 sprites, followed by N consecutive 32×32 sprites in identical order, row-major, straight alpha. Length 8 + 5120N. Validate each catalogue independently. Do not extend Classic's 22-entry table or persist new slot numbers as existing app identities.
   - Load the external module at boot, use bounded slices at runtime, expose the necessary artwork to Files without generating C masks. Never compile SE98 pixels into the kernel, generate source masks from them, or add a PNG decoder to the kernel. Missing or invalid module means omit artwork and retain readable labels, never silently mix packs. Ship resolved sources, origin list and [GPL-2.0 notice](assets/icons/se98/LICENSE) on the ISO. Remove unused Compact artwork only after migration. Keep the root MIT licence unchanged.

## Approval views

All coordinates below are x, y, width, height on a 1280×720 framebuffer. These are review poses, not fixed launch positions. The sample graph, directory and shell session illustrate the states. See the [QEMU captures](docs/compact/after/README.md).

| Surface | Rectangle | State |
| --- | --- | --- |
| System | 116, 20, 592, 380 | Inactive, General tab selected |
| Files | 744, 76, 496, 310 | Inactive, Projects selected |
| Terminal | 248, 438, 558, 214 | Inactive behind Run |
| Run | 632, 416, 600, 172 | Active, populated field, default action |
| Start menu | 4, 407, 206, 283 | Apps hovered |
| Taskbar | 0, 690, 1280, 30 | Start latched, Run selected |

The pointer rests on Apps. The specimen shows the prior field focus while the menu is open for comparison. The running shell continues to route keys to the menu first. Compare the [original desktop](docs/compact/before/00-desktop.png) with the [updated desktop](docs/compact/after/00-desktop.png).
