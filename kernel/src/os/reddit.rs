//! User-initiated searches only. Results are private display text, never
//! commands, OpenUI source, model context or a serial transcript.
use super::{desktop::NativeControls, *};
use crate::gfx::controls::{ButtonRole, ControlState};
use crate::task::{self, sched::JobOutput};
use crate::ui::text_edit::paint_field;

struct Post {
    title: String,
    community: String,
    author: String,
    score: i32,
}

#[derive(Default)]
pub(super) struct Search {
    query: String,
    edit: TextEdit,
    submitted: String,
    job: Option<(u32, u64)>,
    status: String,
    posts: Vec<Post>,
    first: usize,
    visible: usize,
}

impl Search {
    fn ready(&self) -> bool {
        self.job.is_none() && !self.query.trim().is_empty() && self.query.trim() != self.submitted
    }

    pub(super) fn submit(&mut self) {
        // A held Enter or double click must not buy a second search.
        if !self.ready() {
            return;
        }
        self.first = 0;
        self.posts.clear();
        self.submitted = self.query.trim().into();
        if let Some(pid) = task::sched::monid_job("--reddit", self.submitted.as_bytes()) {
            self.job = Some((pid, pic_pit::uptime_ms() + 45_000));
            self.status = "Checking the fixed price and searching Reddit...".into();
        } else {
            self.status = "Could not start /bin/monid.".into();
        }
    }

    // Keep ownership until reaped, even if the user closes the window.
    pub(super) fn poll(&mut self) {
        let Some((pid, deadline)) = self.job else {
            return;
        };
        if let Some(result) = task::take_job(pid) {
            self.job = None;
            if deadline == 0 {
                self.status = "Timed out. Check Monid runs before trying again.".into();
            } else if result.status != 0 {
                self.status = core::str::from_utf8(&result.err)
                    .ok()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Search failed. Check Monid runs.")
                    .replace('\n', " ");
            } else if let Some((posts, status)) = results(&result) {
                self.posts = posts;
                self.status = status;
            } else {
                self.status = "Invalid search response. Check Monid runs.".into();
            }
        } else if deadline != 0 && pic_pit::uptime_ms() >= deadline {
            task::kill_user(pid);
            self.job = Some((pid, 0));
        }
    }

    pub(super) fn page(&mut self, next: bool) {
        if !next {
            self.first = self.first.saturating_sub(self.visible);
        } else if self.first + self.visible < self.posts.len() {
            self.first += self.visible;
        }
    }

    pub(super) fn click(&mut self, view: FieldView, x: i32) {
        self.edit.click(&self.query, view, x);
    }

    pub(super) fn key(&mut self, key: KeyEvent) -> bool {
        match key {
            KeyEvent::Enter => self.submit(),
            KeyEvent::PageDown | KeyEvent::Down => self.page(true),
            KeyEvent::PageUp | KeyEvent::Up => self.page(false),
            KeyEvent::Char(c) if !(' '..='~').contains(&c) => (),
            _ if self.job.is_none() => {
                let changed = self.edit.key(&mut self.query, key, 96);
                if self.submitted != self.query.trim() && changed {
                    self.posts.clear();
                    self.first = 0;
                    self.status.clear();
                    self.submitted.clear();
                }
                return changed;
            }
            _ => {
                return matches!(
                    key,
                    KeyEvent::Char(_) | KeyEvent::Backspace | KeyEvent::Delete
                )
            }
        }
        true
    }

    pub(super) fn draw(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        c: &mut NativeControls,
        active: bool,
    ) {
        let p = c.style.palette;
        let pad = compact::DIALOG_PAD;
        let (x, y, w) = (body.x + pad, body.y + pad, body.w - pad * 2);
        let bottom = body.y + body.h - pad;
        let editing = active && self.job.is_none();
        let field = Rect::new(x, y, w - 190, 34);
        c.style.field(
            fb,
            field,
            ControlState {
                focused: editing,
                ..Default::default()
            },
        );
        let view = paint_field(
            fb,
            field,
            &self.query,
            p.text,
            c.style.edit_colors(),
            editing.then_some(&self.edit),
            pic_pit::uptime_ms() / 400 % 2 == 0,
        );
        c.add(fb, field, "reddit-input", HitKind::RedditInput(view));
        c.button(
            fb,
            Rect::new(x + w - 182, y, 182, 34),
            "Search  $0.001880",
            "reddit-search",
            ButtonRole::Primary,
            self.ready().then_some(HitKind::RedditSearch),
        );
        let note = if self.status.is_empty() {
            "Search public posts by relevance. Enter submits one paid search."
        } else {
            &self.status
        };
        fb.draw_text_clipped(x, y + 46, w, note, p.text, false);
        let top = y + 74;
        let end = bottom - 42;
        if c.style.is_compact() {
            c.style.well(fb,Rect::new(x,top,w,(end-top).max(0)),p.field_bg);
        } else {
            fb.fill_rect(x, top, w, (end - top).max(0), p.field_bg);
            fb.stroke_rect(x, top, w, (end - top).max(0), p.shadow);
        }
        self.visible = ((end - top - 2) / 60).max(1) as usize;
        let last = (self.first + self.visible).min(self.posts.len());
        if self.posts.is_empty() {
            let (title, hint) = if self.job.is_some() {
                ("Waiting for Monid", "No automatic retries.")
            } else if self.status.is_empty() {
                (
                    "Find a discussion",
                    "Enter a topic above to compare posts across communities.",
                )
            } else {
                ("No posts to display", "Edit your search to try again.")
            };
            fb.draw_text_clipped(x + 20, top + 22, w - 40, title, c.style.bright(), true);
            fb.draw_text_clipped(x + 20, top + 48, w - 40, hint, p.muted, false);
        } else {
            let row = (end - top - 2) / self.visible as i32;
            for (i, post) in self.posts[self.first..last].iter().enumerate() {
                let ty = top + 1 + i as i32 * row;
                if i != 0 {
                    c.style.rule(fb, x + 12, ty, w - 24);
                }
                let score = post.score.to_string();
                let sw = fb.text_width(&score, true);
                fb.draw_text_clipped(
                    x + 12 + (62 - sw).max(0) / 2,
                    ty + 11,
                    66,
                    &score,
                    c.style.bright(),
                    true,
                );
                fb.draw_text_clipped(x + 20, ty + 32, 58, "score", p.muted, false);
                fb.draw_text_clipped(x + 88, ty + 11, w - 104, &post.title, p.text, true);
                let meta = format!("r/{}    by u/{}", post.community, post.author);
                fb.draw_text_clipped(x + 88, ty + 32, w - 104, &meta, p.muted, false);
            }
        }
        let label = if self.posts.is_empty() {
            "ScrapeCreators  /  Reddit".into()
        } else {
            format!(
                "{}-{} of {} posts   |   PgUp / PgDn",
                self.first + 1,
                last,
                self.posts.len()
            )
        };
        fb.draw_text_clipped(x, bottom - 22, w - 208, &label, p.muted, false);
        for (next, dx, label, enabled) in [
            (false, 202, "Previous", self.first > 0),
            (true, 96, "Next", last < self.posts.len()),
        ] {
            c.button(
                fb,
                Rect::new(x + w - dx, bottom - 30, 96, 30),
                label,
                label,
                ButtonRole::Normal,
                enabled.then_some(HitKind::RedditPage(next)),
            );
        }
    }
}

fn results(result: &JobOutput) -> Option<(Vec<Post>, String)> {
    let mut lines = core::str::from_utf8(&result.out).ok()?.lines();
    let mut header = lines.next()?.split_whitespace();
    let label = match header.next()? {
        "1" => "Charged",
        "0" => "Listed",
        _ => return None,
    };
    let cost = header.next()?.parse::<u32>().ok()?;
    let bytes = header.next()?.parse::<usize>().ok()?;
    let mut posts = Vec::new();
    for line in lines {
        let mut fields = line.split('\t');
        posts.push(Post {
            score: fields.next()?.parse().ok()?,
            community: fields.next()?.into(),
            author: fields.next()?.into(),
            title: fields.next()?.into(),
        });
        if fields.next().is_some() || posts.len() > 25 {
            return None;
        }
    }
    Some((
        posts,
        format!("{label} $0.{cost:06}   |   HTTP 200   |   {bytes} bytes   |   By relevance"),
    ))
}
