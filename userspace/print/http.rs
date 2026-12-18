//! HTTP/1.1 response framing. Require an explicit end so a disconnected
//! printer cannot turn a partial acknowledgment into a successful job.
use alloc::{format, string::String, vec::Vec};

const MAX_BODY: usize = 65536;
const MAX_META: usize = 8192;
const BAD: &str = "Invalid HTTP reply";

pub fn request(host: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = format!("POST /ipp/print HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

pub fn response(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, String>,
) -> Result<Vec<u8>, String> {
    let mut buf = [0; 2048];
    let (mut pos, mut end) = (0, 0);
    let mut next = || {
        if pos == end {
            end = read(&mut buf)?;
            pos = 0;
            if end == 0 {
                return Err(String::from("Truncated HTTP reply"));
            }
        }
        pos += 1;
        Ok(buf[pos - 1])
    };
    let mut remaining = MAX_META;
    let mut line = |next: &mut dyn FnMut() -> Result<u8, String>| {
        let mut bytes = Vec::new();
        loop {
            remaining = remaining.checked_sub(1).ok_or("HTTP headers too large")?;
            match next()? {
                b'\r' if next()? == b'\n' => {
                    return String::from_utf8(bytes).map_err(|_| BAD.into())
                }
                b @ (b' '..=b'~' | b'\t') => bytes.push(b),
                _ => return Err(String::from(BAD)),
            }
        }
    };
    let status = line(&mut next)?;
    let mut parts = status.split_whitespace();
    if !matches!(parts.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Err(BAD.into());
    }
    let code = parts.next().ok_or(BAD)?;
    if code.len() != 3 || !code.bytes().all(|x| x.is_ascii_digit()) {
        return Err(BAD.into());
    }
    if code != "200" {
        return Err(format!("HTTP status {code}"));
    }
    let (mut length, mut chunked, mut ipp) = (None, false, false);
    loop {
        let header = line(&mut next)?;
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':').ok_or(BAD)?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() || !value.bytes().all(|x| x.is_ascii_digit()) {
                return Err(BAD.into());
            }
            length = Some(value.parse::<usize>().map_err(|_| BAD)?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case("chunked") {
                return Err(BAD.into());
            }
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-type") {
            if ipp || !value.eq_ignore_ascii_case("application/ipp") {
                return Err(BAD.into());
            }
            ipp = true;
        }
    }
    if !ipp || length.is_some() == chunked {
        return Err(BAD.into());
    }
    let mut body = Vec::new();
    loop {
        let size = if let Some(n) = length {
            n
        } else {
            let s = line(&mut next)?;
            if !s.bytes().all(|x| x.is_ascii_hexdigit()) {
                return Err(BAD.into());
            }
            usize::from_str_radix(&s, 16).map_err(|_| BAD)?
        };
        if size > MAX_BODY - body.len() {
            return Err("IPP reply too large".into());
        }
        for _ in 0..size {
            body.push(next()?);
        }
        if chunked && !line(&mut next)?.is_empty() {
            return Err(BAD.into());
        }
        if !chunked || size == 0 {
            return Ok(body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_binary_http_across_byte_splits() {
        let post = request("192.0.2.1:631", b"a\0");
        assert!(post.windows(19).any(|w| w == b"Content-Length: 2\r\n"));
        assert!(post.ends_with(b"\r\n\r\na\0"));
        let parse = |s: &str| {
            let input = format!("HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\n{s}");
            let mut bytes = input.bytes();
            response(|buf| match bytes.next() {
                Some(b) => {
                    buf[0] = b;
                    Ok(1)
                }
                None => Ok(0),
            })
        };
        assert_eq!(parse("Content-Length: 2\r\n\r\na\0").unwrap(), b"a\0");
        let chunked = "Transfer-Encoding: chunked\r\n\r\n1\r\na\r\n1\r\n\0\r\n0\r\n\r\n";
        assert_eq!(parse(chunked).unwrap(), b"a\0");
        for bad in [
            "Content-Length: 65537\r\n\r\n",
            "Content-Length: 1\r\n\r\n",
            "Content-Length: 0\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            &chunked[..chunked.len() - 1],
        ] {
            assert!(parse(bad).is_err());
        }
    }
}
