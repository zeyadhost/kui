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
fn compact_tab_sides_join_both_page_edges_without_notches() {
    let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
    let p = style.palette;
    let mut page = fb();
    let mut fb = fb();
    fb.set_text_face(TextFace::Compact);
    let labels = ["General", "Network", "Clock"];
    // A squeezed row reaches the right page border. A wider page leaves
    // a stretch of uncovered top border after the last tab.
    for width in [173, 240] {
        let row = Rect::new(5, 4, width, compact::TAB_HEIGHT);
        let tabs = compact_tab_rects(
            row,
            TextFace::Compact,
            labels.into_iter(),
            compact::TAB_LABEL_PAD,
            compact::TAB_MIN_WIDTH,
        );
        let seam = row.y + compact::TAB_PAGE_EXTRA;
        let panel = Rect::new(row.x, seam, row.w, 40);
        style.panel(&mut page, panel);
        for (active, tab) in tabs.iter().enumerate() {
            for state in [
                ControlState::default(),
                ControlState {
                    hovered: true,
                    ..Default::default()
                },
                ControlState {
                    pressed: true,
                    focused: true,
                    ..Default::default()
                },
                ControlState {
                    disabled: true,
                    ..Default::default()
                },
            ] {
                style.panel(&mut fb, panel);
                for i in (0..tabs.len()).filter(|&i| i != active).chain([active]) {
                    style.compact_tab(
                        &mut fb,
                        tabs[i],
                        labels[i],
                        i == active,
                        i + 1 == tabs.len(),
                        state,
                        compact::TAB_LABEL_PAD,
                    );
                }
                let right = tab.x + tab.w;
                for y in seam - 1..=seam + 1 {
                    for (x, expected) in [
                        (tab.x, p.highlight),
                        (tab.x + 1, p.light),
                        (right - 2, p.shadow),
                        (right - 1, p.dark_shadow),
                    ] {
                        assert_eq!(
                            pixel(&fb, x, y),
                            expected,
                            "side of tab {active} at {x},{y}"
                        );
                    }
                }
                for y in seam..=seam + 1 {
                    for x in row.x..row.x + row.w {
                        if !(tab.x..right).contains(&x) {
                            assert_eq!(
                                pixel(&fb, x, y),
                                pixel(&page, x, y),
                                "page outside tab {active} at {x},{y}"
                            );
                        } else if (tab.x + 2..right - 2).contains(&x) {
                            assert_eq!(pixel(&fb, x, y), p.face);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn only_the_selected_tab_opens_the_panel_seam() {
    let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
    let mut fb = fb();
    let left = Rect::new(5, 4, 68, compact::TAB_HEIGHT);
    let right = Rect::new(left.x + left.w, left.y, left.w, left.h);
    let seam = left.y + 22;
    style.panel(&mut fb, Rect::new(left.x, seam, 180, 25));
    style.compact_tab(&mut fb, right, "", false, true, ControlState::default(), 10);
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
    let p = style.palette;
    for y in seam - 1..=seam + 2 {
        for x in left.x + 2..left.x + left.w - 2 {
            assert_eq!(pixel(&fb, x, y), p.face);
        }
    }
    for (dy, border) in [(0, p.highlight), (1, p.light), (2, p.face)] {
        assert_eq!(pixel(&fb, right.x + 10, seam + dy), border);
        assert_eq!(pixel(&fb, right.x + right.w + 10, seam + dy), border);
    }
    assert_eq!(pixel(&fb, left.x + 1, seam - 1), p.light);
    assert_eq!(pixel(&fb, left.x + left.w - 2, seam), p.shadow);
}

#[test]
fn dialog_buttons_are_equal_and_fit_even_when_narrow() {
    for width in std::iter::once(184).chain(0..250) {
        let row = Rect::new(23, 50, width, compact::ACTION_HEIGHT);
        let [primary, cancel] = dialog_actions(row);
        assert_eq!(primary.w, cancel.w);
        assert_eq!(primary.y, cancel.y);
        assert_eq!((primary.h, cancel.h), (24, 24));
        assert_eq!(primary.w, ((width - 8).max(0) / 2).min(88));
        assert_eq!(
            cancel.x - (primary.x + primary.w),
            width.min(8),
            "row width {width}"
        );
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
        for ch in (b' '..=b'~').map(char::from).chain([
            '°',
            '·',
            '×',
            '–',
            '—',
            '‘',
            '’',
            '“',
            '”',
            '•',
            '…',
            '−',
            '\u{10ffff}',
        ]) {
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
    let style = ControlStyle::new(ChromeStyle::Compact, base);
    let p = style.palette;
    let shell = ChromeStyle::Compact.palette(base);
    let spec = include_str!("../DESIGN.md").split("---").nth(1).unwrap();
    let client = include_str!("../userspace/compact-ui.h");
    for (token, value, c_name) in [
        ("desktop", shell.desktop, ""),
        ("face", p.face, "FACE"),
        ("field", p.field_bg, "FIELD"),
        ("inactive_title", shell.title_inactive_l, ""),
        ("ink", p.text, "TEXT"),
        ("secondary", p.muted, "SECONDARY"),
        ("disabled", style.disabled(), "DISABLED"),
        ("edge", p.dark_shadow, "EDGE"),
        ("shadow", p.shadow, "SHADOW"),
        ("light", p.light, "LIGHT"),
        ("highlight", p.highlight, "HIGHLIGHT"),
        ("accent", p.accent, "ACCENT"),
        ("bright", style.bright(), "BRIGHT"),
        ("hover", style.hover(), "HOVER"),
        ("press", style.press(), "PRESS"),
        ("checked", style.checked(), "CHECKED"),
        ("plot", style.plot(), ""),
        ("grid", style.grid(), ""),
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
    assert_eq!(shell, p);
    assert_eq!((p.title_active_l, p.title_active_r), (p.accent, p.accent));
    assert_eq!(p.title_inactive_l, p.title_inactive_r);
    assert_eq!((p.title_text, p.title_inactive_text), (p.text, p.muted));
    assert_eq!((p.err, p.warn, p.ok), (p.text, p.text, style.bright()));
    assert_eq!(style.selection(), compact::ACCENT);
    assert_eq!(p.shadow, compact::DIVIDER);
    assert_eq!(ChromeStyle::Classic.palette(base), base);
    assert_eq!(ControlStyle::new(ChromeStyle::Classic, base).palette, base);
}

#[test]
fn compact_custom_palette_blends_and_contrast_use_the_supplied_colours() {
    let custom = Win95Palette::from_theme(0x102030, 0x283646, 0x6FEF71, 0xFFFFFF);
    assert_eq!(ChromeStyle::Compact.palette(custom), custom);
    let custom_controls = ControlStyle::new(ChromeStyle::Compact, custom);
    assert_eq!(custom_controls.palette, custom);
    assert_ne!(custom_controls.selection(), compact::SELECTION);
    assert_eq!(custom_controls.bright(), custom.accent);
    assert_eq!(custom_controls.hover(), 0x314C4B);
    assert_eq!(custom_controls.press(), 0x396250);
    assert_eq!(custom_controls.checked(), 0x427955);
    assert_eq!(custom_controls.disabled(), 0x848C96);
    assert_eq!(custom_controls.plot(), custom.field_bg);
    assert_eq!(custom_controls.grid(), custom.shadow);
    assert_eq!(custom_controls.legible(0x888888, 0x777777), 0);
    assert_eq!(custom_controls.legible(0x222222, 0x111111), 0xffffff);
    assert_eq!(custom_controls.legible(0xdddddd, 0x111111), 0xdddddd);
}

#[test]
fn focus_and_selection_are_independent_and_buttons_show_input_precedence() {
    use gfx::controls::ButtonRole::*;
    let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
    let mut fb = fb();
    let p = style.palette;
    let r = Rect::new(4, 4, 100, 24);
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
        (press, false, style.checked()),
        (normal, true, compact::SELECTION),
        (focus, true, compact::SELECTION),
        (hover, true, compact::SELECTION),
        (press, true, style.checked()),
        (disabled, false, p.field_bg),
    ] {
        style.row(&mut fb, r, p.field_bg, selected, state);
        let focus_ink = if selected { p.text } else { style.bright() };
        for y in 0..r.h {
            for x in 0..r.w {
                let inset = x.min(y).min(r.w - 1 - x).min(r.h - 1 - y);
                let dot = state.focused && !state.disabled && inset == 3 && (x + y) % 2 == 0;
                assert_eq!(
                    pixel(&fb, r.x + x, r.y + y),
                    if dot { focus_ink } else { fill }
                );
            }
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

fn compact_frame(active: bool) -> Framebuffer {
    use gfx::win95::{draw_window_frame, CaptionInput, IconKind, WindowFooter};
    let mut buf = fb();
    buf.set_text_face(TextFace::Compact);
    buf.back.fill(0xabcdef);
    draw_window_frame(
        &mut buf,
        Rect::new(4, 4, 240, 120),
        "",
        IconKind::KuiLogo,
        active,
        false,
        false,
        WindowFooter::None,
        ChromeStyle::Compact,
        &Win95Palette::default(),
        CaptionInput {
            pointer: None,
            press: None,
            button_down: false,
        },
    );
    buf
}

#[test]
fn compact_window_has_two_one_pixel_container_rings() {
    let base = Win95Palette::default();
    let chrome = ChromeStyle::Compact.palette(base);
    let surface = ControlStyle::new(ChromeStyle::Compact, base).palette.face;
    for active in [false, true] {
        let buf = compact_frame(active);
        let title = if active {
            chrome.title_active_l
        } else {
            chrome.title_inactive_l
        };
        // Derive the expected edges from the input rectangle, never the returned layout.
        for y in 3..=124 {
            for x in 3..=244 {
                let edge = (x - 4).min(243 - x).min(y - 4).min(123 - y);
                let expected = match edge {
                    -1 => 0xabcdef,
                    0 if x == 243 || y == 123 => chrome.dark_shadow,
                    0 => chrome.light,
                    1 if x == 242 || y == 122 => chrome.shadow,
                    1 => chrome.highlight,
                    _ if (8..30).contains(&y) && (8..240).contains(&x) => {
                        if (11..27).contains(&y)
                            && ((11..27).contains(&x)
                                || [182, 200, 221]
                                    .iter()
                                    .any(|&start| (start..start + 16).contains(&x)))
                        {
                            continue; // Icon and button faces are checked separately.
                        }
                        title
                    }
                    _ => surface,
                };
                assert_eq!(pixel(&buf, x, y), expected, "active={active} at {x},{y}");
            }
        }
    }
}

#[test]
fn compact_title_centres_the_logo_in_22_pixels() {
    let p = ChromeStyle::Compact.palette(Win95Palette::default());
    for active in [false, true] {
        let buf = compact_frame(active);
        let (fill, ink) = if active {
            (p.title_active_l, p.title_text)
        } else {
            (p.title_inactive_l, p.title_inactive_text)
        };
        let mut reference = fb();
        reference.back.fill(fill);
        gfx::icons::symbol_16(&mut reference, 3, 3, gfx::icons::IconKind::KuiLogo, ink);
        assert!(reference.back.contains(&ink));
        for y in 0..22 {
            for x in 0..23 {
                assert_eq!(
                    pixel(&buf, 8 + x, 8 + y),
                    pixel(&reference, x, y),
                    "mask at {x},{y}"
                );
            }
        }
    }
}

#[test]
fn selected_file_uses_selection_instead_of_primary() {
    use std::process::Command;
    let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
    let mut buf = fb();
    let r = Rect::new(4, 4, 100, 24);
    style.button(
        &mut buf,
        r,
        "",
        gfx::controls::ButtonRole::Primary,
        ControlState::default(),
    );
    let primary = pixel(&buf, 40, 15);
    assert_eq!(primary, style.palette.face);
    assert_eq!(pixel(&buf, 4, 4), style.palette.dark_shadow);
    assert_eq!(pixel(&buf, 5, 5), style.palette.highlight);
    assert_ne!(compact::SELECTION, primary);
    style.row(
        &mut buf,
        r,
        style.palette.field_bg,
        true,
        ControlState::default(),
    );
    assert_eq!(pixel(&buf, 40, 15), compact::SELECTION);

    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("files-selection-{}", std::process::id()));
    let built = Command::new("gcc")
        .arg("../tests/files-selection.c")
        .arg("-o")
        .arg(&exe)
        .status()
        .unwrap();
    assert!(built.success());
    let run = Command::new(&exe).output().unwrap();
    std::fs::remove_file(exe).unwrap();
    assert!(run.status.success());
    let output = String::from_utf8(run.stdout).unwrap();
    let mut samples = output.lines().map(|s| s.parse::<u32>().unwrap());
    for selected in 0..2 {
        for keyboard in [false, true] {
            for y in 0..40 {
                let colour = samples.next().unwrap();
                if y / 20 != selected {
                    assert_eq!(colour, style.palette.field_bg);
                } else if keyboard && y % 20 == 16 {
                    // The even sample column hits the lower dotted edge only.
                    assert_eq!(colour, style.palette.text);
                } else {
                    assert_ne!(colour, primary, "primary fill in Files at row {selected}");
                    assert_eq!(colour, compact::SELECTION);
                }
            }
        }
    }
    assert_eq!(samples.next(), None);
}

#[test]
fn gateway_retry_line_clears_both_actions_after_resize() {
    use gfx::controls::{gateway_footer, GATEWAY_MIN_HEIGHT};
    use gfx::win95::{draw_window_frame, CaptionInput, IconKind, WindowFooter};

    let mut fb = unsafe { Framebuffer::new(std::ptr::null_mut(), 544, 245, 544 * 4) };
    for (style, face) in [
        (ChromeStyle::Classic, TextFace::Bitmap),
        (ChromeStyle::Compact, TextFace::Compact),
    ] {
        fb.set_text_face(face);
        for (w, h) in [(320, 220_i32.max(GATEWAY_MIN_HEIGHT)), (544, 245)] {
            let footer = match style {
                ChromeStyle::Classic => WindowFooter::Status,
                ChromeStyle::Compact => WindowFooter::ResizeOnly,
            };
            let frame = draw_window_frame(
                &mut fb,
                Rect::new(0, 0, w, h),
                "Gateway setup",
                IconKind::Gateway,
                true,
                false,
                false,
                footer,
                style,
                &Win95Palette::default(),
                CaptionInput {
                    pointer: None,
                    press: None,
                    button_down: false,
                },
            );
            let (retry_y, actions) = gateway_footer(frame.body);
            for button in actions {
                let gap = button.y - (retry_y + face.line_height());
                assert!(
                    gap >= compact::UNIT,
                    "{style:?} {w}x{h}: retry clearance {gap}px"
                );
                assert!(button.y + button.h <= frame.body.y + frame.body.h);
            }
        }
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
            let bg = if active {
                p.title_active_l
            } else {
                p.title_inactive_l
            };
            assert_eq!(pixel(&fb, 4, 4), p.light);
            assert_eq!(pixel(&fb, 120, 8), bg);
            assert_eq!(frame.titlebar, Rect::new(8, 8, 312, 22));
            assert_eq!(frame.body, Rect::new(8, 32, 312, 140));
            for (rect, button, x0) in [
                (frame.btn_min, CaptionButton::Minimize, 262),
                (frame.btn_max, CaptionButton::Maximize, 280),
                (frame.btn_close, CaptionButton::Close, 301),
            ] {
                assert_eq!(rect, Rect::new(x0, 8, 16, 22));
                // The full title height accepts hits, including the margins above and below each face.
                for y in 0..22 {
                    for x in 0..16 {
                        let j = y - 3;
                        let mark = match button {
                            CaptionButton::Minimize => {
                                (4..11).contains(&x) && (10..12).contains(&j)
                            }
                            CaptionButton::Close => {
                                (4..=10).contains(&j)
                                    && (x == j || x == j + 1 || x + j == 14 || x + j == 15)
                            }
                            CaptionButton::Maximize if maximized => {
                                if (3..10).contains(&x) && (6..13).contains(&j) {
                                    x == 3 || x == 9 || j == 6 || j == 12
                                } else {
                                    (6..13).contains(&x)
                                        && (3..10).contains(&j)
                                        && (x == 6 || x == 12 || j == 3 || j == 9)
                                }
                            }
                            CaptionButton::Maximize => {
                                (4..12).contains(&x)
                                    && (4..12).contains(&j)
                                    && (x == 4 || x == 11 || j <= 5 || j == 11)
                            }
                        };
                        let expected = match (x, j) {
                            (_, j) if !(0..16).contains(&j) => bg,
                            (15, _) | (_, 15) => p.dark_shadow,
                            (0, _) | (_, 0) => p.highlight,
                            (14, _) | (_, 14) => p.shadow,
                            (1, _) | (_, 1) => p.light,
                            _ if mark => p.text,
                            _ => p.face,
                        };
                        assert_eq!(
                            pixel(&fb, x0 + x, 8 + y),
                            expected,
                            "caption x={x0} at {x},{y}"
                        );
                        assert!(frame.caption_at(x0 + x, 8 + y) == Some(button));
                    }
                    assert!(frame.caption_at(x0 - 1, 8 + y).is_none());
                    assert!(frame.caption_at(x0 + 16, 8 + y).is_none());
                }
                assert!(frame.caption_at(x0, 7).is_none());
                assert!(frame.caption_at(x0, 30).is_none());
            }
            assert_eq!(frame.resize_grip.is_some(), !maximized);
            if let Some(r) = frame.resize_grip {
                draw_resize_grip(&mut fb, r, style, &p);
                assert_eq!(r, Rect::new(305, 157, 16, 16));
                for dy in 0..=12 {
                    for dx in 0..=12 {
                        let ink = match dx + dy {
                            3 | 7 | 11 => p.highlight,
                            4 | 8 | 12 => p.shadow,
                            _ => p.face,
                        };
                        assert_eq!(pixel(&fb, 318 - dx, 170 - dy), ink);
                    }
                }
            }
            // Header, input, full feedback line and bottom actions must all fit.
            assert!(frame.body.h >= 48 + 2 * compact::ACTION_HEIGHT + 4 + face.line_height());
        }
    }
}

#[test]
fn caption_capture_and_streaming_keep_the_title_and_status_bounds() {
    use gfx::win95::{draw_window_frame, CaptionInput, IconKind, WindowFooter};
    let mut fb = fb();
    fb.set_text_face(TextFace::Compact);
    let palette = Win95Palette::default();
    let style = ChromeStyle::Compact;
    let p = style.palette(palette);
    let outer = Rect::new(4, 4, 240, 120);
    let close = (221, 8);
    let gap = (220, 8);
    for (pointer, press, fill, offset) in [
        (close, None, compact::HOVER, 0),
        (close, Some(gap), p.face, 0),
        (gap, Some(close), p.face, 0),
        (close, Some(close), compact::PRESS, 1),
    ] {
        let frame = draw_window_frame(
            &mut fb,
            outer,
            "A title too long to fit before a streaming indicator",
            IconKind::KuiLogo,
            true,
            false,
            true,
            WindowFooter::Status,
            style,
            &palette,
            CaptionInput {
                pointer: Some(pointer),
                press,
                button_down: press.is_some(),
            },
        );
        assert_eq!(frame.statusbar, Rect::new(8, 100, 232, 20));
        assert_eq!(frame.body, Rect::new(8, 32, 232, 64));
        assert_eq!(frame.resize_grip, None);
        assert_eq!(pixel(&fb, 8, 100), p.shadow);
        assert_eq!(pixel(&fb, 239, 119), p.highlight);
        assert_eq!(pixel(&fb, 224, 14), fill);
        assert_eq!(
            pixel(&fb, 221, 11),
            if offset == 1 {
                p.dark_shadow
            } else {
                p.highlight
            }
        );
        assert_eq!(pixel(&fb, 225 + offset, 15 + offset), p.text);
        if offset == 1 {
            assert_eq!(pixel(&fb, 225, 15), fill);
        }
        for y in 8..30 {
            for x in 166..182 {
                let lit = (172..178).contains(&x) && (16..22).contains(&y);
                assert_eq!(pixel(&fb, x, y), if lit { p.text } else { p.accent });
            }
        }
    }
    for width in [92, 93] {
        let frame = draw_window_frame(
            &mut fb,
            Rect::new(0, 0, width, 120),
            "Run",
            IconKind::KuiLogo,
            true,
            false,
            false,
            WindowFooter::Status,
            style,
            &palette,
            CaptionInput {
                pointer: None,
                press: None,
                button_down: false,
            },
        );
        for hit in [frame.btn_min, frame.btn_max, frame.btn_close] {
            assert_eq!(hit.w, if width == 92 { 0 } else { 16 });
        }
        assert_eq!(frame.resize_grip, Some(Rect::new(width - 20, 96, 16, 20)));
    }
}

#[test]
fn task_indicator_survives_press_and_hover_keeps_the_bevel() {
    let mut fb = fb();
    let style = ChromeStyle::Compact;
    let p = style.palette(Win95Palette::default());
    let controls = ControlStyle::new(style, p);
    assert_eq!(style.task_height(), 23);
    let r = Rect::new(4, 8, 100, 23);
    for (selected, over, held, fill) in [
        (false, false, false, p.face),
        (false, true, false, compact::HOVER),
        (false, true, true, compact::PRESS),
        (true, false, false, controls.checked()),
        (true, true, false, controls.checked()),
        (true, false, true, controls.checked()),
    ] {
        assert_eq!(
            style.draw_task_button(&mut fb, r, &p, selected, over, held),
            fill
        );
        let down = selected || held;
        for y in 0..23 {
            for x in 0..100 {
                let expected = match (x, y) {
                    (99, _) | (_, 22) => {
                        if down {
                            p.highlight
                        } else {
                            p.dark_shadow
                        }
                    }
                    (0, _) | (_, 0) => {
                        if down {
                            p.dark_shadow
                        } else {
                            p.highlight
                        }
                    }
                    (98, _) | (_, 21) => {
                        if down {
                            p.light
                        } else {
                            p.shadow
                        }
                    }
                    (_, 1) if selected && held => controls.bright(),
                    (1, _) | (_, 1) => {
                        if down {
                            p.shadow
                        } else {
                            p.light
                        }
                    }
                    _ => fill,
                };
                assert_eq!(pixel(&fb, r.x + x, r.y + y), expected, "task at {x},{y}");
            }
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
        let (system, run) = compact::initial_windows(work, 592, 380, 370);
        assert!(system.y >= 0 && system.h >= 370);
        assert!(system.y + system.h + compact::ACTION_GAP <= run.y);
        assert!(run.y + run.h <= work);
        assert_eq!(system.x, run.x);
        assert_eq!((system.w, run.w), (592, 600));
        assert_eq!(run.h, if work < 620 { 184 } else { 172 });
        assert!(system.h <= 380);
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
                canvas.back.fill(0x373B3F);
            }
            actual.draw_text_clipped(8, 8, width, "Width exceeds the field", 0xF3F5F6, bold);
            expected.draw_text(8, 8, &visible, 0xF3F5F6, bold);
            assert_eq!(actual.clip(), Some(parent));
            assert!(actual.back == expected.back, "{face:?}, bold={bold}");
            let before = actual.back.clone();
            actual.draw_text_clipped(8, 26, 1, "too narrow", 0xF3F5F6, bold);
            assert!(actual.back == before);
        }
    }
}

#[test]
fn boot_console_scrolls_and_pages_the_last_512_rows() {
    use gfx::boot_console::{BootConsole, Navigation::*};
    let mut screen = fb();
    screen.clear(0);
    let mut console = BootConsole::new(&screen);
    for n in 1..=600 {
        console.push(&mut screen, &format!("line {n}"), None);
    }
    let mut expected = fb();
    expected.clear(0);
    // Seven 16px rows fit between the margins. The last six also fit in
    // the viewer, which uses the first row for keyboard hints.
    for n in 594..=600 {
        expected.draw_text(8, 8 + (n - 594) * 16, &format!("line {n}"), 0xc0c0c0, false);
    }
    assert_eq!(screen.back, expected.back);
    for (action, first) in [
        (Open, 595),
        (Older, 589),
        (Newer, 595),
        (First, 89),
        (Older, 89),
        (Last, 595),
    ] {
        console.navigate(action);
        console.render(&mut screen);
        expected.clear(0);
        for n in first..first + 6 {
            expected.draw_text(
                8,
                24 + (n - first) * 16,
                &format!("line {n}"),
                0xc0c0c0,
                false,
            );
        }
        assert_eq!(&screen.back[24 * 256..], &expected.back[24 * 256..]);
    }
    console.navigate(Close);
    assert!(!console.visible());
}

#[test]
fn boot_console_wraps_local_rows_and_preserves_public_redactions() {
    use gfx::boot_console::{BootConsole, Navigation};
    let mut screen = fb();
    let mut console = BootConsole::new(&screen);
    console.push(&mut screen, "123456789012345678901234567890end", None);
    console.local_name(&mut screen, "scan", "display only");
    console.push(&mut screen, "confirm again", Some("[redacted]"));
    console.navigate(Navigation::Open);
    console.render(&mut screen);
    let mut expected = fb();
    expected.clear(0);
    expected.draw_text(8, 24, "123456789012345678901234567890", 0xc0c0c0, false);
    expected.draw_text(8, 40, "end", 0xc0c0c0, false);
    expected.draw_text(8, 56, "scan display only", 0xc0c0c0, false);
    expected.draw_text(8, 72, "[redacted]", 0xc0c0c0, false);
    assert_eq!(&screen.back[24 * 256..], &expected.back[24 * 256..]);
}

#[test]
fn wat_atlases_use_the_notebook_fonts_and_fit_their_twenty_pixel_line() {
    fn render(face: TextFace, text: &str, bold: bool, scale: i32) -> Vec<u32> {
        let mut fb = fb();
        fb.back.fill(0);
        fb.set_text_face(face);
        if scale == 1 {
            fb.draw_text(8, 20, text, 0xffffff, bold);
        } else {
            fb.draw_text_scaled(8, 20, text, 0xffffff, scale);
        }
        fb.back
    }

    for face in [TextFace::Wat, TextFace::WatTitle, TextFace::WatMono] {
        assert_eq!(face.line_height(), 20);
        for bold in [false, true] {
            let image = render(face, "wat → ✓", bold, 1);
            assert!(image[..(20 * 256) as usize].iter().all(|p| *p == 0));
            assert!(image[((20 + face.line_height()) * 256) as usize..]
                .iter()
                .all(|p| *p == 0));
            assert!(image.iter().any(|p| *p != 0));
        }
        assert_ne!(render(face, "wat?", false, 1), render(TextFace::Terminal, "wat?", false, 1));
    }
    assert_ne!(
        render(TextFace::WatMono, "cd /home/sketch", true, 1),
        render(TextFace::Terminal, "cd /home/sketch", true, 1)
    );
    assert_eq!(
        TextFace::WatTitle.advance('w', false),
        TextFace::WatTitle.advance('w', true)
    );
    let scaled = render(TextFace::WatTitle, "Fixed", false, 2);
    assert!(scaled[..(20 * 256) as usize].iter().all(|p| *p == 0));
    assert!(scaled[((20 + 2 * TextFace::WatTitle.line_height()) * 256) as usize..]
        .iter()
        .all(|p| *p == 0));
}

#[test]
fn wat_proportional_title_falls_back_to_one_x_when_needed() {
    let title = "Command arguments were unexpected";
    let face = TextFace::WatTitle;
    let measured = face.measure(title, false);
    assert!(measured > 300 && measured * 2 > 600);
    assert_eq!(face.fitting_scale(title, 600, 2), 1);
    assert_eq!(face.fitting_scale("Fixed", 600, 2), 2);
    assert!(face.measure(title, false) <= 600);
}

#[test]
fn charcoal_bevel_rings_and_corners_follow_paint_order() {
    use gfx::controls::Bevel::*;
    let mut f = fb();
    let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
    let (h,l,s,k) = (0x777F85,0x53595F,0x212427,0x0C0E10);
    let face = 0x373B3F;
    for (kind,a,b,c,d) in [
        (Raised,h,k,l,s), (Container,l,k,h,s), (Recess,s,h,k,l),
        (Held,k,h,s,l), (Shallow,s,h,face,face), (Lift,h,s,face,face),
        (Flat,face,face,face,face),
    ] {
        f.back.fill(0);
        style.bevel(&mut f, Rect::new(4,4,16,16), kind, face);
        let samples = |i| {
            let (x,y) = (4+i,19-i);
            [pixel(&f,x,x),pixel(&f,x,10),pixel(&f,y,x),pixel(&f,x,y),pixel(&f,y,y)]
        };
        assert_eq!(samples(0), [a,a,b,b,b]);
        assert_eq!(samples(1), [c,c,d,d,d]);
        assert_eq!(pixel(&f,10,10),face);
        assert_eq!(pixel(&f,20,10),0);
    }
}

#[test]
fn helvetica_is_native_and_uses_the_original_ellipsis() {
    let mut f = fb();
    f.set_text_face(TextFace::Compact);
    for (bold, width, dots) in [(false,11,vec![1,5,9]),(true,12,vec![1,2,5,6,9,10])] {
        f.back.fill(0);
        f.draw_text_scaled(0,0,"…",0xffffff,3);
        assert_eq!(f.text_width("…",bold),width);
        f.draw_text(0,20,"…",0xffffff,bold);
        let ink = |y| (0..24).filter(|&x| pixel(&f,x,y)==0xffffff).collect::<Vec<_>>();
        assert_eq!(ink(11),[1,5,9]);
        assert_eq!(ink(31),dots);
        assert!(f.back.iter().all(|&px| px==0 || px==0xffffff));
    }
}
