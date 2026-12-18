//! Native modal. Only a local Run submission opens it. No OpenUI bindings,
//! command history, clipboard, event recorder or serial bridge receive input.
use super::*;
use crate::gfx::controls::{dialog_actions, ButtonRole, ControlState, ControlStyle};
use crate::home::{self, Provider};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Choose(Provider),
    Show,
    Save,
    Forget,
    Close,
}

pub(super) struct Popup {
    provider: Provider,
    input: Zeroizing<Vec<u8>>,
    excess: usize,
    reveal: bool,
    confirm: bool,
    status: &'static str,
    pressed: Option<Action>,
}

impl Popup {
    pub fn new() -> Self {
        let mut popup = Self {
            provider: Provider::Monid,
            input: Zeroizing::new(Vec::with_capacity(Provider::Nebius.limit())),
            excess: 0,
            reveal: false,
            confirm: false,
            status: "",
            pressed: None,
        };
        popup.select(Provider::Monid);
        popup
    }

    fn clear(&mut self) {
        self.input.zeroize();
        self.excess = 0;
        self.reveal = false;
        self.confirm = false;
        self.pressed = None;
        ps2::clear_boot_keys();
    }

    fn select(&mut self, provider: Provider) {
        self.clear();
        self.provider = provider;
        self.status = match home::with(|fs| {
            if fs.status() != "persistent" {
                return Err(-19);
            }
            Ok(fs.provider_key(provider)?.is_some())
        }) {
            Ok(true) => "Saved. Enter a replacement or choose Forget.",
            Ok(false) => "No saved key. Enter the key only.",
            Err(-19) => "A mounted, persistent /home is required.",
            Err(_) => "Unsafe key file. Check /home.",
        };
    }

    fn act(&mut self, action: Action) -> bool {
        match action {
            Action::Close => {
                self.clear();
                return true;
            }
            Action::Choose(p) => self.select(p),
            Action::Show => self.reveal = !self.reveal,
            Action::Forget if !self.confirm => {
                self.clear();
                self.confirm = true;
                self.status = "Choose Forget again to remove this key.";
            }
            Action::Save | Action::Forget => {
                let result = home::with(|fs| {
                    if action == Action::Forget {
                        fs.forget_provider(self.provider)
                    } else if self.excess != 0 {
                        Err(-22)
                    } else {
                        fs.save_provider(self.provider, &self.input)
                    }
                });
                self.clear();
                self.status = match result {
                    Ok(()) if action == Action::Forget => "Key removed from the current home.",
                    Ok(()) => "Key saved to private storage in /home.",
                    Err(-19) => "A mounted, persistent /home is required.",
                    Err(-2) => "There is no saved key to remove.",
                    Err(-22) => "Invalid key. Check length and remove spaces.",
                    Err(_) => "Could not update key. Check /home.",
                };
            }
        }
        false
    }

    pub fn key(&mut self, key: KeyEvent) -> bool {
        match key {
            KeyEvent::Escape => return self.act(Action::Close),
            KeyEvent::Tab | KeyEvent::Up | KeyEvent::Down => {
                self.select(if self.provider == Provider::Monid {
                    Provider::Nebius
                } else {
                    Provider::Monid
                });
            }
            KeyEvent::F2 => return self.act(Action::Show),
            KeyEvent::Delete => return self.act(Action::Forget),
            KeyEvent::Enter => return self.act(Action::Save),
            KeyEvent::Backspace if self.excess > 0 => self.excess -= 1,
            KeyEvent::Backspace => {
                if let Some(last) = self.input.last_mut() {
                    last.zeroize();
                }
                self.input.pop();
            }
            KeyEvent::Char(c) => {
                self.confirm = false;
                if self.input.len() < self.provider.limit() && c.is_ascii() && self.excess == 0 {
                    self.input.push(c as u8);
                    self.status = "Enter saves. Esc closes without saving.";
                } else {
                    self.excess = self.excess.saturating_add(1);
                    self.status = "Invalid or long key. Backspace to correct.";
                }
            }
            _ => {}
        }
        false
    }

    pub fn draw(
        &mut self,
        fb: &mut Framebuffer,
        chrome: ChromeStyle,
        m: MouseState,
        down: bool,
        up: bool,
        paired: bool,
    ) -> bool {
        let style = ControlStyle::new(chrome, Win95Palette::default());
        let p = style.palette;
        let w = 520.min(fb.width - 16);
        let h = 258;
        let x = (fb.width - w) / 2;
        let y = (fb.height - h) / 2;
        fb.fill_rect_alpha(0, 0, fb.width, fb.height, 0, 96);
        fb.fill_rect(x, y, w, h, p.face);
        fb.stroke_rect(x, y, w, h, p.dark_shadow);
        fb.fill_rect(x + 1, y + 1, w - 2, 30, p.title_active_l);
        fb.draw_text_clipped(x + 12, y + 8, w - 24, "API keys", p.title_text, true);
        let x = x + compact::DIALOG_PAD;
        let w = w - 2 * compact::DIALOG_PAD;
        let note = match self.provider {
            Provider::Monid => "Used by Weather, Help, Issues, Reddit and Terminal.",
            Provider::Nebius if paired => "Run uses the paired Gateway until you forget it.",
            Provider::Nebius => "Run sends prompts directly to Nebius over HTTPS.",
        };
        fb.draw_text_clipped(x, y + 80, w, note, p.text, false);
        let field = Rect::new(x, y + 105, w - 92, 32);
        style.field(
            fb,
            field,
            ControlState {
                focused: true,
                ..Default::default()
            },
        );
        // Never load the saved key into the field. Reveal is local and transient.
        let mut text = if self.reveal {
            core::str::from_utf8(&self.input).unwrap_or("")
        } else if self.input.is_empty() {
            ""
        } else {
            "************"
        };
        text = &text[text.len().saturating_sub(72)..];
        while !text.is_empty() && fb.text_width(text, false) > field.w - 16 {
            text = &text[1..];
        }
        fb.draw_text_clipped(x + 8, field.y + 8, field.w - 16, text, p.text, false);
        fb.draw_text_clipped(x, y + 149, w, self.status, p.text, true);
        fb.draw_text_clipped(
            x,
            y + 172,
            w,
            "Root only, unencrypted on disk. Tab switches keys.",
            p.text,
            false,
        );
        fb.draw_text_clipped(
            x,
            y + 192,
            w,
            "F2 shows input. Enter saves. Esc closes.",
            p.text,
            false,
        );
        let row = Rect::new(x, y + 218, w, compact::ACTION_HEIGHT);
        let [save, close] = dialog_actions(row);
        let mut chosen = None;
        for (r, label, action) in [
            (
                Rect::new(x, y + 41, w / 2 - 3, 30),
                "Monid",
                Action::Choose(Provider::Monid),
            ),
            (
                Rect::new(x + w / 2 + 3, y + 41, w - w / 2 - 3, 30),
                "Nebius Token Factory",
                Action::Choose(Provider::Nebius),
            ),
            (
                Rect::new(x + w - 84, field.y, 84, 32),
                if self.reveal { "Hide" } else { "Show" },
                Action::Show,
            ),
            (Rect::new(x, row.y, 100, row.h), "Forget", Action::Forget),
            (save, "Save", Action::Save),
            (close, "Close", Action::Close),
        ] {
            let over = r.contains(m.x, m.y);
            if down && over {
                self.pressed = Some(action);
            }
            let held = self.pressed == Some(action);
            if up && held && over {
                chosen = Some(action);
            }
            let role = if action == Action::Choose(self.provider) || action == Action::Save {
                ButtonRole::Primary
            } else if action == Action::Forget {
                ButtonRole::Destructive
            } else {
                ButtonRole::Normal
            };
            style.button(
                fb,
                r,
                label,
                role,
                ControlState {
                    hovered: over,
                    pressed: held && over,
                    focused: action == Action::Choose(self.provider),
                    disabled: false,
                },
            );
        }
        if up {
            self.pressed = None;
        }
        chosen.is_some_and(|a| self.act(a))
    }
}
