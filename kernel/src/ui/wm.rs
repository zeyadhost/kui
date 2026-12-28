//! Window policy shared by every desktop. Applications own their payloads and
//! resource teardown. Compositors supply pointer constraints and presentation.
use crate::gfx::{
    controls::ControlInput,
    icons::IconKind,
    win95::{
        draw_window_frame, CaptionButton, CaptionInput, ChromeStyle, Win95Palette,
        WindowChromeRects, WindowFooter,
    },
    Framebuffer, Rect,
};
use crate::input::MouseState;
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::ops::DerefMut;
use openui_core::Value;

pub struct Frame {
    pub id: usize,
    pub title: String,
    pub rect: Rect,
    pub restore_rect: Option<Rect>,
    pub minimized: bool,
    pub pinned_name: Option<String>,
}

impl Frame {
    pub fn new(id: usize, title: &str, rect: Rect) -> Self {
        Self {
            id,
            title: title.into(),
            rect,
            restore_rect: None,
            minimized: false,
            pinned_name: None,
        }
    }
}

impl Frame {
    pub fn focused_control<'a>(
        &self,
        focus: &'a Option<(usize, String)>,
        active: bool,
        menu_open: bool,
    ) -> Option<&'a str> {
        focus
            .as_ref()
            .filter(|(window, _)| *window == self.id && active && !menu_open)
            .map(|(_, key)| key.as_str())
    }

    pub fn draw(
        &self,
        fb: &mut Framebuffer,
        icon: IconKind,
        active: bool,
        streaming: bool,
        footer: Option<WindowFooter>,
        style: ChromeStyle,
        base: &Win95Palette,
        input: ControlInput<'_>,
    ) -> WindowChromeRects {
        let Some(footer) = footer else {
            let zero = Rect::new(0, 0, 0, 0);
            return WindowChromeRects {
                titlebar: zero,
                body: self.rect,
                statusbar: zero,
                btn_min: zero,
                btn_max: zero,
                btn_close: zero,
                resize_grip: None,
            };
        };
        draw_window_frame(
            fb,
            self.rect,
            &self.title,
            icon,
            active,
            self.restore_rect.is_some(),
            streaming,
            footer,
            style,
            base,
            CaptionInput {
                pointer: input.pointer,
                press: input.press.filter(|_| input.down),
                button_down: input.down,
            },
        )
    }
}

pub trait Window: DerefMut<Target = Frame> {
    fn is_run(&self) -> bool;
}

pub struct SliderDrag {
    pub id: usize,
    pub variable: String,
    pub min: f64,
    pub max: f64,
    pub x: i32,
    pub width: i32,
}

impl SliderDrag {
    pub fn value(&self, x: i32) -> Value {
        let f = (f64::from(x - self.x) / f64::from(self.width.max(1))).clamp(0.0, 1.0);
        Value::Num(self.min + f * (self.max - self.min))
    }
}

pub struct Desktop<W> {
    pub windows: Vec<W>, // back to front
    next_id: usize,
    pub active_tabs: BTreeMap<String, String>,
    pub prompt_focused: bool,
    pub text_focus: Option<(usize, String)>,
    pub control_focus: Option<(usize, String)>,
    pub pressed: Option<(usize, i32, i32)>,
    pub pressed_start: bool,
    pub pressed_task: Option<usize>,
    pub dragging_win: Option<(usize, i32, i32)>,
    pub resizing_win: Option<(usize, i32, i32)>,
    pub dragging_slider: Option<SliderDrag>,
}

impl<W: Window> Desktop<W> {
    pub fn new() -> Self {
        Self {
            windows: Vec::new(),
            next_id: 1,
            active_tabs: BTreeMap::new(),
            prompt_focused: false,
            text_focus: None,
            control_focus: None,
            pressed: None,
            pressed_start: false,
            pressed_task: None,
            dragging_win: None,
            resizing_win: None,
            dragging_slider: None,
        }
    }

    pub fn allocate_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn active(&self) -> Option<&W> {
        self.windows.iter().rev().find(|w| !w.minimized)
    }
    pub fn active_id(&self) -> Option<usize> {
        self.active().map(|w| w.id)
    }

    fn sync_focus(&mut self) {
        self.prompt_focused = self.active().is_some_and(Window::is_run);
        if self.prompt_focused {
            self.control_focus = None;
        }
    }

    pub fn focus(&mut self, id: usize) {
        if let Some(i) = self.windows.iter().position(|w| w.id == id) {
            let mut win = self.windows.remove(i);
            win.minimized = false;
            self.windows.push(win);
            self.sync_focus();
        }
    }

    pub fn minimize(&mut self, id: usize) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.minimized = true;
            if self
                .text_focus
                .as_ref()
                .is_some_and(|(owner, _)| *owner == id)
            {
                self.text_focus = None;
            }
            self.sync_focus();
        }
    }

    pub fn maximize_or_restore(&mut self, id: usize, area: Rect) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            if let Some(rect) = w.restore_rect.take() {
                w.rect = rect;
            } else {
                w.restore_rect = Some(w.rect);
                w.rect = area;
            }
        }
    }

    pub fn release_pointer(&mut self) {
        self.dragging_win = None;
        self.resizing_win = None;
        self.dragging_slider = None;
        self.pressed = None;
    }

    pub fn remove(&mut self, id: usize) {
        self.windows.retain(|w| w.id != id);
        if self
            .text_focus
            .as_ref()
            .is_some_and(|(owner, _)| *owner == id)
        {
            self.text_focus = None;
        }
        if self
            .control_focus
            .as_ref()
            .is_some_and(|(owner, _)| *owner == id)
        {
            self.control_focus = None;
        }
        if self.pressed_task == Some(id) {
            self.pressed_task = None;
        }
        let prefix = format!("w{id}_");
        self.active_tabs.retain(|key, _| !key.starts_with(&prefix));
        self.release_pointer();
        self.sync_focus();
    }

    pub fn place_app(&self, area: Rect, rect: Rect) -> Rect {
        let mut r = fit(area, rect);
        if let Some(w) = self.windows.iter().find(|w| w.is_run() && !w.minimized) {
            let dialog = w.rect;
            if r.intersect(dialog).is_some() {
                if r.h + 6 <= dialog.y {
                    r.y = dialog.y - r.h - 6;
                } else if r.w + 6 <= area.w - dialog.x - dialog.w {
                    r.x = dialog.x + dialog.w + 6;
                } else if r.h <= dialog.y {
                    r.y = 0;
                }
            }
        }
        r
    }
}

pub fn fit(area: Rect, mut rect: Rect) -> Rect {
    rect.w = rect.w.min(area.w).max(1);
    rect.h = rect.h.min(area.h).max(1);
    rect.x = rect.x.clamp(0, (area.w - rect.w).max(0));
    rect.y = rect.y.clamp(0, (area.h - rect.h).max(0));
    rect
}

pub fn center(area: Rect, width: i32, height: i32) -> Rect {
    Rect::new(
        ((area.w - width) / 2).max(0),
        ((area.h - height) / 2).max(0),
        width,
        height,
    )
}

pub enum Dispatch {
    Body,
    Consumed,
    Close,
}

pub type Point = (i32, i32);
pub fn constrain(mouse: Point, offset: Point, min: Point, max: Point) -> Point {
    (
        (mouse.0 + offset.0).clamp(min.0, max.0),
        (mouse.1 + offset.1).clamp(min.1, max.1),
    )
}

impl<W: Window> Desktop<W> {
    /// Resolve pointer capture once for both the caption and client controls.
    pub fn controls<'a>(
        &self,
        win: &W,
        mouse: MouseState,
        pointed: bool,
        focus: Option<&'a str>,
    ) -> ControlInput<'a> {
        ControlInput {
            pointer: pointed.then_some((mouse.x, mouse.y)),
            press: self
                .pressed
                .filter(|(id, _, _)| *id == win.id && pointed)
                .map(|(_, x, y)| (x, y)),
            down: mouse.left,
            focus,
        }
    }

    pub fn pointer(
        &mut self,
        id: usize,
        chrome: WindowChromeRects,
        area: Rect,
        m: MouseState,
        down: bool,
        up: bool,
    ) -> Dispatch {
        let over = |r: Rect| r.contains(m.x, m.y);
        let caption = chrome.caption_at(m.x, m.y);
        if down {
            if caption.is_some() {
                self.pressed = Some((id, m.x, m.y));
                return Dispatch::Consumed;
            }
            self.focus(id);
            let Some(w) = self.windows.last().filter(|w| w.id == id) else {
                return Dispatch::Consumed;
            };
            if chrome.resize_grip.is_some_and(over) {
                self.resizing_win = Some((id, w.rect.w - m.x, w.rect.h - m.y));
                return Dispatch::Consumed;
            }
            if over(chrome.titlebar) {
                if w.restore_rect.is_none() {
                    self.dragging_win = Some((id, m.x - w.rect.x, m.y - w.rect.y));
                }
                return Dispatch::Consumed;
            }
            if over(chrome.body) || over(chrome.statusbar) {
                self.pressed = Some((id, m.x, m.y));
            }
        }
        if up {
            if let Some(button) = caption.filter(|button| {
                self.pressed.is_some_and(|(window, x, y)| {
                    window == id && chrome.caption_at(x, y) == Some(*button)
                })
            }) {
                match button {
                    CaptionButton::Minimize => self.minimize(id),
                    CaptionButton::Maximize => {
                        self.focus(id);
                        self.maximize_or_restore(id, area);
                    }
                    CaptionButton::Close => return Dispatch::Close,
                }
                return Dispatch::Consumed;
            }
        }
        Dispatch::Body
    }

    // PC can delegate the coordinate calculation to the userspace compositor.
    // The size policy belongs to each client (fixed canvas, dialog, etc.).
    pub fn drag(
        &mut self,
        m: MouseState,
        area: Rect,
        constrain: impl Fn(Point, Point, Point, Point) -> Point,
        minimum: impl Fn(&W) -> Point,
        mut changed: impl FnMut(&mut W, bool),
    ) {
        if let Some((id, dx, dy)) = self.dragging_win {
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                let max = ((area.w - w.rect.w).max(0), (area.h - w.rect.h).max(0));
                let (x, y) = constrain((m.x, m.y), (-dx, -dy), (0, 0), max);
                w.rect.x = x;
                w.rect.y = y;
                changed(w, false);
            }
        }
        if let Some((id, dx, dy)) = self.resizing_win {
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                let max = ((area.w - w.rect.x).max(1), (area.h - w.rect.y).max(1));
                let min = minimum(w);
                let (width, height) = constrain(
                    (m.x, m.y),
                    (dx, dy),
                    (min.0.min(max.0), min.1.min(max.1)),
                    max,
                );
                w.rect.w = width;
                w.rect.h = height;
                changed(w, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Client(Frame);
    impl core::ops::Deref for Client {
        type Target = Frame;
        fn deref(&self) -> &Frame {
            &self.0
        }
    }
    impl DerefMut for Client {
        fn deref_mut(&mut self) -> &mut Frame {
            &mut self.0
        }
    }
    impl Window for Client {
        fn is_run(&self) -> bool {
            self.id == 1
        }
    }
    fn pair() -> Desktop<Client> {
        let mut wm = Desktop::new();
        for id in [1, 2] {
            wm.windows
                .push(Client(Frame::new(id, "", Rect::new(30, 40, 400, 240))));
        }
        wm
    }
    #[test]
    fn z_order_minimize_and_restore_preserve_geometry() {
        let mut wm = pair();
        wm.focus(1);
        assert!(wm.prompt_focused);
        wm.minimize(1);
        assert_eq!(wm.active_id(), Some(2));
        assert!(!wm.prompt_focused);
        wm.focus(1);
        let normal = wm.active().unwrap().rect;
        let area = Rect::new(0, 0, 640, 448);
        wm.maximize_or_restore(1, area);
        assert_eq!(wm.active().unwrap().rect, area);
        wm.maximize_or_restore(1, area);
        assert_eq!(wm.active().unwrap().rect, normal);
        wm.active_tabs.insert("w1_tab".into(), "first".into());
        wm.active_tabs.insert("w10_tab".into(), "other".into());
        wm.remove(1);
        assert_eq!(wm.active_id(), Some(2));
        assert_eq!(wm.active_tabs.len(), 1);
        assert!(wm.active_tabs.contains_key("w10_tab"));
    }
    #[test]
    fn capture_keeps_the_grab_offset_and_bounds_the_client() {
        let mut wm = pair();
        let area = Rect::new(0, 0, 640, 448);
        let mouse = |x, y| MouseState {
            x,
            y,
            left: true,
            right: false,
            middle: false,
        };
        let empty = Rect::new(0, 0, 0, 0);
        let chrome = WindowChromeRects {
            titlebar: Rect::new(30, 40, 400, 22),
            body: empty,
            statusbar: empty,
            btn_min: empty,
            btn_max: empty,
            btn_close: Rect::new(406, 44, 16, 16),
            resize_grip: Some(Rect::new(414, 264, 16, 16)),
        };
        wm.pointer(1, chrome, area, mouse(50, 48), true, false);
        wm.drag(mouse(120, 88), area, constrain, |_| (320, 96), |_, _| {});
        assert_eq!(wm.active().unwrap().rect, Rect::new(100, 80, 400, 240));
        wm.release_pointer();
        wm.pointer(2, chrome, area, mouse(426, 277), true, false);
        wm.drag(mouse(0, 900), area, constrain, |_| (320, 96), |_, _| {});
        assert_eq!(wm.active().unwrap().rect, Rect::new(30, 40, 320, 408));
        wm.release_pointer();
        wm.pointer(2, chrome, area, mouse(410, 50), true, false);
        assert!(matches!(
            wm.pointer(1, chrome, area, mouse(410, 50), false, true),
            Dispatch::Body
        ));
        assert!(matches!(
            wm.pointer(2, chrome, area, mouse(410, 50), false, true),
            Dispatch::Close
        ));
    }

    #[test]
    fn task_buttons_capture_by_id_and_restore_the_same_window() {
        use crate::ui::desktop::TaskLayout;
        let mut fb = Framebuffer::offscreen(800, 600);
        for style in [ChromeStyle::Compact, ChromeStyle::Classic] {
            for distributed in [false, true] {
                let mut wm = pair();
                let mut event = |wm: &mut Desktop<Client>, n, left| {
                    let mut m = MouseState {
                        x: 0,
                        y: 585,
                        left,
                        middle: false,
                        right: false,
                    };
                    let palette = style.palette(Win95Palette::default());
                    let mut bar =
                        wm.taskbar(&mut fb, 570, style, palette, m, false, false, false, 0);
                    m.x = bar.tab_x + 12 + n * 155;
                    m.y = bar.tray.y + 5;
                    bar = wm.taskbar(&mut fb, 570, style, palette, m, left, !left, false, 0);
                    let layout = if distributed {
                        TaskLayout::Distributed
                    } else {
                        TaskLayout::Fixed
                    };
                    wm.tasks(&mut fb, &bar, bar.tray.x, layout, |_| IconKind::App)
                };
                assert!(event(&mut wm, 0, true));
                assert!(!event(&mut wm, 1, false));
                assert_eq!(wm.active_id(), Some(2));
                for target in [Some(1), Some(2), Some(1)] {
                    assert!(event(&mut wm, 0, true));
                    assert!(event(&mut wm, 0, false));
                    assert_eq!(wm.active_id(), target);
                }
            }
        }
    }
}
