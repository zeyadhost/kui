//! Private descriptor table for one process. Input is a bounded snapshot.
//! Only explicit close submits a buffered output file to the journal.
use super::super::{fat32::MAX_FILE, usb_browser::Browser};
use alloc::{string::String, vec::Vec};

const FIRST: usize = 3;
const CREATE_EXCLUSIVE: u64 = 0xc1; // O_WRONLY | O_CREAT | O_EXCL

#[derive(Default)]
pub struct Files {
    slots: [Option<File>; 8],
}

enum File {
    Input {
        bytes: Vec<u8>,
        pos: usize,
    },
    Output {
        name: String,
        bytes: Vec<u8>,
        error: Option<i64>,
    },
}

// The FAT32 browser reports text to the terminal. Unknown failures are EIO.
fn errno(message: &str) -> i64 {
    // Keep these comparisons bytewise. Xenon's interpreter lacks the
    // vcmpequb. instruction emitted for constant string match arms.
    const ERRORS: &[(&str, i64)] = &[
        ("File or folder not found", -2),
        ("File already exists", -17),
        ("Not a folder", -20),
        ("That is a folder", -21),
        (
            "Use a simple ASCII filename up to 80 characters, without a path",
            -22,
        ),
        ("File exceeds the 64 KiB read limit", -27),
        ("No free space for a safe copy", -28),
        ("No room for another name in KUI_DATA", -28),
        ("Read-only disk", -30),
        ("USB path is too long", -36),
    ];
    ERRORS
        .iter()
        .find(|(text, _)| message.bytes().eq(text.bytes()))
        .map_or(-5, |&(_, code)| code)
}

impl Files {
    pub fn open(&mut self, browser: &mut Browser, path: &str, flags: u64) -> Result<i64, i64> {
        if path.len() > 1024 {
            return Err(-36);
        }
        if path.is_empty() || path.chars().any(char::is_control) || path.contains('\\') {
            return Err(-22);
        }
        let index = self.slots.iter().position(Option::is_none).ok_or(-24)?;
        let file = match flags {
            0 => File::Input {
                bytes: browser.read_file(path).map_err(errno)?,
                pos: 0,
            },
            CREATE_EXCLUSIVE => {
                let name = path.strip_prefix('/').unwrap_or(path);
                if self.slots.iter().flatten().any(|file| {
                    matches!(file, File::Output { name: other, .. } if other.eq_ignore_ascii_case(name))
                }) {
                    return Err(-17);
                }
                browser.check_create(name).map_err(errno)?;
                File::Output {
                    name: name.into(),
                    bytes: Vec::new(),
                    error: None,
                }
            }
            _ => return Err(-22),
        };
        self.slots[index] = Some(file);
        Ok((FIRST + index) as i64)
    }

    fn slot(&mut self, fd: u64) -> Result<&mut Option<File>, i64> {
        let index = usize::try_from(fd)
            .ok()
            .and_then(|n| n.checked_sub(FIRST))
            .ok_or(-9)?;
        self.slots.get_mut(index).ok_or(-9)
    }

    pub fn read(&mut self, fd: u64, dst: &mut [u8]) -> Result<i64, i64> {
        let Some(File::Input { bytes, pos }) = self.slot(fd)? else {
            return Err(-9);
        };
        let n = dst.len().min(bytes.len() - *pos);
        dst[..n].copy_from_slice(&bytes[*pos..*pos + n]);
        *pos += n;
        Ok(n as i64)
    }

    pub fn write(&mut self, fd: u64, src: &[u8]) -> Result<i64, i64> {
        let Some(File::Output { bytes, error, .. }) = self.slot(fd)? else {
            return Err(-9);
        };
        // A failed append must never publish a truncated prefix at close.
        if let Some(code) = *error {
            return Err(code);
        }
        if src.len() > MAX_FILE - bytes.len() {
            *error = Some(-27);
            return Err(-27);
        }
        if bytes.try_reserve(src.len()).is_err() {
            *error = Some(-12);
            return Err(-12);
        }
        bytes.extend_from_slice(src);
        Ok(src.len() as i64)
    }

    pub fn close(&mut self, browser: &mut Browser, fd: u64) -> Result<i64, i64> {
        // Always release the slot, even if the medium fails during commit.
        if let File::Output { name, bytes, error } = self.slot(fd)?.take().ok_or(-9)? {
            if let Some(code) = error {
                return Err(code);
            }
            browser.create_file(&name, &bytes).map_err(errno)?;
        }
        Ok(0)
    }
}
