//! Start menu model, keyboard navigation, scrolling, painting and click capture.
//! The catalog and command dispatch belong to the host.
use crate::gfx::{
    controls::{ControlState, ControlStyle},
    icons::{symbol_16, IconKind},
    Framebuffer, Rect,
};
use crate::input::{KeyEvent, MouseState};
use alloc::string::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Start,
    Apps,
    Examples,
    Power,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Self::Start => "kui",
            Self::Apps => "Apps",
            Self::Examples => "Examples",
            Self::Power => "Power",
        }
    }
}

pub enum Layout {
    Framed,
    Flat,
}
pub enum Item {
    Back(Page),
    Page,
    Command,
}
pub trait Command: Clone + Eq {
    fn item(&self) -> Item;
    fn divider(&self) -> bool;
}

pub enum Navigation {
    Activate,
    Back,
    Toggle,
    Stay,
}
pub enum Pointer {
    Dismiss,
    Activate(usize),
    Stay,
}

pub struct Menu<A> {
    pub page: Page,
    pub first: usize,
    pub index: usize,
    pub keyboard: bool,
    // The live app list can change between button down and release.
    pressed: Option<(usize, A)>,
}

#[derive(Clone)]
pub struct Entry<A> {
    pub label: String,
    pub icon: IconKind,
    pub action: A,
}

impl<A> Entry<A> {
    pub fn new(label: &str, icon: IconKind, action: A) -> Self {
        Self {
            label: label.into(),
            icon,
            action,
        }
    }
}

impl<A: Command> Menu<A> {
    pub fn new(page: Page, index: usize, keyboard: bool) -> Self {
        Self {
            first: 0,
            page,
            index,
            keyboard,
            pressed: None,
        }
    }

    pub fn key(&mut self, key: KeyEvent, entries: &[Entry<A>]) -> Navigation {
        self.pressed = None;
        self.keyboard = true;
        let len = entries.len().max(1);
        match key {
            KeyEvent::Up | KeyEvent::Down | KeyEvent::Tab => {
                let step = if key == KeyEvent::Up { len - 1 } else { 1 };
                self.index = (self.index + step) % len;
                Navigation::Stay
            }
            KeyEvent::Enter => Navigation::Activate,
            KeyEvent::Right
                if entries
                    .get(self.index)
                    .is_some_and(|e| matches!(e.action.item(), Item::Page)) =>
            {
                Navigation::Activate
            }
            KeyEvent::Escape | KeyEvent::Left => Navigation::Back,
            KeyEvent::Super => Navigation::Toggle,
            _ => Navigation::Stay,
        }
    }

    pub fn draw(
        &mut self,
        fb: &mut Framebuffer,
        area: Rect,
        controls: ControlStyle,
        entries: &[Entry<A>],
        mouse: MouseState,
        down: bool,
        up: bool,
        scroll_rows: i32,
        layout: Layout,
        icon_for: impl Fn(&Entry<A>) -> IconKind,
    ) -> Pointer {
        if entries.is_empty() {
            return Pointer::Dismiss;
        }
        self.index = self.index.min(entries.len() - 1);
        let framed = matches!(layout, Layout::Framed);
        use crate::gfx::controls::compact::{
            ACTION_GAP as GAP, MENU_ROW as ROW, MENU_WIDTH as WIDTH,
        };

        let pad = if framed {
            3
        } else {
            crate::gfx::controls::compact::UNIT
        };
        // Give up group spacing before hiding any commands in a short work area.
        let divider = |index: usize| match self.page {
            Page::Start => entries[index].action.divider(),
            _ => index == 1,
        };
        let groups = (0..entries.len()).filter(|&i| divider(i)).count() as i32;
        let capacity = ((area.h - 2 * pad) / ROW).max(1) as usize;
        let visible = entries.len().min(capacity);
        let max_first = entries.len() - visible;
        let min_first = self.index.saturating_sub(visible - 1);
        self.first = if framed {
            min_first
        } else {
            self.first.min(max_first).clamp(min_first, self.index)
        };
        let rows_height = 2 * pad + visible as i32 * ROW;
        let grouped = visible == entries.len() && rows_height + groups * GAP <= area.h;
        let height = (rows_height + if grouped { groups * GAP } else { 0 }).min(area.h);
        let margin = (if framed { 4 } else { pad }).min(area.w / 2);
        let bounds = Rect::new(
            area.x + margin,
            area.y + area.h - height,
            WIDTH.min(area.w - 2 * margin),
            height,
        );

        if scroll_rows != 0 && !mouse.left && !up && bounds.contains(mouse.x, mouse.y) {
            self.first = self
                .first
                .saturating_add_signed(scroll_rows as isize)
                .min(max_first);
            self.index = self.index.clamp(self.first, self.first + visible - 1);
        }
        let first = self.first;
        let p = controls.palette;
        let old_clip = fb.clip();
        fb.set_clip(Some(bounds));
        if framed {
            controls.bevel(fb, bounds, crate::gfx::controls::Bevel::Container, p.face);
        } else {
            controls.panel(fb, bounds);
        }

        if down {
            self.pressed = None;
        }
        let mut hit = None;
        let mut y = bounds.y + pad;
        let scrolling = visible < entries.len();
        let width = (bounds.w - 2 * pad - if scrolling { GAP } else { 0 }).max(0);
        if scrolling {
            let track = visible as i32 * ROW;
            let thumb = (track * visible as i32 / entries.len() as i32).max(4);
            let offset = (track - thumb) * first as i32 / (entries.len() - visible) as i32;
            if framed {
                fb.fill_rect(bounds.x + bounds.w - 8, y, 4, track, p.title_inactive_l);
            }
            fb.fill_rect(bounds.x + bounds.w - 8, y + offset, 4, thumb, p.muted);
        }
        for (index, entry) in entries.iter().enumerate().skip(first).take(visible) {
            if grouped && divider(index) {
                if framed {
                    controls.rule(fb, bounds.x + 6, y + 3, width - 6);
                } else {
                    controls.rule(fb, bounds.x + 12, y + GAP / 2, width - 16);
                }
                y += GAP;
            }
            let row = Rect::new(bounds.x + pad, y, width, ROW);
            let over = row.contains(mouse.x, mouse.y) && bounds.contains(mouse.x, mouse.y);
            if over {
                hit = Some(index);
                if down {
                    self.pressed = Some((index, entry.action.clone()));
                }
            }
            let selected = index == self.index;
            let state = ControlState {
                hovered: over && !mouse.left,
                pressed: over
                    && mouse.left
                    && self
                        .pressed
                        .as_ref()
                        .is_some_and(|(i, action)| *i == index && *action == entry.action),
                focused: selected && self.keyboard,
                disabled: false,
            };
            controls.row(
                fb,
                row,
                p.face,
                selected || (framed && state.hovered),
                state,
            );
            let icon_y = row.y + (ROW - 16) / 2;
            let line_y = fb.text_face().center_line(row.y, ROW);
            let icon = icon_for(entry);
            symbol_16(
                fb,
                row.x + if framed { 6 } else { 8 },
                icon_y,
                icon,
                if framed && entry.icon == IconKind::KuiLogo {
                    controls.bright()
                } else {
                    p.text
                },
            );
            let right = row.x + row.w - 8;
            let trailing = match entry.action.item() {
                Item::Page if row.w >= 64 && !framed => {
                    symbol_16(fb, right - 16, icon_y, IconKind::ChevronRight, p.muted);
                    24
                }
                Item::Page if row.w >= 64 => {
                    for i in 0..5 {
                        fb.fill_rect(row.x + row.w - 13 + i, row.y + 7 + i, 1, 9 - 2 * i, p.text);
                    }
                    24
                }
                Item::Back(page) => {
                    let title = page.title();
                    let w = fb.text_width(title, true).min((row.w - 96).max(0));
                    fb.draw_text_clipped(right - w, line_y, w, title, p.muted, true);
                    w + 8
                }
                _ => 0,
            };
            fb.draw_text_clipped(
                row.x + 32,
                line_y,
                row.w - 40 - trailing,
                &entry.label,
                p.text,
                false,
            );
            y += ROW;
        }
        fb.set_clip(old_clip);
        if down && !bounds.contains(mouse.x, mouse.y) {
            return Pointer::Dismiss;
        }
        if up {
            if let Some((index, action)) = self.pressed.take() {
                if hit == Some(index) && entries[index].action == action {
                    return Pointer::Activate(index);
                }
            }
        }
        Pointer::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::win95::{ChromeStyle, Win95Palette};

    #[derive(Clone, Eq, PartialEq)]
    enum Action {
        Apps,
        Open(u8),
    }
    impl Command for Action {
        fn item(&self) -> Item {
            match self {
                Self::Apps => Item::Page,
                Self::Open(_) => Item::Command,
            }
        }
        fn divider(&self) -> bool {
            false
        }
    }

    #[test]
    fn arrow_keys_wrap_and_only_expand_pages() {
        let entries = [
            Entry::new("Apps", IconKind::Apps, Action::Apps),
            Entry::new("Run", IconKind::RunPrompt, Action::Open(1)),
        ];
        let mut menu = Menu::new(Page::Start, 0, false);
        assert!(matches!(menu.key(KeyEvent::Up, &entries), Navigation::Stay));
        assert_eq!(menu.index, 1);
        assert!(matches!(
            menu.key(KeyEvent::Right, &entries),
            Navigation::Stay
        ));
        menu.key(KeyEvent::Tab, &entries);
        assert_eq!(menu.index, 0);
        assert!(matches!(
            menu.key(KeyEvent::Right, &entries),
            Navigation::Activate
        ));
        assert!(matches!(
            menu.key(KeyEvent::Left, &entries),
            Navigation::Back
        ));
        assert!(menu.keyboard);
    }

    #[test]
    fn a_changed_command_under_the_pointer_cannot_take_a_release() {
        let mut fb = Framebuffer::offscreen(640, 480);
        for framed in [true, false] {
            let mut menu = Menu::new(Page::Apps, 0, false);
            let mut draw = |left, command| {
                let mouse = MouseState {
                    x: 24,
                    y: 438,
                    left,
                    right: false,
                    middle: false,
                };
                let entries = [Entry::new("Program", IconKind::App, Action::Open(command))];
                menu.draw(
                    &mut fb,
                    Rect::new(0, 0, 640, 450),
                    ControlStyle::new(ChromeStyle::Compact, Win95Palette::default()),
                    &entries,
                    mouse,
                    left,
                    !left,
                    0,
                    if framed { Layout::Framed } else { Layout::Flat },
                    |e| e.icon,
                )
            };
            assert!(matches!(draw(true, 1), Pointer::Stay));
            assert!(matches!(draw(false, 2), Pointer::Stay));
            assert!(matches!(draw(true, 2), Pointer::Stay));
            assert!(matches!(draw(false, 2), Pointer::Activate(0)));
            assert!(matches!(draw(false, 2), Pointer::Stay));
        }
    }
}
