use super::*;
use crate::gfx::Rect;
use IconKind::*;

const SYMBOLS: [IconKind; 29] = [
    KuiLogo,
    Computer,
    RunPrompt,
    Console,
    Synth,
    Shader,
    Folder,
    App,
    Theme,
    Info,
    OpenUi,
    Events,
    Linux,
    Watch,
    Stopwatch,
    Power,
    Gateway,
    LinkUp,
    LinkDown,
    Speaker,
    Muted,
    Activity,
    ChevronRight,
    ChevronLeft,
    Restart,
    RestartDesktop,
    Error,
    Warning,
    Apps,
];

#[test]
fn classic_pack_still_ends_at_activity_in_both_sizes() {
    let data = include_bytes!("../../../../assets/icons/kui-icons.rgba")
        .strip_prefix(PACK_MAGIC)
        .unwrap();
    assert_eq!(data.len(), 22 * (16 * 16 + 32 * 32) * 4);
    for (index, &kind) in SYMBOLS.iter().enumerate() {
        for (size, offset) in [(16, 0), (32, 22 * 16 * 16 * 4)] {
            let len = size * size * 4;
            let start = offset + len * index;
            let expected = (index < 22).then(|| &data[start..start + len]);
            assert_eq!(pack_pixels(data, kind, size), expected, "{kind:?}");
        }
    }
}

#[test]
fn compact_symbols_use_only_ink_and_preserve_the_clip() {
    // The real renderer writes to its back buffer. No frames are presented.
    let mut fb = unsafe { Framebuffer::new(core::ptr::null_mut(), 40, 40, 40 * 4) };
    let bg = 0xb9e4db;
    let clip = Rect::new(8, 7, 14, 17);
    for (i, &kind) in SYMBOLS.iter().enumerate() {
        let small = carbon::small(kind);
        let large = carbon::large(kind);
        for &other in &SYMBOLS[..i] {
            assert_ne!(small, carbon::small(other));
            assert_ne!(large, carbon::large(other));
        }
        for (ink, clipped) in [(0x172f33, false), (0xf6fcfa, true)] {
            fb.set_clip(clipped.then_some(clip));
            for size in [16, 32] {
                fb.back.fill(bg);
                if size == 16 {
                    symbol_16(&mut fb, 4, 4, kind, ink);
                } else {
                    symbol_32(&mut fb, 4, 4, kind, ink);
                }
                assert!(fb.back.contains(&ink), "{kind:?}");
                for (idx, &pixel) in fb.back.iter().enumerate() {
                    let x = idx as i32 % 40;
                    let y = idx as i32 / 40;
                    let inside = (4..4 + size).contains(&x) && (4..4 + size).contains(&y);
                    let set = inside && (!clipped || clip.contains(x, y)) && {
                        let row = (y - 4) as usize;
                        let bits = if size == 16 {
                            small[row] as u32
                        } else {
                            large[row]
                        };
                        bits & (1 << (x - 4)) != 0
                    };
                    assert_eq!(pixel, if set { ink } else { bg }, "{kind:?} at {x},{y}");
                }
            }
        }
    }
}

#[test]
fn default_shortcuts_share_visible_bounds() {
    let tokens = include_str!("../../../../DESIGN.md")
        .split("---")
        .nth(1)
        .unwrap();
    for (name, len) in [
        ("symbol", carbon::small(Computer).len()),
        ("shortcut", carbon::large(Computer).len()),
    ] {
        let line = format!("  {name}: {len}");
        assert!(tokens.lines().any(|s| s == line), "{name}");
    }
    for kind in [Computer, RunPrompt, OpenUi, Events, Linux] {
        let mask = carbon::large(kind);
        assert_eq!(mask.iter().position(|&row| row != 0), Some(2), "{kind:?}");
        assert_eq!(mask.iter().rposition(|&row| row != 0), Some(29), "{kind:?}");
    }
}

#[test]
fn small_prompt_cursor_power_stem_and_paired_chevrons_survive() {
    let terminal = carbon::small(Console);
    for (y, x) in [4, 5, 6, 5, 4].into_iter().enumerate() {
        assert_ne!(terminal[y + 6] & (1 << x), 0);
    }
    assert_eq!(terminal[10] & 0x0f00, 0x0f00);
    for &row in &carbon::small(Power)[1..8] {
        assert_eq!(row & 0x180, 0x180);
    }
    assert_eq!(
        &carbon::small(ChevronRight).map(u16::reverse_bits),
        carbon::small(ChevronLeft)
    );
    assert_eq!(
        &carbon::large(ChevronRight).map(u32::reverse_bits),
        carbon::large(ChevronLeft)
    );
}
