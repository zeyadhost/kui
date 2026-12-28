//! Desktop integration for Linux processes using the kui graphics extension.
use super::*;
use crate::task::sched::tty::surface;

pub(super) const FILES_MIN_WIDTH: i32 = 560;
pub(super) const FILES_MIN_HEIGHT: i32 = 340;

impl KuiOs {
    pub(super) fn route_raw_input(&mut self) {
        let target =
            if self.shell.menu.is_some() || self.keys.is_some() || self.boot_console.visible() {
                None
            } else {
                self.shell.wm
                    .windows
                    .iter()
                    .rev()
                    .find(|w| !w.minimized)
                    .and_then(|w| match w.kind {
                        WindowKind::Surface(id) if surface::raw_input(id) => Some(id),
                        _ => None,
                    })
            };
        if target != self.raw_target {
            if let Some(old) = self.raw_target {
                surface::release_raw_keys(old);
            }
            self.raw_target = target;
        }
        while let Some(code) = ps2::pop_raw_key() {
            if let Some(id) = target {
                surface::raw_key(id, code);
            }
        }
    }

    pub(super) fn sync_surfaces(&mut self) {
        let live = surface::windows();
        let compact = self.chrome_style == ChromeStyle::Compact;
        while let Some(window) =
            self.shell.wm.windows.iter().find(
                |w| matches!(w.kind,WindowKind::Surface(pid) if !live.iter().any(|p|p.0==pid)),
            )
        {
            self.close(window.id)
        }
        for (pid, name, custom_title, size, task_name) in live {
            let kind = WindowKind::Surface(pid);
            let native_canvas = match task_name.rsplit('/').next() {
                Some("files") if compact && self.palette() == Win95Palette::default() => {
                    Some(NativeCanvas::Files)
                }
                Some("files" | "openui3d") if compact => {
                    Some(NativeCanvas::Fixed([size[0] as i32, size[1] as i32]))
                }
                _ => None,
            };
            let borderless = surface::window_flags(pid) & surface::BORDERLESS != 0;
            let title = if custom_title {
                name
            } else {
                format!(
                    "{}  [{}]",
                    name.rsplit('/').next().unwrap_or("Application"),
                    pid.0
                )
            };
            if let Some(window) = self.shell.wm.windows.iter_mut().find(|w| w.kind == kind) {
                if window.title != title {
                    window.title = title.clone();
                }
                window.borderless = borderless;
                // Files chooses its client once, at launch. A palette switch
                // must not turn that running client into a fixed canvas.
                if task_name.rsplit('/').next() != Some("files") {
                    window.native_canvas = native_canvas;
                }
                if borderless {
                    window.rect = self.area;
                    window.restore_rect = None;
                    window.auto_place = false;
                }
                let id = window.id;
                if surface::take_raise(pid) {
                    self.focus(id);
                }
                continue;
            }
            let rect = if borderless {
                self.area
            } else if native_canvas == Some(NativeCanvas::Files) {
                self.center_window(
                    (self.area.w - 24).clamp(FILES_MIN_WIDTH, 880).min(self.area.w),
                    (self.area.h - 24).clamp(FILES_MIN_HEIGHT, 520).min(self.area.h),
                )
            } else if task_name == "xserver" {
                self.center_window(1040, 682)
            } else if size == [320, 200] {
                // Give 320x200 clients room for a 2x integer scale.
                self.center_window(660.min(self.area.w), 456.min(self.area.h))
            } else {
                self.center_window(528, 332)
            };
            let mut win = self.create_window(kind, &title, rect);
            win.borderless = borderless;
            win.native_canvas = native_canvas;
            self.shell.wm.windows.push(win);
            self.shell.wm.prompt_focused = false;
        }
    }
}

pub(super) struct ClientState {
    pub teal: Option<u32>,
    pub native_canvas: bool,
    pub focused: bool,
    pub pointer: Option<MouseState>,
    pub press: Option<(i32, i32)>,
    pub wheel: i32,
}

pub(super) fn paint(fb: &mut Framebuffer, id: surface::Id, r: Rect, state: ClientState) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let (mut width, mut height, mut area) = (1, 1, r);
    let mut margin = 0x18212a;
    let Some(data) = surface::frame(id, [r.w, r.h], |[w, h], themed| {
        if let Some(face) = state.teal.filter(|_| themed) {
            margin = face;
        }
        width = w;
        height = h;
        let (w, h) = (w as i32, h as i32);
        let scale = (r.w / w).min(r.h / h);
        let (dw, dh) = if state.native_canvas {
            (w, h)
        } else if scale > 0 {
            (w * scale, h * scale)
        } else if r.w * h < r.h * w {
            (r.w, (r.w * h / w).max(1))
        } else {
            ((r.h * w / h).max(1), r.h)
        };
        area = Rect::new(r.x + (r.w - dw) / 2, r.y + (r.h - dh) / 2, dw, dh);
        let map = |x, y| [(x - area.x) * w / dw, (y - area.y) * h / dh];
        let pointer = state
            .pointer
            .filter(|m| state.focused && r.contains(m.x, m.y) && area.contains(m.x, m.y))
            .map_or([-1, -1, 0], |m| {
                let [x, y] = map(m.x, m.y);
                [
                    x,
                    y,
                    m.left as i32 | (m.right as i32) << 1 | (m.middle as i32) << 2,
                ]
            });
        let press = state
            .press
            .filter(|&(x, y)| state.focused && r.contains(x, y) && area.contains(x, y))
            .map_or([-1, -1], |(x, y)| map(x, y));
        surface::Input {
            pointer,
            press,
            flags: state.teal.is_some() as i32 * surface::TEAL
                | state.focused as i32 * surface::FOCUSED,
            wheel: if state.focused { state.wheel } else { 0 },
        }
    }) else {
        return;
    };
    fb.fill_rect(r.x, r.y, r.w, r.h, margin);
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
