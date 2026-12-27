# Compact in QEMU

The [baseline](../before/README.md) and final desktop checks capture the same interactions in 1280×720 guests. All images are native framebuffer captures. Clocks, counters, file contents and pointer locations can differ.

| Scene | Original | Charcoal |
| --- | --- | --- |
| Default desktop | [Before](../before/00-desktop.png) | [After](00-desktop.png) |
| Start | [Before](../before/02-start-open.png) | [After](02-start-open.png) |
| About | [Before](../before/18-about.png) | [After](18-about.png) |
| Run error | [Before](../before/19-run-error.png) | [After](19-run-error.png) |
| Clock | [Before](../before/clock.png) | [After](clock.png) |
| Restored field | [Before](../before/edited.png) | [After](edited.png) |
| Streaming window | [Before](../before/loading.png) | [After](loading.png) |
| Generated form | [Before](../before/generated.png) | [After](generated.png) |
| Batch review | [Before](../before/batch.png) | [After](batch.png) |
| Mutation pending | [Before](../before/streaming.png) | [After](streaming.png) |
| Pulse paused | [Before](../before/paused.png) | [After](paused.png) |
| Pulse resumed | [Before](../before/resumed.png) | [After](resumed.png) |
| Files keyboard focus | [Before](../before/focused.png) | [After](focused.png) |
| Files pressed row | [Before](../before/row-press.png) | [After](row-press.png) |
| Viewer permission | [Before](../before/02-grant.png) | [After](02-grant.png) |
| CSV viewer | [Before](../before/07-csv.png) | [After](07-csv.png) |

## Additional boots and interactions

- [Approved proof](../helvetica.png), [real desktop with the same window layout](live.png) and [field focused before opening Start](run.png). The live scene uses the window manager's drag and resize handlers, real shell commands and real folders on a disposable disk.
- [Maximized Files](maximized.png) and [OpenUI 3D](01-desk-fan.png) retain native pixels. The 3D viewport and its HUD remain client content.
- [Classic](classic.png), [custom Fjord](custom-kept.png), [800×600](small.png) and [Files with invalid artwork](missing-files.png). These are extra QEMU checks. The last case uses a disposable ISO with only the eight-byte header in the Compact module.
