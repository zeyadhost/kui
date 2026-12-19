//! Read-only USTAR mount. Resolve hard links to earlier regular entries so
//! all applets can share a single, immutable copy of the BusyBox executable.
use alloc::{string::String, vec::Vec};

pub(crate) const MAX_EXECUTABLE_BYTES: usize = 8 * 1024 * 1024;
fn octal(field: &[u8]) -> Option<usize> {
    usize::from_str_radix(
        core::str::from_utf8(field).ok()?.trim_matches([' ', '\0']),
        8,
    )
    .ok()
}
fn name(field: &[u8]) -> Option<&str> {
    let raw = field.split(|&b| b == 0).next()?;
    if !(1..=64).contains(&raw.len())
        || raw.starts_with(b".")
        || !raw
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
    {
        return None;
    }
    core::str::from_utf8(raw).ok()
}
pub fn mount(mut tar: &'static [u8]) -> Option<Vec<(String, &'static [u8])>> {
    let mut files: Vec<(String, &'static [u8])> = Vec::new();
    loop {
        let h = tar.get(..512)?;
        if h.iter().all(|&b| b == 0) {
            return (tar.len() >= 1024 && tar.iter().all(|&b| b == 0) && !files.is_empty())
                .then_some(files);
        }
        let sum = h[..148]
            .iter()
            .chain(&h[156..])
            .map(|&v| v as usize)
            .sum::<usize>()
            + 8 * 32;
        if files.len() >= 256
            || &h[257..263] != b"ustar\0"
            || h[345] != 0
            || octal(&h[148..156])? != sum
            || octal(&h[100..108])? & 0o111 == 0
        {
            return None;
        }
        let path = name(&h[..100])?;
        if files.iter().any(|(p, _)| p == path) {
            return None;
        }
        let n = octal(&h[124..136])?;
        tar = &tar[512..];
        let data = match h[156] {
            b'0' | 0
                if n <= MAX_EXECUTABLE_BYTES && tar.get(..n)?.starts_with(b"\x7fELF\x02\x01") =>
            {
                tar.get(..n)?
            }
            b'1' if n == 0 => {
                let target = name(&h[157..257])?;
                files.iter().find(|(p, _)| p == target)?.1
            }
            _ => return None,
        };
        files.push((String::from(path), data));
        tar = tar.get(n.next_multiple_of(512)..)?;
    }
}
