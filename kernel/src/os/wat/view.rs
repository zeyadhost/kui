//! Notebook colours and typography adapted from Wat (MIT, assets/Wat-LICENSE).
//! Native framebuffer art and atlases. No SVG or icon dependencies.
use super::{Action, Fix, Page, Panel};
use crate::{
    arch::pic_pit,
    gfx::{controls::ButtonRole, typography::TextFace, Framebuffer, Rect},
    os::desktop::NativeControls,
    ui::renderer::HitKind,
};
use alloc::format;

const PAPER: u32 = 0xfbfaf6;
const INK: u32 = 0x262a33;
const PEN: u32 = 0x3b5bdb;
const RED: u32 = 0xcf3b27;
const GREEN: u32 = 0x1f7a4b;
const YELLOW: u32 = 0xffcf33;
const MUTED: u32 = 0x565d6d;

fn duck(fb: &mut Framebuffer, x: i32, y: i32, happy: bool) {
    // Offset the inner strokes slightly. Keep the ink still between frames.
    let stroke = |fb: &mut Framebuffer, pts: &[(i32, i32)], color| {
        for w in pts.windows(2) {
            for i in 0..2 {
                fb.draw_line(
                    x + w[0].0,
                    y + w[0].1 + i,
                    x + w[1].0,
                    y + w[1].1 + i,
                    color,
                );
            }
        }
    };
    stroke(fb, &[(6, 92), (42, 94), (96, 91), (109, 92)], PEN);
    stroke(fb, &[(25, 98), (74, 97)], PEN);
    let outline = [
        (11, 52),
        (24, 58),
        (43, 57),
        (52, 49),
        (50, 33),
        (56, 22),
        (75, 20),
        (86, 32),
        (79, 50),
        (84, 58),
        (88, 69),
        (81, 81),
        (64, 87),
        (36, 86),
        (22, 78),
        (15, 68),
        (11, 52),
    ];
    for row in 20..87 {
        let mut edges = [0; 8];
        let mut n = 0;
        for w in outline.windows(2) {
            let ((a, b), (c, d)) = (w[0], w[1]);
            if (b <= row) != (d <= row) {
                edges[n] = a + (c - a) * (row - b) / (d - b);
                n += 1;
            }
        }
        edges[..n].sort_unstable();
        for pair in edges[..n].chunks_exact(2) {
            fb.fill_rect(x + pair[0], y + row, pair[1] - pair[0], 1, YELLOW);
        }
    }
    stroke(fb, &outline, INK);
    fb.fill_circle(x + 68, y + 34, 21, INK);
    fb.fill_circle(x + 68, y + 34, 19, YELLOW);
    fb.fill_rect(x + 54, y + 45, 22, 13, YELLOW);
    for dy in 0..11 {
        fb.fill_rect(x + 81, y + 36 + dy, 21 - 3 * (dy - 5i32).abs(), 1, 0xf08a24);
    }
    stroke(fb, &[(81, 35), (103, 41), (85, 47), (80, 46)], INK);
    if happy {
        stroke(fb, &[(69, 33), (73, 30), (77, 33)], INK);
    } else {
        fb.fill_circle(x + 73, y + 32, 3, INK);
        fb.put_pixel(x + 74, y + 31, PAPER);
    }
    stroke(fb, &[(33, 64), (42, 73), (55, 74), (66, 67), (62, 60)], INK);
    stroke(fb, &[(35, 65), (40, 65), (42, 63)], INK);
    if happy {
        stroke(fb, &[(9, 27), (18, 36), (34, 14)], GREEN);
        stroke(fb, &[(8, 28), (17, 38), (35, 15)], GREEN);
    } else {
        fb.draw_text_scaled(x + 17, y + 10, "?", RED, 2);
        stroke(fb, &[(38, 37), (43, 40)], RED);
    }
}

fn note(fb: &mut Framebuffer, x: i32, y: i32, w: i32, text: &str, color: u32) {
    let mut rest = text;
    for i in 0..3 {
        if rest.is_empty() {
            break;
        }
        // Model literals are bounded printable ASCII.
        let mut n = rest.len();
        while n > 0 && fb.text_width(&rest[..n], false) > w {
            n -= 1;
        }
        if n < rest.len() {
            n = rest[..n].rfind(' ').unwrap_or(n);
        }
        fb.draw_text_clipped(x, y + i * 21, w, &rest[..n], color, false);
        rest = rest[n..].trim_start();
    }
}

fn hop_offset(elapsed_ms: u64) -> i32 {
    const DURATION: u64 = 480;
    const UP: u64 = 264;
    const HEIGHT: i32 = 26;
    if elapsed_ms >= DURATION {
        0
    } else if elapsed_ms < UP {
        (HEIGHT * elapsed_ms as i32) / UP as i32
    } else {
        (HEIGHT * (DURATION - elapsed_ms) as i32) / (DURATION - UP) as i32
    }
}

impl Panel {
    pub(in crate::os) fn draw(&self, fb: &mut Framebuffer, r: Rect, c: &mut NativeControls<'_>) {
        let previous = fb.text_face();
        fb.set_text_face(TextFace::Wat);
        self.draw_body(fb, r, c);
        fb.set_text_face(previous);
    }

    fn draw_body(&self, fb: &mut Framebuffer, r: Rect, c: &mut NativeControls<'_>) {
        let x = r.x + 24;
        let y = r.y;
        let width = r.w - 48;
        let bottom = y + r.h;
        fb.fill_rect(r.x, y, r.w, r.h, PAPER);
        for dy in (45..r.h - 58).step_by(22) {
            fb.fill_rect(r.x, y + dy, r.w, 1, 0xe7ebef);
        }
        fb.fill_rect(x - 11, y, 1, r.h - 58, 0xefd6d0);
        fb.set_text_face(TextFace::WatTitle);
        let logo_w = (fb.text_width("wat?", false) + 14).max(72);
        fb.set_text_face(TextFace::Wat);
        fb.fill_rect(x, y + 13, logo_w, 28, YELLOW);
        fb.draw_line(x - 2, y + 14, x + logo_w + 1, y + 11, YELLOW);
        fb.set_text_face(TextFace::WatTitle);
        fb.draw_text_scaled(x + 7, y + 17, "wat?", INK, 1);
        fb.set_text_face(TextFace::WatMono);
        fb.draw_text_clipped(
            x + logo_w + 18,
            y + 19,
            190,
            "Field notes",
            MUTED,
            false,
        );
        let source = if self.success {
            format!("{} / exit {} -> 0", self.source, self.facts.status)
        } else {
            format!("{} / exit {}", self.source, self.facts.status)
        };
        fb.draw_text(
            x + width - fb.text_width(&source, false),
            y + 19,
            &source,
            MUTED,
            false,
        );
        fb.set_text_face(TextFace::Wat);
        let button = |fb: &mut Framebuffer,
                      c: &mut NativeControls<'_>,
                      dx,
                      w,
                      label: &str,
                      key: &str,
                      a: Option<Action>,
                      primary| {
            let rect = Rect::new(r.x + dx, bottom - 51, w, 32);
            let role = if primary {
                ButtonRole::Primary
            } else {
                ButtonRole::Normal
            };
            let saved = c.style.palette;
            if c.style.is_compact() && primary {
                c.style.palette.accent = INK;
                c.style.palette.field_bg = YELLOW;
            }
            c.button(fb, rect, label, key, role, a.map(HitKind::Wat));
            c.style.palette = saved;
        };
        let heading = |fb: &mut Framebuffer, s: &str| {
            fb.set_text_face(TextFace::WatTitle);
            let scale = fb.text_face().fitting_scale(s, width, 2);
            let top = y + 58 + if scale == 2 { 0 } else { 14 };
            fb.draw_text_scaled(x, top, s, INK, scale);
            let end = (fb.text_width(s, false).saturating_mul(scale)).min(width);
            fb.set_text_face(TextFace::Wat);
            fb.draw_line(x, y + 102, x + end, y + 100, PEN);
            fb.draw_line(x + 1, y + 103, x + (end - 20).max(40), y + 102, PEN);
        };
        match self.page {
            Page::Card => {
                let title = if self.success {
                    "Fixed"
                } else if self.card.title.is_empty() {
                    "Reading the failure…"
                } else {
                    &self.card.title
                };
                heading(fb, title);
                let lift = self
                    .fixed_at
                    .map(|at| hop_offset(pic_pit::uptime_ms().saturating_sub(at)))
                    .unwrap_or(0);
                duck(fb, x + width - 115, y + 103 - lift, self.success);
                let cmd = if self.success && self.plan.fix == Fix::Correct {
                    self.plan.target.clone()
                } else if self.plan.command.is_empty() {
                    format!("{}  [input hidden]", self.facts.verb)
                } else {
                    self.plan.command.clone()
                };
                let accent = if self.success { GREEN } else { RED };
                fb.fill_rect(x, y + 111, 3, 44, accent);
                fb.set_text_face(TextFace::WatMono);
                fb.draw_mono_text_clipped(
                    x + 12,
                    y + 112,
                    width - 135,
                    &format!("$ {cmd}"),
                    INK,
                    true,
                );
                let diagnostic = if self.success {
                    "Completed with exit 0"
                } else {
                    self.facts.diagnostic
                };
                fb.draw_mono_text_clipped(x + 12, y + 135, width - 135, diagnostic, accent, false);
                fb.set_text_face(TextFace::Wat);
                let why = self.outcome.unwrap_or(&self.card.why);
                note(fb, x, y + 177, width - 126, why, INK);
                let prev = self.guide.as_ref().is_some_and(|g| match self.plan.fix {
                    Fix::Create => g.0[0] > 0,
                    Fix::Retry => g.0[1] > 0,
                    Fix::Correct => g.0[2] > 0,
                    Fix::Explain => false,
                });
                let caption = if self.waiting {
                    "Drawing the card…"
                } else if prev {
                    "Your turn next time"
                } else {
                    "Field tip"
                };
                fb.draw_text_clipped(x, y + 247, width, caption, PEN, true);
                let practice = if prev && !self.waiting {
                    match self.plan.fix {
                        Fix::Create => Some(format!(
                            "Try it by hand next time: mkdir {} then {}",
                            self.plan.target, self.plan.command
                        )),
                        Fix::Correct => Some(format!(
                            "Remember the spelling: {}. Type help to list the built-ins.",
                            self.plan.target
                        )),
                        _ => None,
                    }
                } else {
                    None
                };
                note(
                    fb,
                    x,
                    y + 269,
                    width,
                    practice.as_deref().unwrap_or(&self.card.tip),
                    INK,
                );
                if self.success || self.outcome.is_some() || self.plan.fix == Fix::Explain {
                    button(
                        fb,
                        c,
                        24,
                        146,
                        "Terminal",
                        "wat-close",
                        Some(Action::Close),
                        true,
                    );
                } else {
                    button(
                        fb,
                        c,
                        24,
                        146,
                        "Review fix",
                        "wat-review",
                        self.ready().then_some(Action::Review),
                        true,
                    );
                }
                button(
                    fb,
                    c,
                    182,
                    150,
                    "Field guide",
                    "wat-guide",
                    Some(Action::Guide),
                    false,
                );
                button(
                    fb,
                    c,
                    344,
                    174,
                    if self.requested {
                        "What was sent"
                    } else {
                        "What is sent"
                    },
                    "wat-sent",
                    Some(Action::Sent),
                    false,
                );
                return;
            }
            Page::Review => {
                heading(
                    fb,
                    match self.plan.fix {
                        Fix::Create => "Create this folder?",
                        Fix::Correct => "Use this built-in?",
                        _ => "Retry this command?",
                    },
                );
                let create = self.plan.fix == Fix::Create;
                fb.draw_text(
                    x,
                    y + 114,
                    if create {
                        "1   Create one private directory (0700)"
                    } else {
                        "Original command"
                    },
                    INK,
                    true,
                );
                let first = if create {
                    &self.plan.target
                } else {
                    &self.plan.command
                };
                fb.fill_rect(x, y + 139, 296, 23, 0xfff1b8);
                fb.set_text_face(TextFace::WatMono);
                fb.draw_mono_text_clipped(x + 4, y + 143, width - 10, first, INK, true);
                fb.set_text_face(TextFace::Wat);
                fb.draw_text(
                    x,
                    y + 184,
                    match self.plan.fix {
                        Fix::Create => "2   Retry the exact command in Terminal",
                        Fix::Correct => "Run this instead",
                        _ => "Run once in the same shell",
                    },
                    INK,
                    true,
                );
                let cmd = if self.plan.fix == Fix::Correct {
                    &self.plan.target
                } else {
                    &self.plan.command
                };
                fb.set_text_face(TextFace::WatMono);
                fb.draw_mono_text_clipped(x, y + 210, width, &format!("$ {cmd}"), PEN, true);
                fb.set_text_face(TextFace::Wat);
                note(fb,x,y+251,width,"After it succeeds, Wat records only this repair type. No command text or folder names are kept.",MUTED);
                button(
                    fb,
                    c,
                    r.w - 236,
                    212,
                    "Approve and run",
                    "wat-approve",
                    Some(Action::Approve),
                    true,
                );
            }
            Page::Guide => {
                heading(fb, "Your field guide");
                if let Some(g) = &self.guide {
                    for (i, (title, tip)) in [
                        (
                            "Make a folder",
                            "mkdir creates one directory. cd switches into it.",
                        ),
                        ("Try again", "Check the spelling and permissions first."),
                        ("Correct a typo", "Use help to check a built-in name."),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let top = y + 117 + i as i32 * 62;
                        fb.draw_text(x, top, title, INK, true);
                        fb.draw_text(x, top + 21, tip, MUTED, false);
                        fb.set_text_face(TextFace::WatMono);
                        fb.draw_mono_text_clipped(
                            x + width - 108,
                            top,
                            108,
                            &format!("{} fixed", g.0[i]),
                            GREEN,
                            true,
                        );
                        fb.set_text_face(TextFace::Wat);
                    }
                } else {
                    fb.draw_text(x, y + 122, "The field guide is unavailable.", RED, true);
                }
            }
            Page::Sent => {
                heading(
                    fb,
                    if self.requested {
                        "What was sent"
                    } else {
                        "Kept on this machine"
                    },
                );
                fb.set_text_face(TextFace::WatMono);
                for (i, s) in self.facts.prompt(self.plan.fix).lines().enumerate() {
                    fb.draw_mono_text_clipped(x, y + 120 + i as i32 * 24, width, s, INK, false);
                }
                fb.set_text_face(TextFace::Wat);
                note(fb,x,y+245,width,"Only these facts can accompany the fixed Wat instructions. Command arguments, paths, raw output and shell history stay here.",MUTED);
            }
        }
        button(
            fb,
            c,
            24,
            146,
            if self.page == Page::Review {
                "Cancel"
            } else {
                "Back"
            },
            "wat-back",
            Some(Action::Back),
            false,
        );
    }
}
