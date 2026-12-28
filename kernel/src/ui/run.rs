//! Run owns its layout and hit targets. Only the command source and dispatcher
//! differ between a connected desktop and an offline one.
use super::{
    native_controls::NativeControls,
    renderer::HitKind,
    text_edit::{paint_field, TextEdit},
};
use crate::gfx::{
    controls::{compact, dialog_actions, ButtonRole},
    icons::{self, draw_icon_32, IconKind},
    Framebuffer, Rect,
};

#[derive(Clone, Copy)]
pub enum Feedback<E> {
    Waiting(&'static str),
    Error(E),
}

pub struct Prompt<'a, E> {
    pub text: &'a str,
    pub edit: &'a TextEdit,
    pub focused: bool,
    pub menu_open: bool,
    pub feedback: Option<&'a Feedback<E>>,
    pub now_ms: u64,
    pub demos: &'a [(&'a str, &'a str, IconKind); 4],
    pub icon_ink: u32,
}

impl<E: AsRef<str>> Prompt<'_, E> {
    pub fn draw(
        &self,
        fb: &mut Framebuffer,
        r: Rect,
        controls: &mut NativeControls<'_>,
    ) -> [Rect; 4] {
        let style = controls.style;
        let p = style.palette;
        let pad = if style.is_compact() {
            compact::DIALOG_PAD
        } else {
            10
        };
        let x0 = r.x + pad;
        let w = r.w - pad * 2;
        let mut y = r.y + 8;
        if style.is_compact() {
            icons::symbol_32(fb, x0 + 2, r.y + 16, IconKind::RunPrompt, self.icon_ink);
            fb.draw_text_clipped(
                x0 + 48,
                r.y + 13,
                w - 48,
                "What should kui build or change?",
                p.text,
                true,
            );
            if self.feedback.is_none() {
                fb.draw_text_clipped(
                    x0 + 48,
                    r.y + 34,
                    w - 48,
                    "Describe a tool or enter a command.",
                    p.muted,
                    false,
                );
            }
        } else {
            draw_icon_32(fb, x0, y, IconKind::RunPrompt);
            fb.draw_text_clipped(
                x0 + 42,
                y + 8,
                w - 42,
                "Type what you want kui to build or change.",
                p.text,
                false,
            );
        }
        y += 40;

        let input = if style.is_compact() {
            Rect::new(x0, r.y + 60, w, 26)
        } else {
            fb.draw_text(x0, y + 5, "Open:", p.text, false);
            Rect::new(x0 + 48, y, w - 48, 25)
        };
        let mut state = controls.input.state(fb, input, "@input", false);
        let editing = self.focused && (!style.is_compact() || !self.menu_open);
        state.focused |= editing;
        style.field(fb, input, state);
        let placeholder = self.text.is_empty() && !editing;
        let shown = if placeholder {
            if style.is_compact() {
                ""
            } else {
                "e.g. a synth, a plasma shader, a clock"
            }
        } else {
            self.text
        };
        let caret_on = self.now_ms / 400 % 2 == 0;
        let view = paint_field(
            fb,
            input,
            shown,
            if placeholder { p.muted } else { p.text },
            style.edit_colors(),
            editing.then_some(self.edit),
            caret_on,
        );
        controls.add(fb, input, "@input", HitKind::RunInput(view));
        let [submit, cancel] = if style.is_compact() {
            if let Some(feedback) = self.feedback {
                let ty = r.y + 34;
                let (icon, ink, feedback) = match feedback {
                    Feedback::Waiting(text) => (IconKind::Info, p.text, *text),
                    Feedback::Error(text) => (IconKind::Error, p.err, text.as_ref()),
                };
                icons::symbol_16(fb, x0 + 48, ty, icon, ink);
                fb.draw_text_clipped(x0 + 68, ty, w - 68, feedback, ink, false);
            }
            let y = r.y + r.h - compact::ACTION_HEIGHT - 14;
            dialog_actions(Rect::new(x0, y, w, compact::ACTION_HEIGHT))
        } else {
            let cancel = Rect::new(x0 + w - 72, y + 35, 72, 24);
            [Rect::new(cancel.x - 78, cancel.y, 72, 24), cancel]
        };

        let quick_w = (submit.x - x0 - 12).max(0);
        let gap = if style.is_compact() { 4 } else { 5 };
        let each = ((quick_w - gap * 3) / 4).min(if style.is_compact() { 83 } else { i32::MAX });
        let demos = self.demos;
        let mut buttons = [Rect::new(0, 0, 0, 0); 4];
        let quick_fit = if style.is_compact() {
            demos
                .iter()
                .all(|(label, _, _)| fb.text_width(label, false) + 12 <= each)
        } else {
            each >= 48
        };
        if quick_fit {
            for (i, (label, _, _)) in demos.iter().enumerate() {
                let rect = Rect::new(x0 + i as i32 * (each + gap), submit.y, each, submit.h);
                buttons[i] = rect;
                controls.button(
                    fb,
                    rect,
                    label,
                    label,
                    ButtonRole::Normal,
                    Some(HitKind::RunExample(i)),
                );
            }
        }
        let can_submit = !style.is_compact() || !self.text.trim().is_empty();
        controls.button(
            fb,
            submit,
            if style.is_compact() { "Run" } else { "OK" },
            "submit",
            ButtonRole::Primary,
            can_submit.then_some(HitKind::RunSubmit),
        );
        controls.button(
            fb,
            cancel,
            "Cancel",
            "cancel",
            ButtonRole::Normal,
            Some(HitKind::Close),
        );
        buttons
    }
}
