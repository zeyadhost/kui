// SPDX-License-Identifier: MIT
//! One bounded HTTP/1.x response. Never display arbitrary server text.
use alloc::format;
use zeroize::Zeroizing;

type Read<'a> = dyn FnMut() -> Option<u8> + 'a;

fn line<'a>(next: &mut Read<'_>, buf: &'a mut [u8]) -> Option<&'a [u8]> {
    for i in 0..buf.len() {
        let b = next()?;
        if b == b'\n' {
            return buf[..i].strip_suffix(b"\r");
        }
        if (i > 0 && buf[i - 1] == b'\r') || (b < 32 && !matches!(b, b'\r' | b'\t')) || b == 127 {
            return None;
        }
        buf[i] = b;
    }
    None
}

fn status(bytes: &[u8]) -> Option<u16> {
    let rest = bytes
        .strip_prefix(b"HTTP/1.1 ")
        .or_else(|| bytes.strip_prefix(b"HTTP/1.0 "))?;
    let digits = rest.get(..3)?;
    if !digits.iter().all(u8::is_ascii_digit) || (rest.len() > 3 && rest[3] != b' ') {
        return None;
    }
    let code = core::str::from_utf8(digits).ok()?.parse().ok()?;
    (100..=599).contains(&code).then_some(code)
}

#[derive(Default)]
struct Framing {
    chunked: bool,
    length: Option<usize>,
}

fn headers(next: &mut Read<'_>, buf: &mut [u8]) -> Option<Framing> {
    let mut framing = Framing::default();
    loop {
        let field = line(next, buf)?;
        if field.is_empty() {
            return Some(framing);
        }
        let colon = field.iter().position(|b| *b == b':')?;
        let name = &field[..colon];
        if name.is_empty()
            || !name
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b))
        {
            return None;
        }
        let value = field[colon + 1..].trim_ascii();
        if name.eq_ignore_ascii_case(b"transfer-encoding") {
            if framing.chunked
                || framing.length.is_some()
                || !value.eq_ignore_ascii_case(b"chunked")
            {
                return None;
            }
            framing.chunked = true;
        } else if name.eq_ignore_ascii_case(b"content-length") {
            if framing.chunked || framing.length.is_some() || !value.iter().all(u8::is_ascii_digit)
            {
                return None;
            }
            framing.length = Some(core::str::from_utf8(value).ok()?.parse().ok()?);
        }
    }
}

// A read error cannot certify EOF. Publish only after LF, an exact byte count,
// or the final chunk and trailer terminator. Never expose a partial prefix.
fn body(
    next: &mut Read<'_>,
    buf: &mut [u8],
    framing: Framing,
    pending: &mut [u8],
    first: bool,
) -> Option<usize> {
    let mut used = 0;
    'body: loop {
        let len = if framing.chunked {
            let size = line(next, buf)?.split(|b| *b == b';').next()?;
            if !size.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let n = usize::from_str_radix(core::str::from_utf8(size).ok()?, 16).ok()?;
            if n == 0 {
                let trailer = headers(next, buf)?;
                if trailer.chunked || trailer.length.is_some() {
                    return None;
                }
                break;
            }
            n
        } else {
            if first {
                framing.length.unwrap_or(pending.len() + 1)
            } else {
                framing.length?
            }
        };
        for _ in 0..len {
            let b = next()?;
            if first && b == b'\n' {
                if used > 0 && pending[used - 1] == b'\r' {
                    used -= 1;
                }
                break 'body;
            }
            if b == 0 {
                return None;
            }
            *pending.get_mut(used)? = b;
            used += 1;
        }
        if !framing.chunked {
            break;
        }
        if next()? != b'\r' || next()? != b'\n' {
            return None;
        }
    }
    Some(used)
}

// Share the byte budget across informational replies, final headers and body.
// A final status is authoritative once its headers end, even if the optional
// first line cannot be read. Never retry an ambiguous POST.
pub fn response(read: impl FnMut() -> Option<u8>, mut out: Option<&mut [u8; 256]>) -> Option<u16> {
    if let Some(bytes) = out.as_mut() {
        bytes.fill(0);
    }
    read_response(read, out, None)
}

pub fn json(read: impl FnMut() -> Option<u8>, bytes: &mut [u8], used: &mut usize) -> Option<u16> {
    *used = 0;
    read_response(read, None, Some((bytes, used)))
}

fn read_response(
    mut read: impl FnMut() -> Option<u8>,
    out: Option<&mut [u8; 256]>,
    full: Option<(&mut [u8], &mut usize)>,
) -> Option<u16> {
    let mut budget = 8192usize + full.as_ref().map_or(0, |(b, _)| b.len());
    let mut next = || {
        budget = budget.checked_sub(1)?;
        read()
    };
    let mut buf = Zeroizing::new([0u8; 1024]);
    loop {
        let code = status(line(&mut next, &mut buf[..256])?)?;
        let framing = headers(&mut next, &mut buf[..])?;
        if code < 200 {
            if code == 101 || framing.chunked || framing.length.is_some() {
                return None;
            }
            continue;
        }
        if let Some((bytes, used)) = full {
            *used = body(&mut next, &mut buf[..], framing, bytes, false)?;
        } else if let Some(bytes) = out {
            if !matches!(code, 204 | 304) {
                let mut temp = Zeroizing::new([0u8; 256]);
                if let Some(n) = body(&mut next, &mut buf[..], framing, &mut temp[..], true) {
                    bytes[..n].copy_from_slice(&temp[..n]);
                }
            }
        }
        return Some(code);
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

// The relay and model need complete JSON or complete SSE events. A TLS
// read error is never an end marker. A consumer can stop at SSE [DONE].
pub trait Sink {
    fn sent(&mut self) {}
    fn status(&mut self, code: u16);
    fn byte(&mut self, b: u8) -> Option<bool>;
}

pub fn stream(mut read: impl FnMut() -> Option<u8>, sink: &mut dyn Sink) -> Option<u16> {
    let mut remaining = 65536usize;
    let mut next = || {
        remaining = remaining.checked_sub(1)?;
        read()
    };
    let mut buf = Zeroizing::new([0u8; 1024]);
    let framing = loop {
        let code = status(line(&mut next, &mut buf[..256])?)?;
        let f = headers(&mut next, &mut buf[..])?;
        if code >= 200 {
            sink.status(code);
            if code != 200 {
                return Some(code);
            }
            break f;
        }
        if code == 101 || f.chunked || f.length.is_some() {
            return None;
        }
    };
    loop {
        let n = if framing.chunked {
            let size = line(&mut next, &mut buf[..])?
                .split(|b| *b == b';')
                .next()?;
            if !size.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let n = usize::from_str_radix(core::str::from_utf8(size).ok()?, 16).ok()?;
            if n == 0 {
                let trailers = headers(&mut next, &mut buf[..])?;
                return (!trailers.chunked && trailers.length.is_none()).then_some(200);
            }
            n
        } else {
            framing.length.unwrap_or(usize::MAX)
        };
        for _ in 0..n {
            if sink.byte(next()?)? {
                return Some(200);
            }
        }
        if !framing.chunked {
            return Some(200);
        }
        if next()? != b'\r' || next()? != b'\n' {
            return None;
        }
    }
}
