//! Only the native controls built from a frozen proposal can accept it.
use alloc::{format, string::String, vec::Vec};
use openui_core::approval::{PayloadId, Pending};

use super::{HitKind, KeyEvent, KuiOs};

pub(super) const HEIGHT: i32 = 120;
pub(super) const MIN_WIDTH: i32 = 464;
pub(super) const MIN_HEIGHT: i32 = 248;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Back,
    Next,
    Approve,
    Discard,
}

#[derive(Clone, Copy, Debug)]
pub struct ReviewHit {
    pub id: PayloadId,
    pub page: usize,
    pub choice: Choice,
}

// Only the current reply can suppress Save or supply a replay receipt.
pub(super) enum Outcome {
    None,
    Discarded,
    Replay(String),
}

pub(super) fn replay_receipt(count: usize, reference: &str) -> String {
    let noun = if count == 1 { "change" } else { "changes" };
    format!("Already approved {count} {noun}, not re-applied ({reference})")
}

pub(super) struct Review {
    pub batch: Pending,
    pub pages: Vec<[String; 2]>,
    pub page: usize,
}

impl Review {
    pub fn new(batch: Pending) -> Self {
        let mut pages = Vec::new();
        for change in batch.changes() {
            // Keep control bytes and non-ASCII characters out of the bitmap
            // font. Never ellipsize the part of a path that distinguishes it.
            let mut text = String::new();
            for c in change.effect().chars() {
                if c.is_ascii_graphic() || c == ' ' {
                    text.push(c);
                } else {
                    text.extend(c.escape_default());
                }
            }
            let mut rest = text.as_str();
            while !rest.is_empty() {
                let mut lines = [String::new(), String::new()];
                for line in &mut lines {
                    let end = if rest.len() > 50 {
                        rest[..50]
                            .rfind(' ')
                            .filter(|&i| i > 20)
                            .map_or(50, |i| i + 1)
                    } else {
                        rest.len()
                    };
                    line.push_str(&rest[..end]);
                    rest = &rest[end..];
                }
                pages.push(lines);
            }
        }
        Self {
            batch,
            pages,
            page: 0,
        }
    }

    pub fn last_page(&self) -> bool {
        self.pages.len().checked_sub(1) == Some(self.page)
    }

    pub fn hit(&self, choice: Choice) -> HitKind {
        HitKind::Review(ReviewHit {
            id: self.batch.id(),
            page: self.page,
            choice,
        })
    }
}

impl KuiOs {
    pub(super) fn review_key(&mut self, key: KeyEvent) -> bool {
        let Some(id) = self.active_id() else {
            return false;
        };
        if !self
            .shell
            .windows
            .iter()
            .any(|w| w.id == id && w.review.is_some())
        {
            return false;
        }
        let choice = match key {
            KeyEvent::Escape => Choice::Discard,
            KeyEvent::Left => Choice::Back,
            KeyEvent::Right => Choice::Next,
            KeyEvent::Enter => Choice::Approve,
            _ => return false,
        };
        // Use the last painted control, even for shortcuts. A queued key
        // cannot approve a new window or skip an unseen review page.
        let hit = self
            .shell
            .control_hits
            .as_ref()
            .filter(|(window, _)| *window == id)
            .and_then(|(_, hits)| {
                hits.iter().find_map(|target| match target.kind {
                    HitKind::Review(hit) if hit.choice == choice => Some(hit),
                    _ => None,
                })
            });
        if let Some(hit) = hit {
            self.review_action(id, hit);
        }
        true
    }

    pub(super) fn review_action(&mut self, id: usize, hit: ReviewHit) {
        let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) else {
            return;
        };
        let Some(review) = win.review.as_mut() else {
            return;
        };
        if review.batch.id() != hit.id || review.page != hit.page {
            return;
        }
        self.shell.pressed = None;
        self.shell.control_focus = None;
        self.shell.control_hits = None;
        match hit.choice {
            Choice::Back => {
                review.page = review.page.saturating_sub(1);
                return;
            }
            Choice::Next => {
                if review.page.saturating_add(1) < review.pages.len() {
                    review.page += 1;
                }
                return;
            }
            Choice::Approve if !review.last_page() => return,
            _ => {}
        }
        let Some(review) = win.review.take() else {
            return;
        };
        win.fit_content = true;
        let count = review.batch.changes().len();
        let noun = if count == 1 { "change" } else { "changes" };
        let reference = review.batch.reference();
        let receipt = match hit.choice {
            Choice::Approve => {
                if let Some(changes) = self.state.approvals.approve(review.batch, hit.id) {
                    let mut applied = 0;
                    for change in changes {
                        if self.state.apply_mutation(change) {
                            applied += 1;
                        }
                    }
                    format!("Approved {count} {noun}, applied {applied}")
                } else {
                    // Another window approved this same batch while it was open.
                    let receipt = replay_receipt(count, &reference);
                    self.state.log(format!("[REVIEW] {receipt}"));
                    self.shell.hud_status = receipt;
                    return;
                }
            }
            _ => {
                win.outcome = Outcome::Discarded;
                format!("Discarded {count} {noun}")
            }
        };
        self.state.log(format!("[REVIEW] {receipt} ({reference})"));
        self.shell.hud_status = receipt;
    }
}
