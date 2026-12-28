use crate::input::{KeyEvent, MouseState};
use alloc::{string::String, vec, vec::Vec};

use super::{desktop::app_icon, KuiOs, WindowKind};
use crate::drivers::power;
use crate::gfx::{
    controls::ControlStyle,
    icons::{draw_icon_16, IconKind},
    win95::{draw_bevel_raised, ChromeStyle},
    Framebuffer, Rect,
};

pub(super) const DEMOS: [(&str, &str, IconKind); 11] = [
    (
        "Synth",
        "Build a clean PC speaker synthesizer with piano keys and a note duration slider",
        IconKind::Synth,
    ),
    (
        "Plasma",
        "Build a plasma shader window with a Canvas and a speed slider",
        IconKind::Shader,
    ),
    (
        "Hardware",
        "Build a hardware monitor with memory history, PCI devices and live activity",
        IconKind::Computer,
    ),
    (
        "Theme",
        "Preview a slate theme with warm gray windows and dark green title bars",
        IconKind::Theme,
    ),
    ("Room Mixer", "/room mixer", IconKind::Synth),
    ("Network Watch", "/network watch", IconKind::Watch),
    ("Stopwatch", "/stopwatch", IconKind::Stopwatch),
    ("Process Rescue", "/protect stopwatch", IconKind::Stopwatch),
    ("Offline Desk", "/workspace offline", IconKind::Watch),
    ("Linux Text Tools", "/linux tools", IconKind::Linux),
    ("Audio Workspace", "/setup audio", IconKind::Theme),
];

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Action {
    Back(Page),
    Page(Page),
    Window(WindowKind),
    App(String),
    Prompt(&'static str),
    Command(&'static str),
    RestartDesktop,
    Emacs,
}

use crate::ui::launcher::{self as launch, Item, Navigation, Pointer, Layout, Page};
pub(super) type MenuState = launch::Menu<Action>;
type Entry = launch::Entry<Action>;

impl launch::Command for Action {
    fn item(&self) -> Item {
        match self {
            Self::Page(_) => Item::Page,
            Self::Back(page) => Item::Back(*page),
            _ => Item::Command,
        }
    }
    fn divider(&self) -> bool {
        matches!(self, Self::Window(WindowKind::Files | WindowKind::Monitor) | Self::Page(Page::Power))
    }
}
impl KuiOs {
    pub(super) fn toggle_start(&mut self) {
        self.shell.wm.pressed_start = false;
        self.shell.menu = self
            .shell
            .menu
            .is_none()
            .then(|| MenuState::new(Page::Start, 0, true));
    }

    pub(super) fn toggle_start_pointer(&mut self) {
        self.shell.menu = self
            .shell
            .menu
            .is_none()
            .then(|| MenuState::new(Page::Start, 0, false));
    }

    fn menu_entries(&self, page: Page) -> Vec<Entry> {
        use Action::{App, Prompt, RestartDesktop, Window};
        use IconKind::{Events, Folder, Gateway, KuiLogo, OpenUi, Power, RunPrompt, Theme};
        let compact = self.chrome_style == ChromeStyle::Compact;
        let mut entries = match page {
            Page::Start => {
                let mut entries = vec![
                    Entry::new(if compact {"Run…"} else {"Run..."}, RunPrompt, Window(WindowKind::Run)),
                    Entry::new(
                        "Apps",
                        if compact { IconKind::Apps } else { Folder },
                        Action::Page(Page::Apps),
                    ),
                    Entry::new("Examples", IconKind::App, Action::Page(Page::Examples)),
                    Entry::new(if compact {"Open file…"} else {"Open file..."}, Folder, Window(WindowKind::Files)),
                    Entry::new("Terminal", IconKind::Console, Window(WindowKind::Terminal)),
                    Entry::new("GNU Emacs", IconKind::App, Action::Emacs),
                    Entry::new("Event Recorder", Events, App("events".into())),
                    Entry::new("OpenUI", OpenUi, Window(WindowKind::Monitor)),
                    Entry::new("Gateway setup", Gateway, Window(WindowKind::Gateway)),
                    Entry::new("About kui", KuiLogo, Window(WindowKind::About)),
                ];
                #[cfg(feature = "lab-https")]
                if crate::iwl8260::desktop::available() {
                    entries.insert(8, Entry::new("Wi-Fi", IconKind::Watch, Window(WindowKind::Wifi)));
                }
                if self.state.has_setup_undo() {
                    entries.push(Entry::new(
                        "Undo Desktop Setup",
                        Theme,
                        Prompt("/setup undo"),
                    ));
                }
                entries.push(Entry::new("Power", Power, Action::Page(Page::Power)));
                entries
            }
            Page::Apps => {
                let mut entries: Vec<_> = self
                    .state
                    .installed_apps
                    .viewers()
                    .iter()
                    .map(|app| Entry {
                        label: alloc::format!("{} - {}", app.definition().title, app.name()),
                        icon: IconKind::App,
                        action: Window(WindowKind::Viewer(app.id())),
                    })
                    .collect();
                entries.push(Entry::new("Reddit search", Events, Window(WindowKind::Reddit)));
                entries.push(Entry::new(
                    "DOOM shareware",
                    IconKind::App,
                    Action::Command("doom"),
                ));
                entries.push(Entry::new(
                    "Emacs (mg)",
                    IconKind::App,
                    Action::Command("emacs"),
                ));
                entries.extend(self.apps().into_iter().map(|app| {
                    let title = if compact && app == super::KERNEL_APP {
                        String::from("System")
                    } else {
                        self.app_title(&app).into()
                    };
                    let icon = self
                        .pinned_icons
                        .get(&app)
                        .copied()
                        .unwrap_or_else(|| app_icon(&app));
                    Entry {
                        label: title,
                        icon,
                        action: App(app),
                    }
                }));
                entries
            }
            Page::Examples => DEMOS
                .iter()
                .map(|(label, command, icon)| Entry::new(label, *icon, Prompt(command)))
                .collect(),
            Page::Power => vec![
                Entry::new(
                    "Shut down",
                    Power,
                    Window(WindowKind::Power(power::Action::Shutdown)),
                ),
                Entry::new(
                    "Restart",
                    if compact { IconKind::Restart } else { Power },
                    Window(WindowKind::Power(power::Action::Restart)),
                ),
                Entry::new(
                    "Restart desktop",
                    if compact {
                        IconKind::RestartDesktop
                    } else {
                        Power
                    },
                    RestartDesktop,
                ),
            ],
        };
        if compact && page != Page::Start {
            entries.insert(
                0,
                Entry::new("Back", IconKind::ChevronLeft, Action::Back(page)),
            );
        }
        entries
    }

    fn menu_action(&mut self, entries: Vec<Entry>, index: usize, keyboard: bool) {
        let Some(entry) = entries.into_iter().nth(index) else {
            return;
        };
        self.shell.menu = None;
        match entry.action {
            Action::Back(page) => self.menu_back(page, keyboard),
            Action::Page(page) => {
                // Enter on the first command. Up reaches Compact's Back row.
                let first = usize::from(self.chrome_style == ChromeStyle::Compact);
                self.shell.menu = Some(MenuState::new(page, first, keyboard));
            }
            Action::Window(kind) => self.open_shell(kind),
            Action::App(app) => self.open_app(&app),
            Action::Prompt(prompt) => self.send_prompt(prompt),
            Action::Command(line) => {
                self.open_shell(WindowKind::Terminal);
                self.terminal.launch_command(line);
            }
            Action::RestartDesktop => self.restart_shell(),
            Action::Emacs => {
                crate::task::emacs_job();
            }
        }
    }

    fn menu_back(&mut self, page: Page, keyboard: bool) {
        if page == Page::Start {
            self.shell.menu = None;
        } else {
            let index = self
                .menu_entries(Page::Start)
                .iter()
                .position(|entry| matches!(entry.action, Action::Page(p) if p == page))
                .unwrap_or(0);
            self.shell.menu = Some(MenuState::new(Page::Start, index, keyboard));
        }
    }

    pub(super) fn menu_key(&mut self, key: KeyEvent) -> bool {
        let Some(menu) = self.shell.menu.as_ref() else { return false; };
        let (page, index) = (menu.page, menu.index);
        let entries = self.menu_entries(page);
        match self.shell.menu.as_mut().unwrap().key(key, &entries) {
            Navigation::Activate => self.menu_action(entries, index, true),
            Navigation::Back => self.menu_back(page, true),
            Navigation::Toggle => self.toggle_start(),
            Navigation::Stay => {}
        }
        true
    }

    pub(super) fn draw_start_menu(
        &mut self,
        fb: &mut Framebuffer,
        mouse: MouseState,
        down: bool,
        up: bool,
    ) {
        let Some(menu) = self.shell.menu.as_ref() else {
            return;
        };
        if self.chrome_style == ChromeStyle::Classic {
            self.draw_classic_menu(fb, mouse, down);
            return;
        }
        let entries = self.menu_entries(menu.page);
        let controls = ControlStyle::new(self.chrome_style, self.palette());
        let menu = self.shell.menu.as_mut().unwrap();
        match menu.draw(fb, self.area, controls, &entries, mouse, down, up,
            0, Layout::Framed, |entry| super::desktop::compact_app_icon(&entry.label, entry.icon)) {
            Pointer::Dismiss => self.shell.menu = None,
            Pointer::Activate(index) => self.menu_action(entries, index, false),
            Pointer::Stay => {}
        }
    }

    fn draw_classic_menu(&mut self, fb: &mut Framebuffer, mouse: MouseState, click: bool) {
        const ROW_HEIGHT: i32 = 30;
        const HEADER_HEIGHT: i32 = 34;
        const FOOTER_HEIGHT: i32 = 22;
        let Some(menu) = self.shell.menu.as_ref() else {
            return;
        };
        let entries = self.menu_entries(menu.page);
        let palette = self.palette();
        let available_rows =
            ((self.area.h - HEADER_HEIGHT - FOOTER_HEIGHT - 6) / ROW_HEIGHT).max(1) as usize;
        let split = menu.page == Page::Start && self.area.w >= 434 && available_rows >= 6;
        let columns = if split { 2 } else { 1 };
        let section_height = if split { 22 } else { 0 };
        let rows = if split {
            entries.len().saturating_sub(4).max(4)
        } else {
            available_rows
        };
        let visible = entries.len().clamp(1, rows);
        let first = if split {
            0
        } else {
            menu.index
                .saturating_sub(visible - 1)
                .min(entries.len().saturating_sub(visible))
        };
        let height =
            HEADER_HEIGHT + section_height + visible as i32 * ROW_HEIGHT + FOOTER_HEIGHT + 6;
        let width = (if split { 422 } else { 294 }).min(self.area.w - 6);
        let rect = Rect::new(3, (self.area.h - height).max(0), width, height);
        fb.set_clip(Some(rect));
        fb.fill_rect(rect.x, rect.y, rect.w, rect.h, palette.face);
        draw_bevel_raised(fb, rect, &palette);
        let header = Rect::new(rect.x + 3, rect.y + 3, rect.w - 6, HEADER_HEIGHT);
        fb.fill_rect(
            header.x,
            header.y,
            header.w,
            header.h,
            palette.title_active_l,
        );
        fb.fill_rect(header.x, header.y + header.h - 2, header.w, 2, 0xb65839);
        let icon = if menu.page == Page::Start {
            IconKind::KuiLogo
        } else {
            IconKind::Folder
        };
        draw_icon_16(fb, header.x + 9, header.y + 9, icon);
        let title = menu.page.title();
        fb.draw_text(header.x + 35, header.y + 9, title, palette.title_text, true);
        let back = Rect::new(header.x + header.w - 62, header.y, 62, header.h);
        if menu.page != Page::Start {
            fb.draw_text(back.x + 5, back.y + 9, "< Back", palette.title_text, false);
        }
        let column_width = header.w / columns;
        if split {
            let top = header.y + header.h;
            fb.fill_rect(
                header.x + column_width,
                top,
                column_width,
                height - HEADER_HEIGHT - 6,
                palette.light,
            );
            fb.fill_rect(
                header.x + column_width - 1,
                top + 6,
                1,
                height - HEADER_HEIGHT - FOOTER_HEIGHT - 12,
                palette.shadow,
            );
            fb.draw_text(header.x + 9, top + 4, "Launch", palette.text, true);
            fb.draw_text(
                header.x + column_width + 9,
                top + 4,
                "System",
                palette.text,
                true,
            );
        }
        let mut clicked = None;
        let shown = if split { entries.len() } else { visible };
        for (index, entry) in entries.iter().enumerate().skip(first).take(shown) {
            let (column, row) = if split && index >= 4 {
                (1, index - 4)
            } else {
                (0, index - first)
            };
            let r = Rect::new(
                header.x + column * column_width,
                header.y + header.h + section_height + row as i32 * ROW_HEIGHT,
                column_width,
                ROW_HEIGHT,
            );
            let over = r.contains(mouse.x, mouse.y);
            let selected = menu.index == index;
            if selected {
                fb.fill_rect(r.x + 3, r.y + 1, r.w - 6, r.h - 2, palette.title_active_l);
            } else if over {
                let item = Rect::new(r.x + 3, r.y + 1, r.w - 6, r.h - 2);
                fb.stroke_rect(item.x, item.y, item.w, item.h, palette.title_active_l);
            }
            draw_icon_16(fb, r.x + 9, r.y + 7, entry.icon);
            let ink = if selected {
                palette.title_text
            } else {
                palette.text
            };
            let submenu = matches!(entry.action, Action::Page(_));
            fb.draw_text_clipped(
                r.x + 35,
                r.y + 7,
                r.w - if submenu { 55 } else { 41 },
                &entry.label,
                ink,
                false,
            );
            if submenu {
                fb.draw_char(r.x + r.w - 19, r.y + 7, '>', ink, false);
            }
            if click && over {
                clicked = Some(index);
            }
        }
        let y = rect.y + rect.h - FOOTER_HEIGHT - 3;
        fb.fill_rect(header.x, y, header.w, FOOTER_HEIGHT, palette.face);
        fb.fill_rect(header.x + 7, y, header.w - 14, 1, palette.shadow);
        let hint = if !split && entries.len() > visible {
            "Up/Down to scroll"
        } else if menu.page == Page::Start {
            "Super to close"
        } else {
            "Esc to go back"
        };
        fb.draw_text(header.x + 9, y + 4, hint, palette.text, false);
        fb.set_clip(None);
        if click {
            if let Some(index) = clicked {
                self.menu_action(entries, index, false);
            } else if menu.page != Page::Start && back.contains(mouse.x, mouse.y) {
                self.menu_back(menu.page, false);
            } else if !rect.contains(mouse.x, mouse.y) {
                self.shell.menu = None;
            }
        }
    }
}
