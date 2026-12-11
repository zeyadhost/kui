#![allow(dead_code)]

extern crate alloc;

#[path = "../kernel/src/gfx/mod.rs"]
mod gfx;

use gfx::controls::{
    compact, compact_tab_rects, dialog_actions, ControlInput, ControlState, ControlStyle,
};
use gfx::typography::TextFace;
use gfx::win95::{ChromeStyle, Win95Palette};
use gfx::{Framebuffer, Rect};

fn fb() -> Framebuffer {
    // These tests only inspect the back buffer. No framebuffer writes are presented.
    unsafe { Framebuffer::new(std::ptr::null_mut(), 256, 128, 256 * 4) }
}

fn pixel(fb: &Framebuffer, x: i32, y: i32) -> u32 {
    fb.back[(y * fb.width + x) as usize]
}

#[test]
fn narrow_tabs_have_shared_contiguous_hit_edges() {
    let labels = ["General", "Processes", "Network", "Hardware", "Widgets"];
    for width in 0..350 {
        let row = Rect::new(10, 12, width, 100);
        let tabs = compact_tab_rects(
            row,
            TextFace::Compact,
            labels.into_iter(),
            compact::TAB_LABEL_PAD,
            compact::TAB_MIN_WIDTH,
        );
        assert_eq!(tabs[0].x, row.x);
        for pair in tabs.windows(2) {
            let [left, right] = pair else { unreachable!() };
            assert_eq!(left.x + left.w, right.x);
            assert!(!left.contains(right.x, right.y));
        }
        assert!(tabs
            .iter()
            .all(|tab| tab.w >= 0 && tab.y == row.y && tab.h == compact::TAB_HEIGHT));
        let end = tabs.last().unwrap();
        assert!(end.x + end.w <= row.x + row.w);
    }
}

#[test]
fn only_the_selected_tab_opens_the_panel_seam() {
    let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
    let mut fb = fb();
    let left = Rect::new(5, 4, 68, compact::TAB_HEIGHT);
    let right = Rect::new(left.x + left.w, left.y, left.w, left.h);
    let seam = left.y + left.h;
    style.panel(&mut fb, Rect::new(left.x, seam, 180, 25));
    style.compact_tab(
        &mut fb,
        left,
        "",
        true,
        false,
        ControlState {
            hovered: true,
            focused: true,
            ..ControlState::default()
        },
        10,
    );
    style.compact_tab(&mut fb, right, "", false, true, ControlState::default(), 10);
    assert_eq!(pixel(&fb, left.x + 10, seam), style.palette.face);
    assert_eq!(pixel(&fb, right.x + 10, seam), style.palette.shadow);
    assert_eq!(
        pixel(&fb, right.x + right.w + 10, seam),
        style.palette.shadow
    );
}

#[test]
fn dialog_buttons_are_equal_and_fit_even_when_narrow() {
    for width in 0..250 {
        let row = Rect::new(23, 50, width, compact::ACTION_HEIGHT);
        let [primary, cancel] = dialog_actions(row);
        assert_eq!(primary.w, cancel.w);
        assert_eq!(primary.y, cancel.y);
        assert_eq!(primary.h, cancel.h);
        assert!(primary.x >= row.x && primary.x + primary.w <= cancel.x);
        assert_eq!(cancel.x + cancel.w, row.x + width);
    }
}

#[test]
fn disabled_and_clipped_controls_do_not_accept_pointer_state() {
    let mut fb = fb();
    let rect = Rect::new(10, 10, 72, 24);
    let input = ControlInput {
        pointer: Some((15, 20)),
        press: Some((15, 20)),
        down: true,
        focus: Some("run"),
    };
    let disabled = input.state(&fb, rect, "run", true);
    assert!(disabled.disabled);
    assert!(!disabled.pressed && !disabled.hovered && !disabled.focused);
    assert!(input.state(&fb, rect, "run", false).pressed);
    fb.set_clip(Some(Rect::new(30, 10, 60, 24)));
    assert!(!input.state(&fb, rect, "run", false).pressed);
}

#[test]
fn compact_atlas_fits_the_line_and_preserves_digit_alignment() {
    let mut fb = fb();
    let face = TextFace::Compact;
    fb.set_text_face(face);
    for bold in [false, true] {
        for ch in (b' '..=b'~')
            .map(char::from)
            .chain(['\u{2026}', '\u{10ffff}'])
        {
            fb.back.fill(0);
            fb.draw_text(10, 20, ch.encode_utf8(&mut [0; 4]), 0xffffff, bold);
            assert!(fb.back[..(20 * fb.width) as usize]
                .iter()
                .all(|pixel| *pixel == 0));
            let end = (20 + face.line_height()) * fb.width;
            assert!(fb.back[end as usize..].iter().all(|pixel| *pixel == 0));
            assert!(face.advance(ch, bold) > 0);
        }
        for ch in '0'..='9' {
            assert_eq!(face.advance(ch, bold), face.advance('0', bold));
        }
        assert_eq!(face.advance('\u{10ffff}', bold), face.advance('?', bold));
    }
}
