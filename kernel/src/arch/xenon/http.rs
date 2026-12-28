//! Original clean-room HTTP/1.x GET client codec (MIT).
//! Streaming response parser supports Content-Length, chunked transfer coding
//! (including partial chunks across TCP segments and chunk extensions), and
//! EOF-delimited bodies. Rejects oversized bodies so bare-metal heap is bounded.
use super::net::{parse_ipv4, Ipv4};
use alloc::{string::{String, ToString}, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpUrl {
    pub host: String,
    pub host_header: String,
    pub port: u16,
    pub path: String,
    pub ip_literal: Option<Ipv4>,
}

pub fn parse_http_url(url: &str) -> Result<HttpUrl, &'static str> {
    let s = url.trim();
    if s.starts_with("https://") {
        return Err("HTTPS/TLS is not supported on this preview; use http://");
    }
    let rest = s.strip_prefix("http://").unwrap_or(s);
    let (authority, path_part) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.len() > 200 {
        return Err("URL host missing or too long");
    }
    if authority.contains('@') {
        return Err("userinfo in URLs is not supported");
    }
    let (host_str, port) = if let Some(colon) = authority.rfind(':') {
        let h = &authority[..colon];
        let pstr = &authority[colon + 1..];
        if h.contains(']') && h.starts_with('[') {
            return Err("IPv6 URLs are not supported");
        }
        if pstr.is_empty() || !pstr.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid port in URL");
        }
        let p: u32 = pstr.parse().map_err(|_| "invalid port in URL")?;
        if p == 0 || p > 65535 {
            return Err("port out of range");
        }
        (h, p as u16)
    } else {
        (authority, 80)
    };
    if host_str.is_empty() {
        return Err("empty host");
    }
    let path = if path_part.starts_with('/') {
        path_part.to_string()
    } else {
        alloc::format!("/{path_part}")
    };
    if path.bytes().any(|b| b <= 0x20 || b == 0x7f) || path.len() > 2048 {
        return Err("URL path contains invalid characters");
    }
    let ip_literal = parse_ipv4(host_str);
    let host = host_str.to_string();
    let default_port = port == 80;
    let host_header = if default_port {
        host.clone()
    } else {
        alloc::format!("{host}:{port}")
    };
    Ok(HttpUrl {
        host,
        host_header,
        port,
        path,
        ip_literal,
    })
}

pub fn build_http_get(u: &HttpUrl) -> Vec<u8> {
    let req = alloc::format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nUser-Agent: kui-xbox/{}\r\nAccept: */*\r\nAccept-Encoding: identity\r\n\r\n",
        u.path, u.host_header, env!("CARGO_PKG_VERSION")
    );
    req.into_bytes()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ChunkState {
    SizeLine,
    Data,
    DataCrlf,
    Trailer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    Headers,
    Length(usize),
    Chunked(ChunkState),
    UntilEof,
    Done,
    Failed,
}

pub struct HttpResponse {
    max_body: usize,
    raw: Vec<u8>,
    mode: Mode,
    status: u16,
    body: Vec<u8>,
    error: Option<String>,
    saw_eof: bool,
    chunk_remaining: usize,
}

fn find_bytes(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() || needle.is_empty() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| from + i)
}

fn header_value_ci(headers: &[u8], name: &str) -> Option<String> {
    let needle = alloc::format!("{}:", name.to_ascii_lowercase());
    let mut pos = 0;
    while pos < headers.len() {
        let end = find_bytes(headers, b"\r\n", pos).unwrap_or(headers.len());
        if end > pos {
            let line = &headers[pos..end];
            if line.len() >= needle.len()
                && line[..needle.len()].eq_ignore_ascii_case(needle.as_bytes())
            {
                let val = core::str::from_utf8(&line[needle.len()..]).ok()?;
                return Some(val.trim().to_string());
            }
        }
        if end == headers.len() {
            break;
        }
        pos = end + 2;
    }
    None
}

impl HttpResponse {
    pub fn new(max_body: usize) -> Self {
        Self {
            max_body: max_body.max(1024),
            raw: Vec::new(),
            mode: Mode::Headers,
            status: 0,
            body: Vec::new(),
            error: None,
            saw_eof: false,
            chunk_remaining: 0,
        }
    }

    fn fail(&mut self, msg: &str) {
        if self.mode != Mode::Failed {
            self.error = Some(msg.into());
            self.mode = Mode::Failed;
        }
    }

    fn parse_headers(&mut self) -> bool {
        let Some(end) = find_bytes(&self.raw, b"\r\n\r\n", 0) else {
            if self.raw.len() > 16384 {
                self.fail("HTTP response headers too large");
            }
            return false;
        };
        let head = &self.raw[..end];
        let line_end = find_bytes(head, b"\r\n", 0).unwrap_or(head.len());
        let Ok(status_line) = core::str::from_utf8(&head[..line_end]) else {
            self.fail("HTTP status line not ASCII");
            return false;
        };
        if !status_line.starts_with("HTTP/1.") {
            self.fail("not an HTTP/1.x response");
            return false;
        }
        let code_str = status_line.split_whitespace().nth(1).unwrap_or("");
        let Some(code) = code_str.parse::<u16>().ok() else {
            self.fail("invalid HTTP status code");
            return false;
        };
        self.status = code;

        // Informational 100 Continue: skip and parse following response.
        if code == 100 {
            self.raw.drain(..end + 4);
            return self.parse_headers();
        }

        let te = header_value_ci(head, "transfer-encoding").unwrap_or_default();
        let cl = header_value_ci(head, "content-length");

        // Remaining bytes after header block become pending body bytes.
        self.raw.drain(..end + 4);

        if te.to_ascii_lowercase().contains("chunked") {
            self.mode = Mode::Chunked(ChunkState::SizeLine);
        } else if let Some(c) = cl {
            let Ok(n) = c.trim().parse::<usize>() else {
                self.fail("invalid Content-Length");
                return false;
            };
            if n > self.max_body {
                self.fail("HTTP body exceeds size limit");
                return false;
            }
            self.mode = Mode::Length(n);
        } else {
            self.mode = Mode::UntilEof;
        }
        true
    }

    fn pump(&mut self) {
        loop {
            match &self.mode {
                Mode::Headers => {
                    if !self.parse_headers() {
                        return;
                    }
                    if self.mode == Mode::Failed {
                        return;
                    }
                }
                Mode::Length(n) => {
                    let target = *n;
                    if self.body.len() >= target {
                        self.body.truncate(target);
                        self.mode = Mode::Done;
                        return;
                    }
                    let take = (target - self.body.len()).min(self.raw.len());
                    self.body.extend_from_slice(&self.raw[..take]);
                    self.raw.drain(..take);
                    if self.body.len() >= target {
                        self.mode = Mode::Done;
                        return;
                    }
                    if self.raw.is_empty() {
                        return;
                    }
                }
                Mode::UntilEof => {
                    if self.body.len() + self.raw.len() > self.max_body {
                        self.fail("HTTP body exceeds size limit");
                        return;
                    }
                    self.body.append(&mut self.raw);
                    if self.saw_eof {
                        self.mode = Mode::Done;
                    }
                    return;
                }
                Mode::Chunked(st) => {
                    let st_now = st.clone();
                    match st_now {
                        ChunkState::SizeLine => {
                            let Some(line_rel) = find_bytes(&self.raw, b"\r\n", 0) else {
                                if self.raw.len() > 256 {
                                    self.fail("oversized chunk size line");
                                }
                                return;
                            };
                            let line = &self.raw[..line_rel];
                            let semi = line.iter().position(|&b| b == b';').unwrap_or(line.len());
                            let hex_part = core::str::from_utf8(&line[..semi]).unwrap_or("").trim();
                            if hex_part.is_empty() || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
                                self.fail("invalid chunk size");
                                return;
                            }
                            let Ok(sz) = usize::from_str_radix(hex_part, 16) else {
                                self.fail("chunk size overflow");
                                return;
                            };
                            self.raw.drain(..line_rel + 2);
                            if sz == 0 {
                                self.mode = Mode::Chunked(ChunkState::Trailer);
                            } else {
                                if self.body.len().saturating_add(sz) > self.max_body {
                                    self.fail("HTTP chunked body exceeds size limit");
                                    return;
                                }
                                self.chunk_remaining = sz;
                                self.mode = Mode::Chunked(ChunkState::Data);
                            }
                        }
                        ChunkState::Data => {
                            let take = self.chunk_remaining.min(self.raw.len());
                            if take > 0 {
                                self.body.extend_from_slice(&self.raw[..take]);
                                self.raw.drain(..take);
                                self.chunk_remaining -= take;
                            }
                            if self.chunk_remaining > 0 {
                                return;
                            }
                            self.mode = Mode::Chunked(ChunkState::DataCrlf);
                        }
                        ChunkState::DataCrlf => {
                            if self.raw.len() < 2 {
                                return;
                            }
                            if self.raw[0] != b'\r' || self.raw[1] != b'\n' {
                                self.fail("missing CRLF after HTTP chunk");
                                return;
                            }
                            self.raw.drain(..2);
                            self.mode = Mode::Chunked(ChunkState::SizeLine);
                        }
                        ChunkState::Trailer => {
                            if self.raw.len() >= 2 && self.raw[0] == b'\r' && self.raw[1] == b'\n' {
                                self.raw.clear();
                                self.mode = Mode::Done;
                                return;
                            }
                            if let Some(e) = find_bytes(&self.raw, b"\r\n\r\n", 0) {
                                self.raw.drain(..e + 4);
                                self.mode = Mode::Done;
                                return;
                            }
                            if self.saw_eof {
                                self.mode = Mode::Done;
                                return;
                            }
                            return;
                        }
                    }
                }
                Mode::Done | Mode::Failed => return,
            }
        }
    }

    pub fn feed(&mut self, data: &[u8]) {
        if self.mode == Mode::Done || self.mode == Mode::Failed {
            return;
        }
        if self.raw.len() + data.len() > self.max_body + 65536 {
            // Undecoded raw can transiently hold a single chunk + CRLF plus headers.
            if self.mode == Mode::Headers {
                self.fail("HTTP response exceeds size limit");
                return;
            }
        }
        self.raw.extend_from_slice(data);
        self.pump();
    }

    pub fn finish_eof(&mut self) {
        self.saw_eof = true;
        if self.mode == Mode::Headers {
            self.fail("connection closed before HTTP headers completed");
            self.pump();
            return;
        }
        if let Mode::Length(n) = self.mode {
            if self.body.len() + self.raw.len() < n {
                self.fail("connection closed before Content-Length satisfied");
                return;
            }
        }
        self.pump();
        if self.mode != Mode::Done && self.mode != Mode::Failed {
            self.fail("connection closed before HTTP response completed");
        }
    }

    pub fn is_complete(&self) -> bool {
        self.mode == Mode::Done
    }

    pub fn is_ok(&self) -> bool {
        self.mode == Mode::Done && (200..300).contains(&self.status)
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn into_body(self) -> Vec<u8> {
        self.body
    }
}
