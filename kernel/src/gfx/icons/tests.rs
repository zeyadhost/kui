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
fn compact_module_requires_valid_magic_length_and_slot() {
    let mut data = vec![0; 8 + COMPACT_COUNT * 5120];
    assert!(validated(&data, COMPACT_COUNT).is_none());
    data[..8].copy_from_slice(PACK_MAGIC);
    assert!(validated(&data[0..data.len() - 1], COMPACT_COUNT).is_none());
    assert!(validated(&data, PACK_ICONS).is_none());
    let data = validated(&data, COMPACT_COUNT).unwrap();
    assert!(sprite(data, COMPACT_COUNT, 65, 16).is_none());
    assert!(sprite(data, COMPACT_COUNT, 0, 24).is_none());
    assert_eq!(compact_slot(KuiLogo), None);
    for (kind, slot) in [
        (Computer, 0),
        (RunPrompt, 1),
        (OpenUi, 2),
        (Events, 3),
        (Linux, 5),
        (Console, 6),
        (ChevronRight, 10),
        (ChevronLeft, 11),
        (Power, 39),
        (Restart, 40),
        (RestartDesktop, 41),
        (Folder, 45),
    ] {
        assert_eq!(compact_slot(kind), Some(slot));
    }
}

#[test]
fn compact_symbols_preserve_transparency_colour_and_clip() {
    let mut fb = unsafe { Framebuffer::new(core::ptr::null_mut(), 40, 40, 40 * 4) };
    let bg = 0x27514f;
    let ink = 0x32d4c2;
    let clip = Rect::new(8, 7, 14, 17);
    // A synthetic external pack exercises offsets without embedding artwork.
    let mut pack = vec![0; 8 + COMPACT_COUNT * 5120];
    pack[..8].copy_from_slice(PACK_MAGIC);
    for (size, base) in [(16, 8), (32, 8 + COMPACT_COUNT * 1024)] {
        for slot in 0..COMPACT_COUNT {
            let start = base + slot * size * size * 4;
            for i in 0..size * size {
                let pos = start + i * 4;
                pack[pos..pos + 4].copy_from_slice(&[
                    size as u8,
                    slot as u8,
                    33,
                    if i % 3 == 0 { 0 } else { 255 },
                ]);
            }
        }
    }
    load_compact_pack(Box::leak(pack.into_boxed_slice()));
    for kind in SYMBOLS {
        for clipped in [false, true] {
            fb.set_clip(clipped.then_some(clip));
            for size in [16, 32] {
                fb.back.fill(bg);
                if size == 16 {
                    symbol_16(&mut fb, 4, 4, kind, ink);
                } else {
                    symbol_32(&mut fb, 4, 4, kind, ink);
                }
                assert!(fb.back.iter().any(|&pixel| pixel != bg), "{kind:?}");
                for (idx, &pixel) in fb.back.iter().enumerate() {
                    let x = idx as i32 % 40;
                    let y = idx as i32 / 40;
                    let inside = (4..4 + size).contains(&x) && (4..4 + size).contains(&y);
                    let mut expected = bg;
                    if inside && (!clipped || clip.contains(x, y)) {
                        let row = (y - 4) as usize;
                        if let Some(slot) = compact_slot(kind) {
                            if ((y - 4) * size + x - 4) % 3 != 0 {
                                expected = (size as u32) << 16 | (slot as u32) << 8 | 33;
                            }
                        } else {
                            let bits = if size == 16 {
                                STACK_16[row] as u32
                            } else {
                                STACK_32[row]
                            };
                            if bits & (1 << (x - 4)) != 0 {
                                expected = ink;
                            }
                        }
                    }
                    assert_eq!(pixel, expected, "{kind:?} at {x},{y}");
                }
            }
        }
    }
}

#[test]
fn default_shortcuts_share_native_bounds() {
    let tokens = include_str!("../../../../DESIGN.md")
        .split("---")
        .nth(1)
        .unwrap();
    for (name, len) in [("symbol", STACK_16.len()), ("shortcut", STACK_32.len())] {
        let line = format!("  {name}: {len}");
        assert!(tokens.lines().any(|s| s == line), "{name}");
    }
}
