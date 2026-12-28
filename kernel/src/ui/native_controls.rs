//! Shared native control painter and hit-target collector.
//!
//! Used by both the x86_64 desktop shell and the Xbox 360 Xenon desktop shell so
//! buttons, focus, hover, pressed states, and hit rectangles stay identical.

use alloc::vec::Vec;

use crate::gfx::controls::{ButtonRole, ControlInput, ControlStyle};
use crate::gfx::{Framebuffer, Rect};

use super::renderer::{HitKind, HitTarget};

pub struct NativeControls<'a> {
    pub style: ControlStyle,
    pub input: ControlInput<'a>,
    pub hits: Vec<HitTarget>,
}

impl NativeControls<'_> {
    pub fn add(&mut self, fb: &Framebuffer, rect: Rect, key: &str, kind: HitKind) {
        let visible = fb.clip().map_or(Some(rect), |clip| rect.intersect(clip));
        if let Some(rect) = visible {
            self.hits.push(HitTarget {
                key: alloc::string::String::from(key),
                rect,
                kind,
            });
        }
    }

    pub fn button(
        &mut self,
        fb: &mut Framebuffer,
        rect: Rect,
        label: &str,
        key: &str,
        role: ButtonRole,
        action: Option<HitKind>,
    ) {
        let state = self.input.state(fb, rect, key, action.is_none());
        self.style.button(fb, rect, label, role, state);
        if let Some(action) = action {
            self.add(fb, rect, key, action);
        }
    }
}
