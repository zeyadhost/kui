# Compact icon sources

[Action sheet](../../../docs/compact/actions.png) · [File manifest](origins.tsv) · [GPL-2.0](LICENSE)

The review set contains 58 pairs of PNG files from [Win98SE, revision a837b57a47242d6eefe63cadc9e6906a5be7e7a6](https://github.com/nestoris/Win98SE/tree/a837b57a47242d6eefe63cadc9e6906a5be7e7a6/SE98). The [upstream licence](https://github.com/nestoris/Win98SE/blob/a837b57a47242d6eefe63cadc9e6906a5be7e7a6/LICENSE) applies to the SE98 artwork in `16/` and `32/`. The [upstream credits](https://github.com/nestoris/Win98SE/blob/a837b57a47242d6eefe63cadc9e6906a5be7e7a6/README.md) mention contributions from other themes including Chicago95 and Faenza. Individual artist credits and earlier ancestry are unavailable for some images. The manifest records the verifiable source of each file.

Each row names the kui uses, native side in pixels, file here, requested path at that revision, final path after symlink resolution and SHA-256 of the file. The two paths coincide for the final selection. The files are regular PNGs, byte-for-byte copies of verified upstream Git blobs. No retouching, recolouring or resampling. A vertical bar separates sheet entries that share artwork. Slash-separated names in one entry share a purpose. The two size groups have identical action order.

## Gaps and substitutions

Seven pairs marked + on the sheet are original kui drawings under [MIT](../../../LICENSE), stored separately under `kui/`. Each size was drawn on its own grid. The gaps refer to suitable matching pairs in the reviewed candidates.

| Local name | Uses | Reason for drawing |
| --- | --- | --- |
| cube | OpenUI 3D | A small isometric solid distinguishes 3D from the 2D canvas. |
| shell | Linux Program, Linux Text Tools | The DOS terminal already represents the native Terminal. |
| weather | Weather | The orange tile clashes with the freestanding pixel artwork. |
| timer | Stopwatch, Process Rescue | A wall clock already denotes system time. |
| wifi | Wi-Fi, scan, connect | The wireless device reads as a telephone. |
| reload | Restart desktop | Distinguish restarting the desktop from rebooting the computer. |
| approve | Approve, Keep, Confirm | The dark check disappears on charcoal. |

Keep the existing [kui stack](../../../assets/logo.svg) and both [Compact masks](../../../kernel/src/gfx/icons.rs) for Start and About. Its existing artwork is outside the catalogue. Emacs uses the text editor, DOOM uses the games category and apps without a known role use the generic application window. Neither the Windows flag nor the unrelated Emacs badge is used. All sheet entries have both sizes. The sheet maps commands to art for contexts that display icons. Text buttons can retain plain labels. Caption symbols, focus, checkboxes, grips and menu arrows are shared drawing primitives.

## Integration boundary

The [packer](../../../scripts/pack-se98.py) converts the PNGs into boot/se98.rgba. KUIICON1 stores all 65 small sprites in manifest order followed by the 65 large sprites, each in row-major RGBA. Files reads the module at /usr/share/se98.rgba. Ship the PNGs, manifest and licence on the ISO. Keep SE98 out of the kernel binary and source masks. See [DESIGN.md](../../../DESIGN.md) for layout and failure behaviour.
