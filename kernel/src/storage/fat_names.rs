//! FAT directory names shared by the read-only import and Xenon readers.
use alloc::{string::String, vec::Vec};

pub(crate) fn word(b: &[u8], n: usize) -> u16 {
    u16::from_le_bytes([b[n], b[n + 1]])
}

// Long entries precede the alias in reverse ordinal order. Trust them only
// when the complete chain is present and its checksum matches the alias.
#[derive(Default)]
pub(crate) struct LongName<const SLOTS: u8> {
    expected: u8,
    checksum: u8,
    units: Vec<u16>,
}
impl<const SLOTS: u8> LongName<SLOTS> {
    pub(crate) fn part(&mut self, e: &[u8]) {
        let ordinal = e[0] & 0x3f;
        if e[0] & 0x40 != 0 && (1..=SLOTS).contains(&ordinal) {
            self.expected = ordinal;
            self.checksum = e[13];
            self.units = alloc::vec![0xffff; 13 * ordinal as usize];
        }
        if e[0] & 0x80 != 0
            || ordinal == 0
            || ordinal != self.expected
            || e[12] != 0
            || e[13] != self.checksum
            || word(e, 26) != 0
        {
            *self = Self::default();
            return;
        }
        self.expected -= 1;
        for (i, offset) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]
            .into_iter()
            .enumerate()
        {
            self.units[self.expected as usize * 13 + i] = word(e, offset);
        }
    }
    pub(crate) fn finish(self, item: &[u8]) -> Option<String> {
        let checksum = item[..11]
            .iter()
            .fold(0u8, |c, &b| c.rotate_right(1).wrapping_add(b));
        if self.expected != 0 || self.units.is_empty() || self.checksum != checksum {
            return None;
        }
        let n = self
            .units
            .iter()
            .position(|&u| u == 0)
            .unwrap_or(self.units.len());
        if self.units.iter().skip(n + 1).any(|&u| u != 0xffff) || self.units[..n].contains(&0xffff)
        {
            return None;
        }
        let name = String::from_utf16(&self.units[..n]).ok()?;
        (n <= 255 && valid(&name)).then_some(name)
    }
}
fn valid(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
}
pub(crate) fn short_name(item: &[u8]) -> Option<String> {
    let short = core::str::from_utf8(&item[..11]).ok()?;
    if !short.is_ascii() {
        return None;
    }
    let mut name = short[..8].trim_end_matches(' ').to_ascii_lowercase();
    let ext = short[8..].trim_end_matches(' ');
    if !ext.is_empty() {
        name.push('.');
        name.push_str(&ext.to_ascii_lowercase())
    }
    valid(&name).then_some(name)
}
