// SPDX-License-Identifier: MIT
//! One bounded HTTP/1.x diagnostic. Never display arbitrary server text.
use alloc::format;
use zeroize::Zeroizing;

pub fn first_line(mut read: impl FnMut() -> Option<u8>, out: &mut [u8; 256]) {
    let mut budget = 8192;
    let mut next = || {
        if budget == 0 {
            return None;
        }
        budget -= 1;
        read()
    };
    let mut line = Zeroizing::new([0u8; 1024]);
    fn get_line(next: &mut dyn FnMut() -> Option<u8>, line: &mut [u8]) -> Option<usize> {
        for i in 0..line.len() {
            let b = next()?;
            if b == b'\n' {
                return (i > 0 && line[i - 1] == b'\r').then(|| i - 1);
            }
            line[i] = b;
        }
        None
    }
    let mut chunked = false;
    let mut length = None;
    // Keep header bytes out of the diagnostic, including cookies and redirects.
    loop {
        let Some(n) = get_line(&mut next, &mut line[..]) else {
            return;
        };
        if n == 0 {
            break;
        }
        let Ok(header) = core::str::from_utf8(&line[..n]) else {
            return;
        };
        let Some((key, val)) = header.split_once(':') else {
            return;
        };
        if key.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !val.trim().eq_ignore_ascii_case("chunked") {
                return;
            }
            chunked = true;
        } else if key.eq_ignore_ascii_case("content-length") {
            let Ok(n) = val.trim().parse::<usize>() else {
                return;
            };
            if length.replace(n).is_some() {
                return;
            }
        }
    }
    if chunked && length.is_some() {
        return;
    }
    let mut used = 0;
    loop {
        let len = if chunked {
            let Some(n) = get_line(&mut next, &mut line[..]) else {
                return;
            };
            let Ok(size) = core::str::from_utf8(&line[..n]) else {
                return;
            };
            let Ok(n) = usize::from_str_radix(size.split(';').next().unwrap_or(""), 16) else {
                return;
            };
            n
        } else {
            length.unwrap_or(out.len())
        };
        if len == 0 {
            return;
        }
        for _ in 0..len {
            if used == out.len() {
                return;
            }
            match next() {
                Some(b'\r' | b'\n') | None => return,
                Some(b) => {
                    out[used] = b;
                    used += 1;
                }
            }
        }
        if !chunked || next() != Some(b'\r') || next() != Some(b'\n') {
            return;
        }
    }
}

// The endpoint returns exactly one of two JSON shapes. Restrict the build
// to our public SHA and timestamp to digits and fixed punctuation. An
// intermediary might otherwise reflect the Authorization header.
pub fn diagnostic<'a>(code: u16, sha: &str, bytes: &'a [u8; 256]) -> &'a str {
    const HIDDEN: &str = "[response unavailable or redacted]";
    let Some(end) = bytes.iter().rposition(|&b| b != 0) else {
        return HIDDEN;
    };
    let Ok(line) = core::str::from_utf8(&bytes[..=end]) else {
        return HIDDEN;
    };
    if code != 201 {
        return if line == format!(r#"{{"error":{code}}}"#) {
            line
        } else {
            HIDDEN
        };
    }
    let Some(stamp) = line
        .strip_prefix(r#"{"timestamp":""#)
        .and_then(|s| s.strip_suffix(&format!(r#"","build":"{sha}"}}"#)))
    else {
        return HIDDEN;
    };
    let pattern = b"0000-00-00T00:00:00.000Z";
    if stamp.len() == pattern.len()
        && stamp.bytes().zip(pattern).all(|(b, &p)| {
            if p == b'0' {
                b.is_ascii_digit()
            } else {
                b == p
            }
        })
    {
        line
    } else {
        HIDDEN
    }
}
