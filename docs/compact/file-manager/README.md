# Files in Compact

## Running desktop

These are native QEMU captures with a disposable Home volume. The 800×600 session also mounts a read-only Data disc.

| Display | Details | Preview | Icons |
| --- | --- | --- | --- |
| 1280×720 | [Folder](qemu/normal.png) | [Both panes](qemu/preview.png) | [Icon grid](qemu/icons.png) |
| 800×600 | [Folder](qemu/compact.png) | [Preview replaces Places](qemu/compact-preview.png) | [Icon grid](qemu/compact-icons.png) |

The [item menu](qemu/context.png) uses F2 for Rename. Elsewhere F2 keeps its desktop action. [Properties](qemu/properties.png) shows the stored modification time in UTC when available. The older fixture files have no stored timestamps. Preview displays up to 2,048 bytes of regular text files.

[Delete](qemu/delete.png) starts on Cancel and accepts files and empty folders. Cut across volumes offers [Copy here](qemu/data-move.png). A copy stages regular files and folders under a temporary name before publication. Symlinks and special files are excluded. If another item takes the confirmed destination, the guarded rename fails.

## Approved mockups

Static review images at 1×. The names, dates, contents and capacity readings are illustrative. Use the [Compact specification](../../../DESIGN.md) for the palette, chrome, controls, focus and state rules. The running desktop above supersedes the shortcut and timestamp examples below. The terminal command and read-only viewer picker retain their own controls.

| View | What to inspect |
| --- | --- |
| [Folder](normal.png) | Labelled navigation, Places, sorting and scroll range |
| [Selected text file](preview.png) | Full name, metadata and native text preview |
| [Icons](icons.png) | 32 px art and two-line names |
| [Edit address and filter](path.png) | Editable path and three matches out of 24 |
| [Empty folder](empty.png) | Folder identity and available actions |
| [Context menu](context.png) | Selected target and keyboard equivalents |
| [Delete](delete.png) | Full path, size, permanence and initial Cancel focus |
| [Blocked move](move.png) | Explicit Copy here alternative, source retained |
| [800×600](compact.png) · [with Preview](compact-preview.png) | Same frame, one side pane at a time |
| [Minimum](minimum.png) | 560×340 with both panes closed |

## Sizing and navigation

- Centre the outer frame in the work area after reserving the taskbar. Prefer 880×520. In each dimension keep a 12 px margin on both sides where possible, shrink to the 560×340 minimum, then sacrifice margins before clipping. Cap the minimum to the available area on smaller screens. At 800×600 the 776×520 frame starts at (12,25) and ends at (788,545) exclusive. The taskbar begins at y=570.
- At 840 px wide and above, the 144 px Places pane and optional 220 px Preview can coexist. From 680 through 839 px show Places by default. Preview temporarily replaces it. Below 680 px release both panes by default. View can bring back one at a time. Restore the user's pane choices when space returns. Keep Go destinations accessible without the sidebar.
- File, Edit, View and Go hold all commands. Toolbar buttons use 60×38 with a 72 px allocation for New folder. New file creates a text file. Under 604 px wide, Refresh stays in View. Details and Icons switch the view of the same selection. Preview toggles independently. Their line and grid marks are geometric controls.
- Address is 22 px high. Choose a crumb to visit an ancestor. Click the remaining field or use Ctrl+L to edit the full path. Enter navigates, Escape restores the crumbs. Collapse intermediate crumbs first on overflow. Back and Forward restore selection and scroll position. Up goes to the parent. Filter matches only the current folder. Clearing it restores the unfiltered listing.
- Show Home (`/home`), File System (`/`), Temporary (`/tmp`) and Data (`/data`) only when accessible. Omit Data when there is no readable data volume or content. Usage and free space require a successful capacity query. Never infer a volume size from the listed files.
- List wells start at y=124, end 28 px above the frame bottom and have 4 px gaps. The 20 px headers sort Name, Type or Size in both directions. Rows are 20 px. Keep folders first. Scroll independently of selection and hide the 16 px scrollbar when everything fits. In icon view use a minimum 106×84 cell. Keep the filename suffix and use a native ellipsis. Allow the full name and metadata to wrap and scroll in Preview or Properties. The status row reports visible count, selection and available capacity.
- A click selects. Double-click or Enter opens. Right-click targets the item under the pointer. The background menu offers creation, Paste and Refresh. Cut records the source without modifying it. A move across volumes is blocked. Copy here must be chosen explicitly. Confirm replacement separately. A permanent deletion names the target and what will be removed. Keep Cancel focused by default. Never use the displayed shortened label as a file path.

## Artwork

The mockups use the repository’s [Adobe Helvetica atlases](../../../assets/fonts/helvetica/source.json) at native 12 px, [SE98 catalogue](../../../assets/icons/se98/origins.tsv) at 16 and 32 px, and the existing [kui Start mark](../../../kernel/src/gfx/icons.rs). See the [Adobe and Digital notice](../../../assets/fonts/helvetica/COPYING) and [SE98 GPL-2.0 licence](../../../assets/icons/se98/LICENSE). No scaling or font smoothing.
