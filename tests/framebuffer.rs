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

#[test]
fn workbench_palette_and_metrics_follow_design_without_recolouring_classic_or_custom() {
    let base = Win95Palette::default();
    let p = ControlStyle::new(ChromeStyle::Compact, base).palette;
    let shell = ChromeStyle::Compact.palette(base);
    let spec = include_str!("../DESIGN.md").split("---").nth(1).unwrap();
    let client = include_str!("../userspace/files-window.h");
    for (token, value, c_name) in [
        ("desktop", shell.desktop, ""),
        ("chrome", shell.face, "CHROME"),
        ("surface", p.face, "SURFACE"),
        ("field", p.field_bg, "FIELD"),
        ("title", shell.title_active_l, ""),
        ("inactive_title", shell.title_inactive_l, ""),
        ("title_ink", shell.title_text, ""),
        ("ink", p.text, "TEXT"),
        ("muted", p.muted, "SECONDARY"),
        ("border", p.shadow, ""),
        ("divider", compact::DIVIDER, "RULE"),
        ("accent", p.accent, "ACCENT"),
        ("selection", compact::SELECTION, "SELECT"),
        ("hover", compact::HOVER, "HOVER"),
        ("press", compact::PRESS, "PRESS"),
        ("error", p.err, "ERROR_INK"),
        ("success", p.ok, ""),
        ("warning", p.warn, ""),
    ] {
        let line = format!("  {token}: \"#{value:06X}\"");
        assert!(spec.lines().any(|s| s == line), "{token}");
        if !c_name.is_empty() {
            assert!(
                client.contains(&format!("{c_name} = 0x{value:06x}")),
                "{token}"
            );
        }
    }
    for (token, value) in [
        ("unit", compact::UNIT),
        ("menu_width", compact::MENU_WIDTH),
        ("menu_row", compact::MENU_ROW),
        ("shortcut_pitch", compact::SHORTCUT_PITCH),
        ("title", compact::TITLE_HEIGHT),
        ("taskbar", compact::TASKBAR_HEIGHT),
        ("action", compact::ACTION_HEIGHT),
        ("gap", compact::ACTION_GAP),
        ("focus", compact::FOCUS),
        ("dialog", compact::DIALOG_PAD),
        ("line", TextFace::Compact.line_height()),
    ] {
        let line = format!("  {token}: {value}");
        assert!(spec.lines().any(|s| s == line), "{token}");
    }
    assert_eq!(shell.accent, p.accent);
    assert_eq!(shell.text, p.text);
    assert_eq!(shell.face, p.light);
    assert_eq!(ChromeStyle::Classic.palette(base), base);
    assert_eq!(ControlStyle::new(ChromeStyle::Classic, base).palette, base);
    let custom = Win95Palette::from_theme(0x102030, 0x283646, 0x6FEF71, 0xFFFFFF);
    assert_eq!(ChromeStyle::Compact.palette(custom), custom);
    let custom_controls = ControlStyle::new(ChromeStyle::Compact, custom);
    assert_eq!(custom_controls.palette, custom);
    assert_ne!(custom_controls.selection(), compact::SELECTION);
}

#[test]
fn focus_and_selection_are_independent_and_buttons_show_input_precedence() {
    use gfx::controls::ButtonRole::*;
    let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
    let mut fb = fb();
    let p = style.palette;
    let r = Rect::new(4, 4, 100, 28);
    let normal = ControlState::default();
    let hover = ControlState {
        hovered: true,
        ..normal
    };
    let press = ControlState {
        pressed: true,
        ..hover
    };
    let focus = ControlState {
        focused: true,
        ..normal
    };
    let disabled = ControlState {
        disabled: true,
        focused: true,
        ..press
    };
    for (state, selected, fill) in [
        (normal, false, p.field_bg),
        (focus, false, p.field_bg),
        (hover, false, compact::HOVER),
        (press, false, compact::PRESS),
        (normal, true, compact::SELECTION),
        (focus, true, compact::SELECTION),
        (hover, true, compact::SELECTION),
        (press, true, compact::PRESS),
        (disabled, false, p.field_bg),
    ] {
        style.row(&mut fb, r, p.field_bg, selected, state);
        let edge = if state.focused && !state.disabled {
            p.accent
        } else {
            fill
        };
        for x in [4, 5, 102, 103] {
            assert_eq!(pixel(&fb, x, 15), edge);
        }
        for x in [6, 40, 101] {
            assert_eq!(pixel(&fb, x, 15), fill);
        }
    }
    for role in [Normal, Primary, Destructive] {
        let mut paint = |state| {
            style.button(&mut fb, r, "", role, state);
            fb.back.clone()
        };
        let rest = paint(normal);
        let over = paint(hover);
        let down = paint(press);
        assert_ne!(rest, over);
        assert_ne!(rest, down);
        assert_ne!(over, down);
        assert_ne!(rest, paint(focus));
        assert_eq!(
            paint(disabled),
            paint(ControlState {
                disabled: true,
                ..normal
            })
        );
    }
}

#[test]
fn title_hits_resize_corner_and_run_actions_fit_the_frame() {
    use gfx::win95::{
        draw_resize_grip, draw_window_frame, CaptionButton, CaptionInput, IconKind, WindowFooter,
    };
    let mut fb = unsafe { Framebuffer::new(std::ptr::null_mut(), 648, 260, 648 * 4) };
    let base = Win95Palette::default();
    let style = ChromeStyle::Compact;
    let p = style.palette(base);
    for face in [TextFace::Bitmap, TextFace::Compact] {
        fb.set_text_face(face);
        for (active, maximized) in [(true, false), (false, false), (true, true)] {
            let frame = draw_window_frame(
                &mut fb,
                Rect::new(4, 4, 320, compact::RUN_MIN_HEIGHT),
                "Run",
                IconKind::RunPrompt,
                active,
                maximized,
                false,
                WindowFooter::ResizeOnly,
                style,
                &base,
                CaptionInput {
                    pointer: None,
                    press: None,
                    button_down: false,
                },
            );
            assert_eq!(pixel(&fb, 4, 4), p.dark_shadow);
            assert_eq!(
                pixel(&fb, 120, 6),
                if active {
                    p.title_active_l
                } else {
                    p.title_inactive_l
                }
            );
            assert_eq!(frame.titlebar.h, compact::TITLE_HEIGHT);
            for (rect, button) in [
                (frame.btn_min, CaptionButton::Minimize),
                (frame.btn_max, CaptionButton::Maximize),
                (frame.btn_close, CaptionButton::Close),
            ] {
                assert_eq!(rect.w, compact::TITLE_HEIGHT);
                assert!(frame.caption_at(rect.x, rect.y) == Some(button));
                assert!(frame.caption_at(rect.x + rect.w, rect.y) != Some(button));
            }
            assert_eq!(frame.resize_grip.is_some(), !maximized);
            if let Some(r) = frame.resize_grip {
                draw_resize_grip(&mut fb, r, style, &p);
                assert_eq!(pixel(&fb, r.x + r.w - 3, r.y + r.h - 6), p.muted);
            }
            // Header, input, full feedback line and bottom actions must all fit.
            assert!(frame.body.h >= 48 + 2 * compact::ACTION_HEIGHT + 4 + face.line_height());
        }
    }
}

#[test]
fn task_indicator_survives_press_and_hover_has_no_box() {
    let mut fb = fb();
    let style = ChromeStyle::Compact;
    let p = style.palette(Win95Palette::default());
    let r = Rect::new(4, 8, 100, 28);
    for (selected, over, held, fill) in [
        (false, false, false, p.face),
        (false, true, false, compact::HOVER),
        (true, true, false, compact::SELECTION),
        (true, false, true, compact::PRESS),
    ] {
        style.draw_task_button(&mut fb, r, &p, selected, over, held);
        assert_eq!(pixel(&fb, 4, 8), fill);
        assert_eq!(pixel(&fb, 60, 33), fill);
        for y in [34, 35] {
            assert_eq!(pixel(&fb, 60, y), if selected { p.accent } else { fill });
        }
    }
}

#[test]
fn generated_tables_reserve_a_full_continuation_line_without_overflow() {
    for total in 0..50 {
        for height in 0..240 {
            let (shown, more) = compact::table_rows(total, height, 20);
            assert!(shown <= total.min(5));
            let lines = shown + usize::from(more);
            if lines > 0 {
                assert!(
                    compact::TABLE_ROWS_Y + lines as i32 * 20 + compact::TABLE_BOTTOM_PAD <= height
                );
                assert_eq!(more, shown < total);
            }
        }
    }
    assert_eq!(compact::table_rows(5, 128, 20), (5, false));
    assert_eq!(compact::table_rows(6, 148, 20), (5, true));
    assert_eq!(compact::table_rows(7, 128, 20), (4, true));
}

#[test]
fn default_windows_clear_each_other_and_the_taskbar_at_600p_and_above() {
    for height in 600..=1200 {
        let work = height - compact::TASKBAR_HEIGHT;
        let (system, run) = compact::initial_windows(work, 600, 426, 370);
        assert!(system.y >= 0 && system.h >= 370);
        assert!(system.y + system.h + compact::ACTION_GAP <= run.y);
        assert!(run.y + run.h <= work);
        assert_eq!((system.x, system.w), (run.x, run.w));
    }
}

#[test]
fn clipped_labels_reserve_the_suffix_and_restore_the_parent_clip() {
    for (face, suffix) in [(TextFace::Compact, "…"), (TextFace::Bitmap, "..")] {
        for bold in [false, true] {
            let mut actual = fb();
            let mut expected = fb();
            let visible = format!("Wi{suffix}");
            let width = face.measure(&visible, bold);
            let parent = Rect::new(3, 5, 160, 42);
            for canvas in [&mut actual, &mut expected] {
                canvas.set_text_face(face);
                canvas.set_clip(Some(parent));
                canvas.back.fill(0xEDF3F2);
            }
            actual.draw_text_clipped(8, 8, width, "Width exceeds the field", 0x172F33, bold);
            expected.draw_text(8, 8, &visible, 0x172F33, bold);
            assert_eq!(actual.clip(), Some(parent));
            assert!(actual.back == expected.back, "{face:?}, bold={bold}");
            let before = actual.back.clone();
            actual.draw_text_clipped(8, 26, 1, "too narrow", 0x172F33, bold);
            assert!(actual.back == before);
        }
    }
}
