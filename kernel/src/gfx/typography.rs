//! Small grayscale UI atlases with pixel advances and baseline-relative masks.

use super::font::{CHAR_H, CHAR_W};

const REGULAR: &[u8] = include_bytes!("../../../assets/fonts/helvetica/regular.atlas");
const SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/helvetica/bold.atlas");
const WAT_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/wat/sans-regular.atlas");
const WAT_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/wat/sans-semibold.atlas");
const WAT_TITLE: &[u8] = include_bytes!("../../../assets/fonts/wat/sans-title.atlas");
const WAT_MONO_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/wat/mono-regular.atlas");
const WAT_MONO_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/wat/mono-semibold.atlas");
const HEADER: usize = 4;
const RECORD: usize = 9;
const ASCII_COUNT: usize = 95;
const _: () = assert!(REGULAR[3] as i32 == CHAR_H && SEMIBOLD[3] as i32 == CHAR_H);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextFace {
    #[default]
    Bitmap,
    Compact,
    Terminal,
    Wat,
    WatTitle,
    WatMono,
}

pub(super) struct Glyph {
    pub pixels: &'static [u8],
    pub width: i32,
    pub height: i32,
    pub left: i32,
    pub top: i32,
    pub advance: i32,
}

fn number(bytes: &[u8]) -> usize {
    usize::from(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn record(atlas: &[u8], index: usize) -> &[u8] {
    let start = HEADER + index * RECORD;
    &atlas[start..start + RECORD]
}

fn glyph_record(atlas: &[u8], ch: char) -> &[u8] {
    let code = ch as usize;
    if (' '..='~').contains(&ch) {
        return record(atlas, code - usize::from(b' '));
    }
    for index in ASCII_COUNT..number(atlas) {
        let candidate = record(atlas, index);
        if number(candidate) == code {
            return candidate;
        }
    }
    record(atlas, usize::from(b'?' - b' '))
}

fn atlas(semibold: bool) -> &'static [u8] {
    if semibold {
        SEMIBOLD
    } else {
        REGULAR
    }
}

pub(super) fn glyph(face: TextFace, ch: char, semibold: bool) -> Glyph {
    let atlas = match face {
        TextFace::Wat => {
            if semibold { WAT_SEMIBOLD } else { WAT_REGULAR }
        }
        TextFace::WatTitle => WAT_TITLE,
        TextFace::WatMono => {
            if semibold { WAT_MONO_SEMIBOLD } else { WAT_MONO_REGULAR }
        }
        _ => atlas(semibold),
    };
    let record = glyph_record(atlas, ch);
    let start = HEADER + number(atlas) * RECORD + number(&record[2..]);
    let width = usize::from(record[4]);
    let height = usize::from(record[5]);
    Glyph {
        pixels: &atlas[start..start + width * height],
        width: width as i32,
        height: height as i32,
        left: i32::from(record[6] as i8),
        top: i32::from(atlas[2]) + i32::from(record[7] as i8),
        advance: i32::from(record[8]),
    }
}

impl TextFace {
    pub fn line_height(self) -> i32 {
        match self {
            Self::Bitmap | Self::Terminal => CHAR_H,
            Self::Compact => i32::from(REGULAR[3]),
            Self::Wat => i32::from(WAT_REGULAR[3]),
            Self::WatTitle => i32::from(WAT_TITLE[3]),
            Self::WatMono => i32::from(WAT_MONO_REGULAR[3]),
        }
    }

    pub fn center_line(self, y: i32, height: i32) -> i32 {
        y + (height - self.line_height()) / 2
    }

    pub fn advance(self, ch: char, semibold: bool) -> i32 {
        match self {
            Self::Bitmap | Self::Terminal => CHAR_W,
            Self::Compact => i32::from(glyph_record(atlas(semibold), ch)[8]),
            Self::Wat | Self::WatTitle | Self::WatMono => {
                i32::from(glyph_record(
                    match self {
                        Self::Wat => {
                            if semibold { WAT_SEMIBOLD } else { WAT_REGULAR }
                        }
                        Self::WatTitle => WAT_TITLE,
                        Self::WatMono => {
                            if semibold { WAT_MONO_SEMIBOLD } else { WAT_MONO_REGULAR }
                        }
                        _ => unreachable!(),
                    },
                    ch,
                )[8])
            }
        }
    }

    pub fn measure(self, text: &str, semibold: bool) -> i32 {
        text.chars()
            .take_while(|&ch| ch != '\n')
            .map(|ch| self.advance(ch, semibold))
            .sum()
    }

    /// Largest integer scale up to `preferred` whose measured line fits `width`.
    pub fn fitting_scale(self, text: &str, width: i32, preferred: i32) -> i32 {
        if self == Self::Compact { return 1; }
        let mut scale = preferred.max(1);
        while scale > 1 && self.measure(text, false).saturating_mul(scale) > width {
            scale -= 1;
        }
        scale
    }

    pub fn fitting_prefix(self, text: &str, width: i32, semibold: bool) -> usize {
        let mut used = 0;
        for (index, ch) in text.char_indices() {
            used += self.advance(ch, semibold);
            if ch == '\n' || used > width {
                return index;
            }
        }
        text.len()
    }

    /// Return the UTF-8 boundary closest to the pointer in the unscrolled line.
    pub fn index_at(self, text: &str, x: i32) -> usize {
        let mut start = 0;
        for (index, ch) in text.char_indices() {
            let advance = self.advance(ch, false);
            if x - start < (advance + 1) / 2 {
                return index;
            }
            start += advance;
        }
        text.len()
    }
}

pub(super) fn terminal_glyph(ch: char, bold: bool) -> Glyph {
    let cells: &[u8; 95 * 128] = if bold {
        include_bytes!("../../../assets/fonts/terminus/bold.atlas")
    } else {
        include_bytes!("../../../assets/fonts/terminus/regular.atlas")
    };
    let code = if (' '..='~').contains(&ch) { ch } else { '?' };
    let start = (code as usize - 32) * 128;
    Glyph {
        pixels: &cells[start..start + 128],
        width: 8, height: 16, left: 0, top: 0, advance: 8,
    }
}
