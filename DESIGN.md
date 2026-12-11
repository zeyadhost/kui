---
version: alpha
name: kui
description: Native framebuffer desktop and OpenUI controls
colors:
  desktop: "#008080"
  chrome: "#D3D5D7"
  title-active: "#526677"
  title-inactive: "#DBDDE0"
  title-text: "#F6F7F8"
  surface: "#E4E6E8"
  raised: "#EEF0F2"
  field: "#F9FAFB"
  border: "#A6AFB6"
  border-strong: "#697681"
  text: "#252D33"
  muted: "#58636D"
  accent: "#395E79"
  success: "#366047"
  danger: "#973E3D"
typography:
  body:
    fontFamily: Inter 4.1
    fontSize: 13px
    fontWeight: 400
    lineHeight: 16px
  emphasis:
    fontFamily: Inter 4.1
    fontSize: 13px
    fontWeight: 600
    lineHeight: 16px
  console:
    fontFamily: kui 8x16 bitmap
    fontWeight: 400
    lineHeight: 16px
rounded:
  square: 0px
spacing:
  border: 1px
  cell-inset: 2px
  action-gap: 8px
  dialog-inset: 10px
  tab-label-inset: 10px
  tab-page-inset: 10px
  title-bar-height: 28px
  taskbar-height: 36px
  status-height: 20px
  tab-height: 24px
  tab-preferred-min-width: 68px
  action-height: 26px
  action-preferred-width: 80px
  table-row-height: 20px
  run-min-height: 174px
components:
  default-action:
    borderColor: "{colors.accent}"
    typography: "{typography.emphasis}"
    height: "{spacing.action-height}"
  secondary-action:
    borderColor: "{colors.border}"
    typography: "{typography.body}"
    height: "{spacing.action-height}"
  tab-selected:
    backgroundColor: "{colors.surface}"
    typography: "{typography.body}"
  tab-inactive:
    backgroundColor: "{colors.raised}"
    typography: "{typography.body}"
  text-field:
    backgroundColor: "{colors.field}"
    typography: "{typography.body}"
---

# kui desktop

## Overview

Compact is the default desktop style. It uses square, flat controls, a teal desktop, and Papirus icons. Native dialogs and generated OpenUI screens share the same controls. Classic is selectable in Limine and keeps its bitmap type and beveled controls.

[controls.rs](kernel/src/gfx/controls.rs) is the canonical Rust module for Compact layout tokens, default palettes, and control states. The front matter describes those defaults for documentation and design tools. The kernel reads neither this file nor CSS.

## Colors

Use the surface color for page bodies, the raised color for inactive tabs and secondary buttons, and the field color for editable input. The accent marks the default action border, keyboard focus, and text selection. Muted text is for secondary information and explanations. Dangerous actions have a dedicated tint and an explicit label.

The active window uses a darker title bar. Custom desktop colors can change the palette through the shared controls while keeping their geometry.

## Typography

Compact uses Inter 4.1 Regular for body text, inputs, table cells, and both tab states. Semibold marks active titles, active taskbar labels, default actions, and emphasis. The offline grayscale atlas uses a 13 px font size and a baseline 12 px from the top of a 16 px line box. Use the atlas line height to center text and its pixel advances to measure, clip, and place the caret. Digits have equal advances so clocks and counters stay aligned.

Console output and logs use the original 8×16 bitmap grid in both styles. Classic uses the same bitmap face throughout. Coverage for Inter is printable ASCII and the punctuation shipped with the atlas. Other glyphs fall back to a question mark. [Atlas source and license](assets/fonts/compact-ui/README.md)

## Layout

Keep the Compact title bar at 28 px and the taskbar at 36 px. Text and icon measurements determine the space inside each fixed-height bar. Keep text short enough to fit its own cell or clip it with an ellipsis. The table’s 20 px rows use the 16 px line box plus 2 px above and below. Row fills end at the cell boundary before the next row begins.

Dialog actions sit in a 26 px row with 8 px between buttons. Right-align the group and put the task action before Cancel. Reduce action widths to the space available and clip each label within its button. Hide Run’s example shortcuts when their labels cannot fit beside the action pair. On narrow windows, keep tabs in one row by reducing their widths and clipping individual labels.

## Elevation & Depth

Use one-pixel borders to separate surfaces. Join the selected tab to its page using the same fill and an opening in the page’s top rule. Let the pane’s top rule remain visible below the inactive tabs and beyond the end of the tab row.

## Shapes

Use square corners for frames, tabs, and buttons. Reserve a corner hit target for resizing even when the window has no status bar.

## Motion & Micro-interaction

Use a brighter surface on hover and a darker tint on press. Give the default action a tinted fill and accent border. Keyboard focus is a separate inset outline. Disabled actions use muted ink and take no focus or clicks. The selected tab keeps its page fill while hovered or focused. Its label stays on the same baseline and at the same weight as its neighbors.

## Voice & Content Strategy

Name the result of an action. Run starts the command and Cancel dismisses the dialog. Enter invokes Run’s default action and Esc cancels. Space activates the focused button. Put brief feedback for a blocked request next to the field.

## Components

**Property sheets.** Put peer pages in a contiguous tab row. Use the same rectangles for painting, ellipsizing, and hit testing. Changing tabs selects a page. It does not apply changes. [Windows property-sheet guide](https://learn.microsoft.com/en-us/windows/win32/uxguide/win-property-win)

**Dialog actions.** Give the primary and secondary actions equal heights and align their label baselines. Make keyboard focus visible on either action. [Windows dialog guide](https://learn.microsoft.com/en-us/windows/win32/uxguide/win-dialog-box)

**Action rows and status strips.** Put Save in the generated window’s action row and leave Ready in its 20 px status strip. The strip can report when the window has been saved. Run has a resize grip and uses nearby feedback only when a request is blocked. Existing streamed approval previews keep their own Keep and Revert layout.

## Do's and Don'ts

- Share layout rectangles between rendering and input.
- Keep tab borders clear of the selected page seam.
- Keep headings, rows, and buttons tall enough for the entire font line box.
- Keep Classic changes deliberate and check its captures when editing shared code.
