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
                pid.0
            );
            let win = self.create_window(kind, &title, self.center_window(528, 332));
            self.shell.windows.push(win);
            self.shell.prompt_focused = false;
        }
    }
}

pub(super) fn paint(fb: &mut Framebuffer, id: surface::Id, r: Rect, pointer: Option<MouseState>) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let (mut width, mut height, mut area) = (1, 1, r);
    let Some(data) = surface::frame(id, [r.w, r.h], |[w, h]| {
        width = w;
        height = h;
        let (w, h) = (w as i32, h as i32);
        let scale = (r.w / w).min(r.h / h);
        let (dw, dh) = if scale > 0 {
            (w * scale, h * scale)
        } else if r.w * h < r.h * w {
            (r.w, (r.w * h / w).max(1))
        } else {
            ((r.h * w / h).max(1), r.h)
        };
        area = Rect::new(r.x + (r.w - dw) / 2, r.y + (r.h - dh) / 2, dw, dh);
        pointer
            .filter(|m| area.contains(m.x, m.y))
            .map_or([-1, -1, 0], |m| {
                [
                    (m.x - area.x) * w / dw,
                    (m.y - area.y) * h / dh,
                    m.left as i32 | (m.right as i32) << 1,
                ]
            })
    }) else {
        return;
    };
    fb.fill_rect(r.x, r.y, r.w, r.h, 0x18212a);
    // Ceiling-rounded boundaries implement the same nearest-neighbor
    // mapping used by pointer hit testing, including downscaled frames.
    let edge = |i: usize, span: i32, total: usize| (i * span as usize).div_ceil(total) as i32;
    for (y, row) in data.chunks_exact(width * 4).enumerate() {
        let top = edge(y, area.h, height);
        let bottom = edge(y + 1, area.h, height);
        if top == bottom {
            continue;
        }
        let mut x = 0;
        while x < width {
            let pixel = &row[x * 4..x * 4 + 4];
            let mut end = x + 1;
            while end < width && &row[end * 4..end * 4 + 4] == pixel {
                end += 1;
            }
            let left = edge(x, area.w, width);
            let right = edge(end, area.w, width);
            if left < right {
                fb.fill_rect(
                    area.x + left,
                    area.y + top,
                    right - left,
                    bottom - top,
                    u32::from_le_bytes(pixel.try_into().unwrap()) & 0xffffff,
                );
            }
            x = end;
        }
    }
}
