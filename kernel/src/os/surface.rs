//! Desktop integration for Linux processes using the kui graphics extension.
use super::*;
use crate::task::sched::tty::surface;

impl KuiOs {
    pub(super) fn sync_surfaces(&mut self) {
        let live = surface::windows();
        while let Some(window) =
            self.shell.windows.iter().find(
                |w| matches!(w.kind,WindowKind::Surface(pid) if !live.iter().any(|p|p.0==pid)),
            )
        {
            self.close(window.id)
        }
        for (pid, name) in live {
            let kind = WindowKind::Surface(pid);
            if self.shell.windows.iter().any(|w| w.kind == kind) {
                continue;
            }
            let title = format!(
                "{}  [{}]",
                name.rsplit('/').next().unwrap_or("Application"),
                pid
            );
            let win = self.create_window(kind, &title, self.center_window(528, 332));
            self.shell.windows.push(win);
            self.shell.prompt_focused = false;
        }
    }
}

pub(super) fn paint(fb: &mut Framebuffer, pid: u32, r: Rect, pointer: Option<MouseState>) {
    let w = surface::WIDTH as i32;
    let h = surface::HEIGHT as i32;
    let scale = (r.w / w).min(r.h / h).max(1);
    let left = r.x + (r.w - w * scale) / 2;
    let top = r.y + (r.h - h * scale) / 2;
    let state = pointer
        .filter(|m| {
            r.contains(m.x, m.y) && Rect::new(left, top, w * scale, h * scale).contains(m.x, m.y)
        })
        .map_or([-1, -1, 0], |m| {
            [
                (m.x - left) / scale,
                (m.y - top) / scale,
                m.left as i32 | (m.right as i32) << 1,
            ]
        });
    let Some(data) = surface::frame(pid, state) else {
        return;
    };
    fb.fill_rect(r.x, r.y, r.w, r.h, 0x18212a);
    // Runs keep large flat areas cheap, with clipping handled by the renderer.
    for (row, bytes) in data.chunks_exact(surface::WIDTH * 4).enumerate() {
        let mut start = 0;
        while start < surface::WIDTH {
            let pixel = &bytes[start * 4..start * 4 + 4];
            let mut end = start + 1;
            while end < surface::WIDTH && &bytes[end * 4..end * 4 + 4] == pixel {
                end += 1
            }
            fb.fill_rect(
                left + start as i32 * scale,
                top + row as i32 * scale,
                (end - start) as i32 * scale,
                scale,
                u32::from_le_bytes(pixel.try_into().unwrap()) & 0xffffff,
            );
            start = end;
        }
    }
}
