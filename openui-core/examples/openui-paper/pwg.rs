//! PWG 5102.4, page header and row compression. Match CUPS's
//! cupsRasterInitPWGHeader for one-sided sgray_8 at 600 dpi.
use super::{font, Band, Sheet};
use alloc::{string::String, vec, vec::Vec};

const DPI: usize = 600;
const HEADER: usize = 1796;

#[derive(Clone, Copy)]
pub struct Media {
    pub name: &'static str,
    // PWG media dimensions in hundredths of a millimetre.
    w: usize,
    h: usize,
}

impl Media {
    pub const LETTER: Self = Self {
        name: "na_letter_8.5x11in",
        w: 21590,
        h: 27940,
    };
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "letter" => Ok(Self::LETTER),
            "a4" => Ok(Self {
                name: "iso_a4_210x297mm",
                w: 21000,
                h: 29700,
            }),
            "a5" => Ok(Self {
                name: "iso_a5_148x210mm",
                w: 14800,
                h: 21000,
            }),
            _ => Err("expected letter, a4 or a5".into()),
        }
    }
    pub fn width(self) -> usize {
        self.w * DPI / 2540
    }
    pub fn height(self) -> usize {
        self.h * DPI / 2540
    }
}

fn header(media: Media) -> Vec<u8> {
    let mut out = vec![0; 4 + HEADER];
    out[..4].copy_from_slice(b"RaS2");
    let h = &mut out[4..];
    h[..9].copy_from_slice(b"PwgRaster");
    let (w, height) = (media.w * 72 / 2540, media.h * 72 / 2540);
    for (at, value) in [
        (276, DPI),
        (280, DPI), // HWResolution
        (292, w),
        (296, height),
        (352, w),
        (356, height), // bounding box and page in points
        (372, media.width()),
        (376, media.height()),
        (384, 8),
        (388, 8),
        (392, media.width()), // bits per color/pixel and row bytes
        (400, 18),
        (420, 1), // sGray, one component
        (452, 1),
        (456, 1),
        (460, 1),
        (480, 0xffffff), // pages, transforms, alternate primary
    ] {
        h[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
    }
    h[1732..1732 + media.name.len()].copy_from_slice(media.name.as_bytes());
    out
}

// Each output band has 1..256 identical lines. A repeated-pixel packet
// encodes 1..128 samples, including singletons, so literals aren't needed.
fn band(out: &mut Vec<u8>, row: &[u8], mut lines: usize) {
    while lines > 0 {
        let count = lines.min(256);
        out.push((count - 1) as u8);
        lines -= count;
        let mut start = 0;
        while start < row.len() {
            let mut end = start + 1;
            while end < row.len() && end - start < 128 && row[end] == row[start] {
                end += 1;
            }
            out.extend_from_slice(&[(end - start - 1) as u8, row[start]]);
            start = end;
        }
    }
}

pub fn encode(page: &Sheet, media: Media) -> Vec<u8> {
    let mut out = header(media);
    let mut row = vec![255; page.width];
    let mut cursor = 0;
    for item in &page.bands {
        let y = match item {
            Band::Rule { y, .. } | Band::Text { y, .. } => *y,
        };
        row.fill(255);
        band(&mut out, &row, y - cursor);
        match item {
            Band::Rule { x, width, .. } => {
                row[*x..x + width].fill(0);
                band(&mut out, &row, 6);
                cursor = y + 6;
            }
            Band::Text { x, scale, text, .. } => {
                for gy in 0..font::CHAR_H as usize {
                    row.fill(255);
                    let mut dx = *x;
                    for ch in text.chars() {
                        let bits = font::glyph_16(ch)[gy];
                        for bit in 0..font::CHAR_W {
                            if bits & (0x80 >> bit) != 0 {
                                row[dx..dx + scale].fill(0);
                            }
                            dx += scale;
                        }
                    }
                    band(&mut out, &row, *scale);
                }
                cursor = y + scale * font::CHAR_H as usize;
            }
        }
    }
    row.fill(255);
    band(&mut out, &row, page.height - cursor);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    const SAMPLE: &str = include_str!("receipt.oui");

    #[test]
    fn header_and_one_page_of_pixels() {
        for (name, w, h) in [
            ("letter", 5100, 6600),
            ("a4", 4960, 7015),
            ("a5", 3496, 4960),
        ] {
            let media = Media::parse(name).unwrap();
            let page = Sheet::layout(SAMPLE, "KUI7V2PM", media).unwrap();
            let file = encode(&page, media);
            assert_eq!(&file[..13], b"RaS2PwgRaster");
            let field = |i: usize| u32::from_be_bytes(file[4 + i..8 + i].try_into().unwrap());
            assert_eq!((field(276), field(280)), (600, 600));
            assert_eq!((field(372), field(376)), (w, h));
            assert_eq!((field(384), field(388), field(392)), (8, 8, w));
            assert_eq!((field(396), field(400), field(420)), (0, 18, 1));
            assert_eq!(field(452), 1);
            assert!(file[1736..1800].starts_with(media.name.as_bytes()));

            // Decode the repeated-pixel subset independently of the band writer.
            let mut bytes = file[1800..].iter().copied();
            let mut rows = 0;
            let mut digest = Sha256::new();
            while let Some(repeats) = bytes.next() {
                let mut row = Vec::new();
                while row.len() < w as usize {
                    let n = bytes.next().unwrap();
                    let pixel = bytes.next().unwrap();
                    assert!(n < 128 && matches!(pixel, 0 | 255));
                    row.resize(row.len() + 1 + n as usize, pixel);
                }
                assert_eq!(row.len(), w as usize);
                rows += 1 + u32::from(repeats);
                if name == "letter" {
                    for _ in 0..=repeats {
                        digest.update(&row);
                    }
                }
            }
            assert_eq!(rows, h);
            if name == "letter" {
                // SHA-256 of all 33,660,000 samples read back with libcups.
                assert_eq!(
                    format!("{:x}", digest.finalize()),
                    "c0cf1c2e679dbbe335a65f01ca36dc8d79f3ae5aa97fb3216e25ec56ff5d2fc0"
                );
            }
        }
    }

    #[test]
    fn receipt_snapshot() {
        let sheet = Sheet::layout(SAMPLE, "KUI7V2PM", Media::LETTER).unwrap();
        let lines: Vec<_> = sheet
            .bands
            .iter()
            .map(|b| match b {
                Band::Text { y, text, .. } => {
                    (*y, text.split_whitespace().collect::<Vec<_>>().join(" "))
                }
                Band::Rule { y, .. } => (*y, "---".into()),
            })
            .collect();
        assert_eq!(
            lines,
            [
                (300, "kui / SESSION RECEIPT"),
                (440, "---"),
                (480, "Practice log"),
                (692, "Movement session"),
                (848, "---"),
                (888, "Drill Wall jumps"),
                (1020, "Sets 5"),
                (1152, "Reps per set 8"),
                (1284, "Total reps 40"),
                (1440, "---"),
                (1480, "Next time: hold each landing for two seconds."),
                (1700, "---"),
                (1740, "SESSION CODE"),
                (1872, "KUI7V2PM"),
                (2492, "---")
            ]
            .map(|(y, s)| (y, s.to_owned()))
        );
    }

    #[test]
    fn refuses_invalid_codes_and_overflow_before_submission() {
        for code in ["SHORT", "NOTVALID1", "12345678", "AABBé22"] {
            assert!(Sheet::layout(SAMPLE, code, Media::LETTER).is_err());
        }
        let long = format!("root = Text(\"{}\")", "word ".repeat(800));
        assert!(Sheet::layout(&long, "KUI7V2PM", Media::LETTER).is_err());
        assert!(
            Sheet::layout("root=Button(\"Go\", @Reset($x))", "KUI7V2PM", Media::LETTER).is_err()
        );
    }
}
