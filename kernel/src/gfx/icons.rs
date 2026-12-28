//! Compact symbols, Classic boot-loadable icons and standalone EFI fallbacks.

use crate::gfx::Framebuffer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum IconKind {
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
    // Classic KUIICON1 ends above. Compact-only symbols must never index that pack.
    ChevronRight,
    ChevronLeft,
    Restart,
    RestartDesktop,
    Error,
    Warning,
    Apps,
    Cube,
    OpenFile,
    Examples,
    Clock,
    Emacs,
    Games,
    Find,
    Question,
    Weather,
    Issues,
    Mixer,
    Audio,
    Controls,
    Undo,
    Report,
    Wifi,
}

// The original kui Workstation Stack is part of the brand, outside SE98.
const STACK_16: [u16; 16] = [
    0x0000, 0x0180, 0x07e0, 0x1ff8, 0x7ffe, 0x1ff8, 0x07e0, 0x318c,
    0x7c3e, 0x1ff8, 0x07e0, 0x318c, 0x7c3e, 0x1ff8, 0x07e0, 0x0180,
];
const STACK_32: [u32; 32] = [
    0x00000000, 0x00018000, 0x0007e000, 0x001ff800,
    0x007ffe00, 0x01ffff80, 0x07ffffe0, 0x1ffffff8,
    0x3ffffffc, 0x0ffffff0, 0x03ffffc0, 0x00ffff00,
    0x003ffc00, 0x060ff060, 0x1f83c1f8, 0x3fe007fc,
    0x0ff81ff0, 0x03fe7fc0, 0x00ffff00, 0x003ffc00,
    0x060ff060, 0x1f83c1f8, 0x3fe007fc, 0x0ff81ff0,
    0x03fe7fc0, 0x00ffff00, 0x003ffc00, 0x000ff000,
    0x0003c000, 0x00000000, 0x00000000, 0x00000000,
];

// Pair number in assets/icons/se98/origins.tsv, independent of the Classic ABI.
const COMPACT_COUNT: usize = 65;
static COMPACT_PACK: spin::Once<&'static [u8]> = spin::Once::new();

fn compact_slot(kind: IconKind) -> Option<usize> {
    use IconKind::*;
    Some(match kind {
        KuiLogo => return None,
        Computer => 0,
        RunPrompt => 1,
        OpenUi => 2,
        Events => 3,
        Cube => 4,
        Linux => 5,
        Console => 6,
        OpenFile => 7,
        Apps => 8,
        Examples => 9,
        ChevronRight => 10,
        ChevronLeft => 11,
        Activity => 12,
        Clock => 13,
        Emacs => 14,
        Games => 15,
        Find => 16,
        Question => 17,
        Weather => 18,
        Issues => 19,
        Synth => 20,
        Mixer => 21,
        Shader => 22,
        Theme => 23,
        Audio => 24,
        LinkUp | Watch => 25,
        Stopwatch => 26,
        App => 27,
        Controls => 28,
        Undo => 29,
        Report => 30,
        Gateway => 31,
        Wifi => 32,
        LinkDown => 33,
        Speaker => 34,
        Muted => 35,
        Info => 36,
        Warning => 37,
        Error => 38,
        Power => 39,
        Restart => 40,
        RestartDesktop => 41,
        Folder => 45,
    })
}

pub const COMPACT_PACK_BYTES: usize = PACK_MAGIC.len() + COMPACT_COUNT * (16 * 16 + 32 * 32) * 4;

pub fn compact_loaded() -> bool {
    COMPACT_PACK.get().is_some()
}

pub fn load_compact_pack(bytes: &'static [u8]) {
    if let Some(data) = validated(bytes, COMPACT_COUNT) {
        COMPACT_PACK.call_once(|| data);
    }
}

fn draw_compact(fb: &mut Framebuffer, x: i32, y: i32, kind: IconKind, size: usize) {
    // A standalone ELF has no boot modules. Use the complete Classic set
    // only when the Compact pack is absent, never to fill individual slots.
    if !compact_loaded() {
        if ICON_PACK.get().is_some() {
            if size == 16 {
                draw_icon_16(fb, x, y, kind);
            } else {
                draw_icon_32(fb, x, y, kind);
            }
        }
        return;
    }
    if let Some(pixels) = COMPACT_PACK.get().and_then(|data| {
        sprite(data, COMPACT_COUNT, compact_slot(kind)?, size)
    }) {
        draw_pixels(fb, x, y, pixels, size);
    }
}

#[cfg(test)]
mod tests;

pub fn symbol_16(fb: &mut Framebuffer, x: i32, y: i32, kind: IconKind, ink: u32) {
    if kind == IconKind::KuiLogo {
        blit_mask(fb, x, y, &STACK_16, ink);
    } else {
        draw_compact(fb, x, y, kind, 16);
    }
}

pub fn symbol_32(fb: &mut Framebuffer, x: i32, y: i32, kind: IconKind, ink: u32) {
    if kind == IconKind::KuiLogo {
        blit_mask(fb, x, y, &STACK_32, ink);
    } else {
        draw_compact(fb, x, y, kind, 32);
    }
}

// The low bit marks the left edge. Visit only inked pixels, leaving the
// surface (including any selection fill) and the framebuffer clip intact.
fn blit_mask<T: Copy + Into<u32>>(fb: &mut Framebuffer, x: i32, y: i32, rows: &[T], ink: u32) {
    for (dy, &row) in rows.iter().enumerate() {
        let mut bits = row.into();
        while bits != 0 {
            fb.put_pixel(x + bits.trailing_zeros() as i32, y + dy as i32, ink);
            bits &= bits - 1;
        }
    }
}

const PACK_MAGIC: &[u8; 8] = b"KUIICON1";
const PACK_ICONS: usize = IconKind::Activity as usize + 1;
static ICON_PACK: spin::Once<&'static [u8]> = spin::Once::new();

fn validated(bytes: &[u8], count: usize) -> Option<&[u8]> {
    let data = bytes.strip_prefix(PACK_MAGIC)?;
    (data.len() == count * (16 * 16 + 32 * 32) * 4).then_some(data)
}

pub fn load_pack(bytes: &'static [u8]) {
    if let Some(data) = validated(bytes, PACK_ICONS) {
        ICON_PACK.call_once(|| data);
    }
}

fn pack_pixels(data: &[u8], kind: IconKind, size: usize) -> Option<&[u8]> {
    sprite(data, PACK_ICONS, kind as usize, size)
}

fn sprite(data: &[u8], count: usize, slot: usize, size: usize) -> Option<&[u8]> {
    if slot >= count || !matches!(size, 16 | 32) {
        return None;
    }
    let len = size * size * 4;
    let base = if size == 32 { count * 16 * 16 * 4 } else { 0 };
    let start = base + slot * len;
    data.get(start..start + len)
}

fn draw_pack(fb: &mut Framebuffer, x: i32, y: i32, kind: IconKind, size: usize) -> bool {
    let Some(data) = ICON_PACK.get() else { return false; };
    let Some(pixels) = pack_pixels(data, kind, size) else { return false; };
    draw_pixels(fb, x, y, pixels, size);
    true
}

fn draw_pixels(fb: &mut Framebuffer, x: i32, y: i32, pixels: &[u8], size: usize) {
    for (index, pixel) in pixels.chunks_exact(4).enumerate() {
        let color = u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]);
        fb.blend_pixel(x + (index % size) as i32, y + (index / size) as i32, color, u32::from(pixel[3]));
    }
}

#[inline]
fn palette_color(code: u8) -> Option<u32> {
    match code {
        b'.' => None,
        // Neutrals & Win95 bevel greys
        b'K' => Some(0x000000), // crisp 1px black outline
        b'k' => Some(0x1E1E24), // deep CRT / console interior
        b'd' => Some(0x505050), // dark slate shadow
        b'D' => Some(0x808080), // Win95 standard shadow
        b'G' => Some(0xC0C0C0), // Win95 classic face silver
        b'L' => Some(0xDFDFDF), // Win95 light silver
        b'W' => Some(0xFFFFFF), // pure white specular highlight
        // Classic Win95 warm beige hardware tones
        b'S' => Some(0xEFE8D8), // light beige highlight
        b's' => Some(0xD4CBB6), // beige midtone
        b'a' => Some(0x9C927C), // beige shadow
        // Navy / royal / sky blues
        b'N' => Some(0x000080), // Win95 classic navy
        b'n' => Some(0x00004C), // deep navy shadow
        b'B' => Some(0x1084D0), // Win95 active royal blue
        b'b' => Some(0x64C0F8), // sky blue highlight
        // Teal / cyan
        b'T' => Some(0x008080), // Win95 classic teal
        b'U' => Some(0x0B8D8D), // kui teal highlight
        b't' => Some(0x005454), // deep teal shadow
        b'C' => Some(0x40E0F0), // bright cyan glint
        // Warm gold / yellow / ochre / orange
        b'Y' => Some(0xFFE854), // bright yellow highlight
        b'y' => Some(0xE6A817), // warm gold / folder midtone
        b'O' => Some(0xB07210), // ochre shadow
        b'o' => Some(0xE86818), // bright orange
        b'A' => Some(0xE68A1E), // kui amber
        b'H' => Some(0xEE9E33), // kui amber highlight
        b'X' => Some(0x1E242B), // kui charcoal
        b'x' => Some(0x262E37), // kui charcoal highlight
        // Crimson / red
        b'R' => Some(0xC83232), // crimson
        b'r' => Some(0x881818), // dark crimson shadow
        b'q' => Some(0xF27474), // light crimson highlight
        // Emerald / lime green
        b'E' => Some(0x00C838), // bright emerald green
        b'e' => Some(0x007C24), // dark green shadow
        b'g' => Some(0x78FA8E), // lime specular highlight
        // Violet / magenta
        b'P' => Some(0x9830B8), // classic VGA purple
        b'p' => Some(0xDC78EC), // light violet highlight
        // Wood brown (paintbrush handle)
        b'M' => Some(0x804820), // brown shadow
        b'm' => Some(0xC08044), // warm wood highlight
        _ => None,
    }
}

#[inline]
fn blit_sprite<const N: usize>(fb: &mut Framebuffer, x: i32, y: i32, sprite: &[&str; N]) {
    for (ry, row) in sprite.iter().enumerate() {
        let py = y + ry as i32;
        for (rx, &b) in row.as_bytes().iter().enumerate() {
            if let Some(col) = palette_color(b) {
                fb.put_pixel(x + rx as i32, py, col);
            }
        }
    }
}

// ============================================================================
// TRUE NATIVE 16x16 PIXEL-ART SPRITES (Titlebars, Start Menu, Callouts)
// ============================================================================

// Workstation Stack, redrawn at pixel scale from assets/logo.svg.
const KUI_LOGO_16: [&str; 16] = [
    "................",
    ".......HH.......",
    ".....HHHHHH.....",
    "...HHHHHHHHHH...",
    ".AAHHHHHHHHHHAA.",
    "...AAAAAAAAAA...",
    ".....AAAAAA.....",
    "...UUUUAAUUUU...",
    ".TTUUUUUUUUUUTT.",
    "...TTTTTTTTTT...",
    ".....TTTTTT.....",
    "...xxxxTTxxxx...",
    ".XXxxxxxxxxxxXX.",
    "...XXXXXXXXXX...",
    ".....XXXXXX.....",
    ".......XX.......",
];

const COMPUTER_16: [&str; 16] = [
    "..KKKKKKKKKKKK..",
    ".KWSSSSSSSSSSaK.",
    ".KWSKKKKKKKKsaK.",
    ".KWSKCTTTTTWsaK.",
    ".KWSKTNNBTTWsaK.",
    ".KWSKTWWWWtWsaK.",
    ".KWSKTTTTTtWsaK.",
    ".KWSKWWWWWWWsaK.",
    ".KWssdd..gEssaK.",
    "..KKKKaaaKKKK...",
    ".KKKKKaaaKKKKK..",
    "KWWWWSSSSSSSSaK.",
    "KWSsKKKdd.sEKaK.",
    "KWSsaaassssaaaK.",
    ".KKKKKKKKKKKKK..",
    "................",
];

const RUN_PROMPT_16: [&str; 16] = [
    "................",
    "KKKKKKKKKKKKKK..",
    "KWWWWWWWWWWWWK..",
    "KWNNNNNNBBBBGK..",
    "KWGDDDDDDDDDGK..",
    "KWGDWWWWWWWDGK..",
    "KWGKWKNWKWWWDK..",
    "KWGDWWWWWWWDGK..",
    "KWGGGGGKKKGGDK..",
    "KWGGGGKggYKKDK..",
    "KDDDDKggEEEgKK..",
    "KKKKKKgEEEEEgYK.",
    "......KgeEEEEeK.",
    ".......KgeeKKK..",
    "........KKK.....",
    "................",
];

const CONSOLE_16: [&str; 16] = [
    "................",
    "KKKKKKKKKKKKKKKK",
    "KWWWWWWWWWWWWWDK",
    "KWNNNNNNNBBBWGDK",
    "KWGGGGGGGGGGGGDK",
    "KWGKKKKKKKKKKWDK",
    "KWGKkkkkkkkkKWDK",
    "KWGKkgkkkkkkKWDK",
    "KWGKkkgkWWkkKWDK",
    "KWGKkgkkkkkkKWDK",
    "KWGKkCCCCLLkKWDK",
    "KWGKkYYGGLLkKWDK",
    "KWGKkkkkkkkkKWDK",
    "KWGKWWWWWWWWWWDK",
    "KDDDDDDDDDDDDDDK",
    "KKKKKKKKKKKKKKKK",
];

const SYNTH_16: [&str; 16] = [
    ".......KK.......",
    "......KLLK..BB..",
    "....KKLyyK....B.",
    ".KKKLGyyyK.C...B",
    "KWWGKGyyYK..C.B.",
    "KWGGKGyyYK..C.B.",
    "KDDDKKyyYK.C...B",
    ".KKKKKLyyK....B.",
    "......KDDK..BB..",
    ".KKKKKKKKKKKKKK.",
    "KWKWWKWWWKWWKWWK",
    "KWKWWKWWWKWWKWWK",
    "KWKWWKWWWKWWKWWK",
    "KWWDWWDWWWDWWDWK",
    "KGGGGGGGGGGGGGGK",
    ".KKKKKKKKKKKKKK.",
];

const SHADER_16: [&str; 16] = [
    ".KKKKKKKKKKKKKK.",
    "KWSSSSSSSSSSSSaK",
    "KWSKKKKKKKKKKsaK",
    "KWSKRqYECBPkWsaK",
    "KWSKqYECBPkRWsaK",
    "KWSKYECBPkRqWsaK",
    "KWSKECBPkRqYWsaK",
    "KWSKCBPkRqYEWsaK",
    "KWSKBPkRqYECWsaK",
    "KWSKWWWWWWWWWsaK",
    "KWssssdd..gEssaK",
    ".KKKKKaaaaKKKKK.",
    "....KKsaaSKK....",
    "..KKWWWWSSSSKK..",
    "..KKKKKKKKKKKK..",
    "................",
];

const FOLDER_16: [&str; 16] = [
    "................",
    "..KKKKK.........",
    ".KWYYYYK........",
    "KWYYYYYYKKKKKKK.",
    "KWYWWWWWWWWWWyK.",
    "KWYWWyyyyyyyyOK.",
    "KWYKKKKKKKKKKKKK",
    "KWYKWWWWWWWWWWYK",
    "KWYKWYYYYYYYYyOK",
    "KWYKWYYYYyyyyyOK",
    "KWYKWyyyyyyyyyOK",
    "KWYKWyyyyyyyyOOK",
    "KWYKWOOOOOOOOOOK",
    ".KKKKKKKKKKKKKK.",
    "................",
    "................",
];

const APP_16: [&str; 16] = [
    "................",
    "KKKKKKKKKKKKKKKK",
    "KWWWWWWWWWWWWWDK",
    "KWNNNNNNBBBGWGDK",
    "KWGGLyGLBGLRGGDK",
    "KWGGDDDDDDDDGGDK",
    "KWGKWWWWWWWWKWDK",
    "KWGKWWBBBBWWKWDK",
    "KWGKWWGWWGWWKWDK",
    "KWGKWWTGGYWWKWDK",
    "KWGKWWGWWGWWKWDK",
    "KWGKWWWWWWWWKWDK",
    "KWGKDDDDDDDDKWDK",
    "KWGKWWWWWWWWWWDK",
    "KDDDDDDDDDDDDDDK",
    "KKKKKKKKKKKKKKKK",
];

const THEME_16: [&str; 16] = [
    ".............KK.",
    "............KmmK",
    "...KKKKKKKKKmmMK",
    "..KWSSSSSSKmmMK.",
    ".KWSqRWYYSKmMK..",
    "KWSqRRWYySKLLK..",
    "KWSRRRWyOSKDGK..",
    "KWSssSSSSKCBK...",
    "KWSbBWEgSKBKK...",
    "KWSBBWEEgKSSaK..",
    "KWSNBsEEesKKaK..",
    ".KWssssssK.KaK..",
    "..KaaaaaaaKKK...",
    "...KKKKKKKKK....",
    "................",
    "................",
];

const INFO_16: [&str; 16] = [
    "....KKKKKKKK....",
    "..KKbbbbbbbbKK..",
    ".KbWWBBBBBBBBbK.",
    ".KbWBBBBBBBBBNK.",
    "KbWBBBBWWBBBBBNK",
    "KbWBBBBWWnBBBBNK",
    "KbWBBBBnnBBBBBNK",
    "KbWBBBWWWBBBBBNK",
    "KbWBBBBWWnBBBBNK",
    "KbWBBBBWWnBBBBNK",
    "KbWBBBBWWnBBBBNK",
    "KbWBBWWWWWWBBBNK",
    ".KbWBBnnnnnnBNK.",
    ".KBBNNNNNNNNNNK.",
    "..KKNNNNNNNNKK..",
    "....KKKKKKKK....",
];

// ============================================================================
// TRUE NATIVE 32x32 PIXEL-ART SPRITES (Desktop Icons — 1px outlines & shading)
// ============================================================================

const KUI_LOGO_32: [&str; 32] = [
    "................................",
    "................................",
    "...............HH...............",
    "..............HHHH..............",
    "...........HHHHHHHHHH...........",
    ".........HHHHHHHHHHHHHH.........",
    ".......HHHHHHHHHHHHHHHHHH.......",
    ".....HHHHHHHHHHHHHHHHHHHHHH.....",
    "..HHHHHHHHHHHHHHHHHHHHHHHHHHHH..",
    ".....AAAAHHHHHHHHHHHHHHAAAA.....",
    ".......AAAAAAAAAAAAAAAAAA.......",
    ".........AAAAAAAAAAAAAA.........",
    "..........UAAAAAAAAAAU..........",
    "........UUUUUUAAAAUUUUUU........",
    "......UUUUUUUUUUUUUUUUUUUU......",
    "....UUUUUUUUUUUUUUUUUUUUUUUU....",
    "....TTUUUUUUUUUUUUUUUUUUUUTT....",
    "......TTTTTTTUUUUUUTTTTTTT......",
    "........TTTTTTTTTTTTTTTT........",
    "..........TTTTTTTTTTTT..........",
    ".........xxxxTTTTTTxxxx.........",
    ".......xxxxxxxxTTxxxxxxxx.......",
    ".....xxxxxxxxxxxxxxxxxxxxxx.....",
    "..xxxxxxxxxxxxxxxxxxxxxxxxxxxx..",
    ".....XXXXxxxxxxxxxxxxxxXXXX.....",
    ".......XXXXXXXXXXXXXXXXXX.......",
    ".........XXXXXXXXXXXXXX.........",
    "...........XXXXXXXXXX...........",
    "..............XXXX..............",
    "...............XX...............",
    "................................",
    "................................",
];

const COMPUTER_32: [&str; 32] = [
    "................................",
    ".....KKKKKKKKKKKKKKKKKKKKKK.....",
    "....KWWWWWWWWWWWWWWWWWWWWWaK....",
    "...KWWSSSSSSSSSSSSSSSSSSSSsaK...",
    "...KWSKKKKKKKKKKKKKKKKKKKKsaK...",
    "...KWSKddddddddddddddddddWsaK...",
    "...KWSKdCCTTTTTTTTTTTTTTTWsaK...",
    "...KWSKdCTKKKKKKKKKKKKKTTWsaK...",
    "...KWSKdCTKNNNNNNNNBBWKTTWsaK...",
    "...KWSKdCTKGGGGGGGGGGGKTTWsaK...",
    "...KWSKdCTKWWWWWWWWWWWKTTWsaK...",
    "...KWSKdCTKWWDDDDWWGWWKTTWsaK...",
    "...KWSKdCTKWWBBBBWWGWWKTTWsaK...",
    "...KWSKdCTKWWWWWWWWWWWKTTWsaK...",
    "...KWSKdCTKKKKKKKKKKKKKTTWsaK...",
    "...KWSKdTTTTTTTTTTTTTTTTTWsaK...",
    "...KWSKWWWWWWWWWWWWWWWWWWWsaK...",
    "...KWSsssssssssssssssssssssaK...",
    "...KWssdd.dd.dd.......gE.ssaK...",
    "....KaaaaaaaaaaaaaaaaaaaaaaK....",
    ".....KKKKKKKssssssssKKKKKKK.....",
    "...........KssaaaaasK...........",
    "...KKKKKKKKKssaaaaasKKKKKKKKK...",
    "..KWWWWSSSSSssaaaaasSSSSSSSaSK..",
    ".KWWWWWWWWWWWWWWWWWWWWWWWWWWWaK.",
    ".KWSsssssssssssssssssssssssssaK.",
    ".KWSsKKKKKKKssdd.dd.ddssKWWKsaK.",
    ".KWSsKddKddKssdd.dd.ddssKgEKsaK.",
    ".KWSsaaaaaaassssssssssssaaaaSaK.",
    ".KaaaaaaaaaaaaaaaaaaaaaaaaaaaaK.",
    "..KKKKKKKKKKKKKKKKKKKKKKKKKKKK..",
    "...KKK....................KKK...",
];

const RUN_PROMPT_32: [&str; 32] = [
    "................................",
    "................................",
    ".KKKKKKKKKKKKKKKKKKKKKKKKKK.....",
    ".KWWWWWWWWWWWWWWWWWWWWWWWDK.....",
    ".KWLNNNNNNNNNNNNBBBBBBGGGDK.....",
    ".KWLNWWWNWNNNNNNBBBBBBGKGDK.....",
    ".KWLNNNNNNNNNNNNBBBBBBGGGDK.....",
    ".KWLGGGGGGGGGGGGGGGGGGGGGDK.....",
    ".KWLGGdd.ddd.ddddGGGGGGGGDK.....",
    ".KWLGGGGGGGGGGGGGGGGGGGGGDK.....",
    ".KWLGGDDDDDDDDDDDDDDDDDGGDK.....",
    ".KWLGGDKKKKKKKKKKKKKKKWGGDK.....",
    ".KWLGGDKWWWWWWWWWWWWWWKGGDK.....",
    ".KWLGGDKWWNNWWWWWWWWWWKGGDK.....",
    ".KWLGGDKWWWNNWWWWWWWWKKGGDK.....",
    ".KWLGGDKWWNNWWNNNNWWKggYKKK.....",
    ".KWLGGDKWWWWWWWWWWWKggEEggYK....",
    ".KWLGGDWWWWWWWWWWWWKgEEEEEgYK...",
    ".KWLGGGGGGGGGGKKKKKKgEEEEEEEgK..",
    ".KWLGGWWWWWWWKYYYYggEEEEEEEEegK.",
    ".KWLGGWGGGGGDKggEEEEEEEEEEEEEEgK",
    ".KWLGGWGGDDGDKgEEEEEEEEEEEEEEEeK",
    ".KWLGGDDDDDDDKggEEEEEEEEEEEEEEeK",
    ".KDDDDDDDDDDDKOOggeEEEEEEEEEEeK.",
    ".KKKKKKKKKKKKK..KKKgeEEEEEEEeK..",
    "..................KgeEEEEEEeK...",
    "...................KgeEEEEeK....",
    "....................KgeeKKK.....",
    ".....................KKK........",
    "................................",
    "................................",
    "................................",
];

const CONSOLE_32: [&str; 32] = [
    "................................",
    "................................",
    ".KKKKKKKKKKKKKKKKKKKKKKKKKKKKKK.",
    ".KWWWWWWWWWWWWWWWWWWWWWWWWWWWDK.",
    ".KWLNNNNNNNNNNNNNNBBBBBGWGWGWDK.",
    ".KWLNWWNWWNNNNNNNNBBBBBGKGKGKDK.",
    ".KWLNNNNNNNNNNNNNNBBBBBGWGWGWDK.",
    ".KWLGGGGGGGGGGGGGGGGGGGGGGGGGDK.",
    ".KWLGDddddddddddddddddddddddWDK.",
    ".KWLGdKKKKKKKKKKKKKKKKKKKKKKWDK.",
    ".KWLGdKkkkkkkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkggkkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkkggkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkkkggkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkkggkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkggkkkWWWWWWkkkkkkkKWDK.",
    ".KWLGdKkkkkkkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkCCCCCCCkkLLLLLLkkkKWDK.",
    ".KWLGdKkkkkkkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkYYYYkGGGGGGGGGGkkkKWDK.",
    ".KWLGdKkkkkkkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkEEEEEEEkkWWWWWkkkkKWDK.",
    ".KWLGdKkkkkkkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKkkbbbbbkkGGGGGGGGkkkKWDK.",
    ".KWLGdKkkkkkkkkkkkkkkkkkkkkKWDK.",
    ".KWLGdKKKKKKKKKKKKKKKKKKKKKKWDK.",
    ".KWLGGWWWWWWWWWWWWWWWWWWWWWWWDK.",
    ".KWLGGGGGGGGGGGGGGGGGGGGGGGGGDK.",
    ".KDDDDDDDDDDDDDDDDDDDDDDDDDDDDK.",
    ".KKKKKKKKKKKKKKKKKKKKKKKKKKKKKK.",
    "................................",
    "................................",
];

const SYNTH_32: [&str; 32] = [
    "................................",
    ".............KK.................",
    "............KWWK.......BB.......",
    "...........KWLLK.........BB.....",
    ".........KKWLLyK....CC.....B....",
    "........KWWLGyyK......C.....B...",
    "..KKKKKKWLLGyyyK...C...C.....B..",
    ".KWWWWWGWLGKyyYK....C...C....B..",
    ".KWGGGGGWLGKyyYK..y..C..C.....B.",
    ".KWGGGGGWLGKyyYK...y.C...C....B.",
    ".KWGGGGGWLGKyyYK...y.C...C....B.",
    ".KWGGGGGWLGKyyYK..y..C..C.....B.",
    ".KDDDDDDWLGKyyYK....C...C....B..",
    "..KKKKKKDDLGyyyK...C...C.....B..",
    "........KDDLGyyK......C.....B...",
    ".........KKDDLyK....CC.....B....",
    "...........KDDDK.........BB.....",
    "..KKKKKKKKKKKKKKKKKKKKKKKKKKKK..",
    ".KWWWWWWWWWWWWWWWWWWWWWWWWWWWDK.",
    ".KWKWWWKWWWKWWWKWWWKWWWKWWWKWDK.",
    ".KWKWWKKWWKKWWWKWWKKWWKKWWKKWDK.",
    ".KWKWWKKWWKKWWWKWWKKWWKKWWKKWDK.",
    ".KWKWWKKWWKKWWWKWWKKWWKKWWKKWDK.",
    ".KWKWWKKWWKKWWWKWWKKWWKKWWKKWDK.",
    ".KWKWWddWWddWWWKWWddWWddWWddWDK.",
    ".KWKWWWKWWWKWWWKWWWKWWWKWWWKWDK.",
    ".KWKWWWKWWWKWWWKWWWKWWWKWWWKWDK.",
    ".KWKLLLKLLLKLLLKLLLKLLLKLLLKWDK.",
    ".KDDDDDDDDDDDDDDDDDDDDDDDDDDDDK.",
    "..KKKKKKKKKKKKKKKKKKKKKKKKKKKK..",
    "................................",
    "................................",
];

const SHADER_32: [&str; 32] = [
    "................................",
    "..KKKKKKKKKKKKKKKKKKKKKKKKKKKK..",
    ".KWWWWWWWWWWWWWWWWWWWWWWWWWWWaK.",
    ".KWSSSSSSSSSSSSSSSSSSSSSSSSSsaK.",
    ".KWSKKKKKKKKKKKKKKKKKKKKKKKKsaK.",
    ".KWSKddddddddddddddddddddddWsaK.",
    ".KWSKdRRqqYYEECCBBPPkkRRqqYWsaK.",
    ".KWSKdRqqYYEECCBBPPkkRRqqYYWsaK.",
    ".KWSKdqqYYEECCBBPPkkRRqqYYEWsaK.",
    ".KWSKdqYYEECCWWPPkkRRqqYYEEWsaK.",
    ".KWSKdYYEECCWWPPkkRRqqYYEECWsaK.",
    ".KWSKdYEECCBBPPkkRRqqYYEECCWsaK.",
    ".KWSKdEECCBBPPkkRRqqYYEECCBWsaK.",
    ".KWSKdECCBBPPkkRRqqYYEECCBBWsaK.",
    ".KWSKdCCBBPPkkWWqqYYEECCBBPWsaK.",
    ".KWSKdCBBPPkkWWqqYYEECCBBPPWsaK.",
    ".KWSKdBBPPkkRRqqYYEECCBBPPkWsaK.",
    ".KWSKdBPPkkRRqqYYEECCBBPPkkWsaK.",
    ".KWSKdPPkkRRqqYYEECCBBPPkkRWsaK.",
    ".KWSKWWWWWWWWWWWWWWWWWWWWWWWsaK.",
    ".KWSsssssssssssssssssssssssssaK.",
    ".KWsssdd.dd.dd.........gE.sssaK.",
    ".KaaaaaaaaaaaaaaaaaaaaaaaaaaaaK.",
    "..KKKKKKKKKKssssssssKKKKKKKKKK..",
    "...........KssaaaaasK...........",
    "..........KsssaaaaasSK..........",
    "......KKKKWWWWSSSSSSSaKKKK......",
    ".....KWWWWSSSSSSSSSSSSSSSaK.....",
    ".....KaaaaaaaaaaaaaaaaaaaaK.....",
    "......KKKKKKKKKKKKKKKKKKKK......",
    "................................",
    "................................",
];

const FOLDER_32: [&str; 32] = [
    "................................",
    "................................",
    "................................",
    "...KKKKKKKKKK...................",
    "..KWWWWWWWWWWK..................",
    ".KWYYYYYYYYYYyK.................",
    ".KWYYYYYYYYYYYKKKKKKKKKKKKKK....",
    ".KWYWWWWWWWWWWWWWWWWWWWWWWWyK...",
    ".KWYWWyyyyyyyyyyyyyyyyyyyyyOK...",
    ".KWYWWyWWWWWWWWWWWWWWWWWWyyOK...",
    ".KWYWWyWLLLLLLLLLLLLLLLLWyyOK...",
    ".KWYWWKKKKKKKKKKKKKKKKKKKKKKKKK.",
    ".KWYWWKWWWWWWWWWWWWWWWWWWWWWWYK.",
    ".KWYWWKWYYYYYYYYYYYYYYYYYYYYyOK.",
    ".KWYWWKWYYYYYYYYYYYYYYYYYYYYyOK.",
    ".KWYWWKWYYYYYYYYYYYYYYYYyyyyyOK.",
    ".KWYWWKWYYYYyyyyyyyyyyyyyyyyyOK.",
    ".KWYWWKWyyyyyyyyyyyyyyyyyyyyyOK.",
    ".KWYWWKWyyyyyyyyyyyyyyyyyyyyyOK.",
    ".KWYWWKWyyyyyyyyyyyyyyyyyyyyyOK.",
    ".KWYWWKWyyyyyyyyyyyyyyyyyyyyOOK.",
    ".KWYWWKWyyyyyyyyyyyyyyyyyyyOOOK.",
    ".KWYWWKWyyyyyyyyyyyyyyyyyyOOOOK.",
    ".KWYWWKWOOOOOOOOOOOOOOOOOOOOOOK.",
    ".KWYWWKOOOOOOOOOOOOOOOOOOOOOOOK.",
    "..KWWWKKKKKKKKKKKKKKKKKKKKKKKK..",
    "...KKKKKKKKKKKKKKKKKKKKKKKKKK...",
    "................................",
    "................................",
    "................................",
    "................................",
    "................................",
];

const APP_32: [&str; 32] = [
    "................................",
    "................................",
    "..KKKKKKKKKKKKKKKKKKKKKKKKKKKK..",
    "..KWWWWWWWWWWWWWWWWWWWWWWWWWDK..",
    "..KWLNNNNNNNNNNNNBBBBBGWGWGWDK..",
    "..KWLNWWNWNNNNNNNBBBBBGKGKGKDK..",
    "..KWLNNNNNNNNNNNNBBBBBGWGWGWDK..",
    "..KWLGGGGGGGGGGGGGGGGGGGGGGGDK..",
    "..KWLGGyyGGBBGGEEGGqRGGGGGGGDK..",
    "..KWLGGyOGGBNGGEEGGRRGGGGGGGDK..",
    "..KWLGGDDDDDDDDDDDDDDDDDDDGGDK..",
    "..KWLGGWWWWWWWWWWWWWWWWWWWGGDK..",
    "..KWLGGDDDDDDDDDDDDDDDDDDDWGDK..",
    "..KWLGGDKWWWWWKWWWWWWWWWWKWGDK..",
    "..KWLGGDKWBBBWKWWBBBBBBWWKWGDK..",
    "..KWLGGDKWGGGWKWWGGGGGGWWKWGDK..",
    "..KWLGGDKWTTTWKWWWWWWWWWWKWGDK..",
    "..KWLGGDKWGGGWKWWGGWWWWWWKWGDK..",
    "..KWLGGDKWyyWKWWGGBBWWEEWKWGDK..",
    "..KWLGGDKWGGGWKWWGGBBWWEEKWGDK..",
    "..KWLGGDKWDDDWKWWTTBBWWEEKWGDK..",
    "..KWLGGDKWWWWWKWWTTBBWWEEKWGDK..",
    "..KWLGGDKWWWWWKWWDDDDDDDDKWGDK..",
    "..KWLGGDWWWWWWWWWWWWWWWWWWWGDK..",
    "..KWLGGGGGGGGGGGGGGGGGGGGGGGDK..",
    "..KWLGGDDDDDDDDDDDDDDDDDDDWGDK..",
    "..KWLGGDGGGGGGGGGGGGGGGGGGWGDK..",
    "..KWLGGWWWWWWWWWWWWWWWWWWWWGDK..",
    "..KDDDDDDDDDDDDDDDDDDDDDDDDDDK..",
    "..KKKKKKKKKKKKKKKKKKKKKKKKKKKK..",
    "................................",
    "................................",
];

const THEME_32: [&str; 32] = [
    "................................",
    "..........................KKK...",
    ".........................KmmMK..",
    "........................KmmMMK..",
    ".......................KmmMMK...",
    "......................KmmMMK....",
    ".....................KmmMMK.....",
    ".......KKKKKKKKKKK..KmmMMK......",
    ".....KKWWWWWWWWWWWK.KmmMMK......",
    "....KWSSSSSSSSSSSSSKmmMMK.......",
    "...KWSSSqWRRssYYWSSKmmMK........",
    "..KWSSSqRRRRsYYYysKLLGK.........",
    "..KWSSSRRRRRsYYYYyKLDGK.........",
    ".KWSSSSsRRRrsyOOySKDGK..........",
    ".KWSSSSSSSSSSSSSSKCCK...........",
    ".KWSSSbWBBssssssKCBK............",
    ".KWSSSbBBBBsEEWKKBKKK...........",
    ".KWSSSBBBBBSEEEgKssSSaK.........",
    ".KWSSSSNNNNsEEEeKssSSsaK........",
    "..KWSSSSSSSSeeeeKSSSssaK........",
    "..KWSSSSSssssssssKKKssaK........",
    "...KWSSSSSSsssssK..KssaK........",
    "....KWSSSSSSSSSSK..KssaK........",
    ".....KWSSSSSSSSSK..KssaK........",
    "......KKaaaaaaaaKKKKaaK.........",
    "........KKKKKKKKKKKKKK..........",
    "................................",
    "................................",
    "................................",
    "................................",
    "................................",
    "................................",
];

const INFO_32: [&str; 32] = [
    "................................",
    "................................",
    "..........KKKKKKKKKKKK..........",
    ".......KKKbbbbbbbbbbbbKKK.......",
    ".....KKbbWWWWWWWWBBBBBBBBKK.....",
    "....KbWWbbbbbbBBBBBBBBBBBBBK....",
    "...KbWbbbBBBBBBBBBBBBBBBBBNBK...",
    "..KbWbbBBBBBBBWWWWBBBBBBBBNNBK..",
    "..KbWbBBBBBBBBWWWWnBBBBBBBNNBK..",
    ".KbWbbBBBBBBBBWWWWnBBBBBBBBNNBK.",
    ".KbWbBBBBBBBBBWWWWnBBBBBBBBNNBK.",
    ".KbWbBBBBBBBBBBnnnnBBBBBBBBNNBK.",
    "KbWbBBBBBBBBBBBBBBBBBBBBBBBBNNBK",
    "KbWbBBBBBBBBWWWWWWBBBBBBBBBBNNBK",
    "KbWbBBBBBBBBWWWWWWnBBBBBBBBBNNBK",
    "KbWbBBBBBBBBnnWWWWnBBBBBBBBBNNBK",
    "KbWbBBBBBBBBBBWWWWnBBBBBBBBBNNBK",
    "KbWbBBBBBBBBBBWWWWnBBBBBBBBBNNBK",
    "KbWbBBBBBBBBBBWWWWnBBBBBBBBBNNBK",
    "KbWbBBBBBBBBBBWWWWnBBBBBBBBBNNBK",
    ".KbWbBBBBBBBBBWWWWnBBBBBBBBNNBK.",
    ".KbWbBBBBBBBBBWWWWnBBBBBBBBNNBK.",
    ".KbWbbBBBBBBWWWWWWWWBBBBBBBNNBK.",
    "..KbWbBBBBBBWWWWWWWWnBBBBBNNBK..",
    "..KbWbbBBBBBBnnnnnnnnBBBBNNNBK..",
    "...KbWBBBBBBBBBBBBBBBBBBNNNNK...",
    "....KBBBBBBBBBBBBBBBBBBNNNNK....",
    ".....KKBBBBBBBBBBBBNNNNNNKK.....",
    ".......KKKNNNNNNNNNNNNKKK.......",
    "..........KKKKKKKKKKKK..........",
    "................................",
    "................................",
];

pub fn draw_icon_16(fb: &mut Framebuffer, x: i32, y: i32, kind: IconKind) {
    if draw_pack(fb, x, y, kind, 16) {
        return;
    }
    let sprite = match kind {
        IconKind::KuiLogo => &KUI_LOGO_16,
        IconKind::Computer => &COMPUTER_16,
        IconKind::RunPrompt => &RUN_PROMPT_16,
        IconKind::Console => &CONSOLE_16,
        IconKind::Synth => &SYNTH_16,
        IconKind::Shader => &SHADER_16,
        IconKind::Folder => &FOLDER_16,
        IconKind::App => &APP_16,
        IconKind::Theme => &THEME_16,
        IconKind::Info => &INFO_16,
        IconKind::OpenUi | IconKind::Events => &CONSOLE_16,
        IconKind::Linux | IconKind::Stopwatch => &APP_16,
        IconKind::Watch | IconKind::Power | IconKind::Gateway | IconKind::LinkUp | IconKind::LinkDown | IconKind::Activity => &COMPUTER_16,
        IconKind::Speaker | IconKind::Muted => &SYNTH_16,
        _ => &APP_16,
    };
    blit_sprite(fb, x, y, sprite);
}

pub fn draw_icon_32(fb: &mut Framebuffer, x: i32, y: i32, kind: IconKind) {
    if draw_pack(fb, x, y, kind, 32) {
        return;
    }
    let sprite = match kind {
        IconKind::KuiLogo => &KUI_LOGO_32,
        IconKind::Computer => &COMPUTER_32,
        IconKind::RunPrompt => &RUN_PROMPT_32,
        IconKind::Console => &CONSOLE_32,
        IconKind::Synth => &SYNTH_32,
        IconKind::Shader => &SHADER_32,
        IconKind::Folder => &FOLDER_32,
        IconKind::App => &APP_32,
        IconKind::Theme => &THEME_32,
        IconKind::Info => &INFO_32,
        IconKind::OpenUi | IconKind::Events => &CONSOLE_32,
        IconKind::Linux | IconKind::Stopwatch => &APP_32,
        IconKind::Watch | IconKind::Power | IconKind::Gateway | IconKind::LinkUp | IconKind::LinkDown | IconKind::Activity => &COMPUTER_32,
        IconKind::Speaker | IconKind::Muted => &SYNTH_32,
        _ => &APP_32,
    };
    blit_sprite(fb, x, y, sprite);
}

// ============================================================================
// AUTHENTIC WINDOWS 95 16x16 SYSTEM TRAY ICONS
// ============================================================================

/// Classic Windows 95 dual-monitor network / dial-up link system tray icon (16x16).
/// Screens glow bright green (`#00E000`) when `connected`, or warm amber (`#E6A817`) when waiting.
pub fn draw_tray_link(fb: &mut Framebuffer, x: i32, y: i32, connected: bool) {
    if draw_pack(fb, x, y, if connected { IconKind::LinkUp } else { IconKind::LinkDown }, 16) {
        return;
    }
    // Two overlapping miniature CRT monitors connected by a dark cable.
    // '1' = screen highlight glint, '2' = main screen glow, '3' = lower screen shade.
    const TRAY_LINK: [&str; 16] = [
        ".KKKKKKKK.......",
        "KWWWWWWWaK......",
        "KWK1222KaK......",
        "KWK2222KaK......",
        "KWK3333KaK......",
        "KWKKKKKKaK......",
        ".KKKaaKKK.......",
        "..KaaaaKKKKKKKK.",
        "..K.K.KWWWWWWWaK",
        "..K.K.KWK1222KaK",
        "..K.K.KWK2222KaK",
        "..KKK.KWK3333KaK",
        "....KKKWKKKKKKaK",
        ".......KKKaaKKK.",
        "........KaaaaK..",
        ".......KKKKKKKK.",
    ];

    let (glint, glow, shade) = if connected {
        (0x90FF90, 0x00E000, 0x009C18)
    } else {
        (0xFFE278, 0xE6A817, 0xA87008)
    };

    for (ry, row) in TRAY_LINK.iter().enumerate() {
        let py = y + ry as i32;
        for (rx, &b) in row.as_bytes().iter().enumerate() {
            let col = match b {
                b'1' => Some(glint),
                b'2' => Some(glow),
                b'3' => Some(shade),
                other => palette_color(other),
            };
            if let Some(c) = col {
                fb.put_pixel(x + rx as i32, py, c);
            }
        }
    }
}

/// Classic Windows 95 speaker system tray icon (16x16).
/// Shows crisp sound-wave arcs when `enabled` (brighter/vivid when `playing`),
/// or a bold crimson diagonal mute slash when `!enabled`.
pub fn draw_tray_speaker(fb: &mut Framebuffer, x: i32, y: i32, enabled: bool, playing: bool) {
    if draw_pack(fb, x, y, if enabled { IconKind::Speaker } else { IconKind::Muted }, 16) {
        if enabled && playing {
            fb.fill_rect(x + 13, y + 13, 2, 2, 0x00885a);
        }
        return;
    }
    // Base Win95 grey/gold speaker horn on left half (cols 1..=9).
    const SPEAKER_ACTIVE: [&str; 16] = [
        "................",
        ".......KK.......",
        "......KWWK......",
        ".....KWLyyK.....",
        "....KWLyyyK.....",
        ".KKKKLGyyyK.....",
        "KWWWGLGyyYK.....",
        "KWGGGLGyyYK.....",
        "KWGGGLGyyYK.....",
        "KDDDGLGyyYK.....",
        ".KKKKDGyyyK.....",
        "....KDDyyyK.....",
        ".....KDDyyK.....",
        "......KDDK......",
        ".......KK.......",
        "................",
    ];

    const SPEAKER_MUTED: [&str; 16] = [
        "................",
        ".......KK.......",
        "......KLLK......",
        ".....KLGGGK.....",
        "....KLGGGGK.....",
        ".KKKKLGGGGK.....",
        "KLLLGLGGGGK.....",
        "KGGGGLGGGGK.....",
        "KGGGGLGGGGK.....",
        "KDDDGLGGGGK.....",
        ".KKKKDGGGGK.....",
        "....KDDGGGK.....",
        ".....KDDGGK.....",
        "......KDDK......",
        ".......KK.......",
        "................",
    ];

    blit_sprite(
        fb,
        x,
        y,
        if enabled {
            &SPEAKER_ACTIVE
        } else {
            &SPEAKER_MUTED
        },
    );

    if enabled {
        // Sound wave arcs to the right of the horn (cols 11..=15)
        let (arc1, arc2) = if playing {
            (0x00C838, 0x1084D0)
        } else {
            (0x000080, 0x505050)
        };

        // Inner arc
        fb.put_pixel(x + 11, y + 5, arc1);
        fb.put_pixel(x + 12, y + 6, arc1);
        fb.put_pixel(x + 12, y + 7, arc1);
        fb.put_pixel(x + 12, y + 8, arc1);
        fb.put_pixel(x + 12, y + 9, arc1);
        fb.put_pixel(x + 11, y + 10, arc1);

        // Outer arc
        fb.put_pixel(x + 13, y + 3, arc2);
        fb.put_pixel(x + 14, y + 4, arc2);
        fb.put_pixel(x + 14, y + 5, arc2);
        fb.put_pixel(x + 15, y + 6, arc2);
        fb.put_pixel(x + 15, y + 7, arc2);
        fb.put_pixel(x + 15, y + 8, arc2);
        fb.put_pixel(x + 15, y + 9, arc2);
        fb.put_pixel(x + 14, y + 10, arc2);
        fb.put_pixel(x + 14, y + 11, arc2);
        fb.put_pixel(x + 13, y + 12, arc2);

        if playing {
            // Subtle inner bright glint when actively playing audio
            fb.put_pixel(x + 11, y + 7, 0x78FA8E);
            fb.put_pixel(x + 11, y + 8, 0x78FA8E);
        }
    } else {
        // Crisp 2px crimson mute diagonal slash with subtle dark backing
        for i in 2..=13 {
            fb.put_pixel(x + i, y + i + 1, 0x600808);
            fb.put_pixel(x + i, y + i, 0xD82020);
            fb.put_pixel(x + i + 1, y + i, 0xD82020);
        }
    }
}

/// Classic Windows 95 Task-Manager-style recessed 14x14 activity meter tray icon (16x16).
/// Renders a dark sunken scope box with 4 segmented glowing green bar-graph columns.
pub fn draw_tray_meter(fb: &mut Framebuffer, x: i32, y: i32, level_0_to_4: usize) {
    if draw_pack(fb, x, y, IconKind::Activity, 16) {
        for col in 0..level_0_to_4.min(4) {
            fb.fill_rect(x + 2 + 3 * col as i32, y + 13, 2, 2, 0x55db91);
        }
        return;
    }
    let bx = x + 1;
    let by = y + 1;
    let bw = 14;
    let bh = 14;

    // 1px sunken Win95 inset border around the 14x14 box
    fb.fill_rect(bx, by, bw - 1, 1, 0x808080);
    fb.fill_rect(bx, by, 1, bh - 1, 0x808080);
    fb.fill_rect(bx, by + bh - 1, bw, 1, 0xFFFFFF);
    fb.fill_rect(bx + bw - 1, by, 1, bh, 0xFFFFFF);

    // Dark oscilloscope interior (12x12)
    fb.fill_rect(bx + 1, by + 1, bw - 2, bh - 2, 0x001400);

    // Column heights (in segments 0..=5) for levels 0..=4
    let heights: [usize; 4] = match level_0_to_4.min(4) {
        0 => [1, 0, 0, 0],
        1 => [2, 1, 0, 0],
        2 => [3, 2, 2, 1],
        3 => [4, 3, 4, 2],
        _ => [5, 4, 5, 4],
    };

    const DIM_SEG: u32 = 0x004414;
    const LIT_SEG: u32 = 0x00E038;
    const PEAK_SEG: u32 = 0x80FF68;

    // 4 vertical 2px columns spaced by 1px inside the 12x12 well
    for (col_idx, &h) in heights.iter().enumerate() {
        let cx = bx + 1 + (col_idx as i32) * 3;
        for seg in 0..5usize {
            let sy = by + 11 - (seg as i32) * 2;
            let color = if seg < h {
                if seg == 4 {
                    PEAK_SEG
                } else {
                    LIT_SEG
                }
            } else {
                DIM_SEG
            };
            fb.put_pixel(cx, sy, color);
            fb.put_pixel(cx + 1, sy, color);
        }
    }
}
