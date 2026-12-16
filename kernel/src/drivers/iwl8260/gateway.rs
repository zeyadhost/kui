// SPDX-License-Identifier: MIT
//! Single boot CPU, after DHCP and before DMA teardown. Only fixed destinations.
//! No persistent storage, user-controlled URI, redirect, or automatic model retry.
use super::{
    firmware::Result,
    https::{self, Link},
    ipv4::DhcpMessage,
    prompt,
    reply::Sink,
    vault::HOST,
    Output, Timer,
};
use alloc::{format, vec::Vec};
use zeroize::Zeroizing;

const MODEL_HOST: &str = "api.thesys.dev";
const PROMPT: &[u8] = br#"{"model":"google/gemini-4-neon-free","stream":true,"messages":[{"role":"system","content":"Return only one OpenUI statement of the form root = Text(\"your message\"). No markdown, escapes or other statements. Use printable ASCII."},{"role":"user","content":"Invent a friendly six word greeting for my laptop desktop."}]}"#;
const REQUEST_US: u64 = 15_000_000;
const PAIR_US: u64 = 300_000_000;
const EXPIRED: &str = "code never authorised or expired. Pair again";
const INVALID: &str = "reply is not a complete OpenUI Text statement";
type Bytes = Zeroizing<Vec<u8>>;

// gateway.c wraps the same fixed-size interfaces as /bin/gateway. JSON
// inputs are writable and NUL terminated. Only the boot CPU calls these.
extern "C" {
    fn lab_identity(public: *const u8, encoded: *mut u8, code: *mut u8);
    fn lab_token(json: *mut u8, out: *mut u8) -> i32;
    fn lab_open(json: *mut u8, secret: *const u8, code: *const u8, key: *mut u8) -> usize;
    fn lab_sse(b: u8) -> i32;
    fn lab_finish(out: *mut u8) -> usize;
    fn lab_clear();
}
struct Scratch;
impl Drop for Scratch {
    fn drop(&mut self) {
        unsafe { lab_clear() }
    }
}

struct Network<'a> {
    link: &'a mut dyn Link,
    mac: [u8; 6],
    lease: DhcpMessage,
    timer: Timer,
    ack_at: u64,
}

// All HTTPS connections and the wait between polls share one lease clock.
// Bound the radio's TX completion wait by the earlier of the two deadlines.
impl Link for Network<'_> {
    fn send(&mut self, frame: &[u8], mut deadline: super::timing::HttpsDeadline) -> Result<()> {
        let now = self.timer.now();
        let left = self.remaining(now)?;
        let end = deadline.elapsed_us(now)?.saturating_add(left);
        deadline.limit_us = deadline.limit_us.min(end);
        let result = self.link.send(frame, deadline);
        self.remaining(self.timer.now())?;
        result
    }

    fn recv(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.remaining(self.timer.now())?;
        self.link.recv(buf)
    }
}

impl Network<'_> {
    fn remaining(&self, now: u64) -> Result<u64> {
        let age = now.wrapping_sub(self.ack_at) / self.timer.0;
        super::ccmp::lease_remaining_us(&self.lease, age)
    }

    fn post(
        &mut self,
        path: &str,
        body: &[u8],
        bearer: Option<&[u8]>,
        sink: &mut dyn Sink,
        limit: u64,
    ) -> Result<u16> {
        let (host, accept) = if bearer.is_some() {
            (MODEL_HOST, "text/event-stream")
        } else {
            (HOST, "application/json")
        };
        let headers = format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: kui-gateway/1\r\nAccept: {accept}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",body.len());
        // Allocate once so reallocation never leaves a plaintext copy.
        let mut wire = Zeroizing::new(Vec::with_capacity(
            headers.len() + body.len() + bearer.map_or(0, <[u8]>::len) + 32,
        ));
        wire.extend_from_slice(headers.as_bytes());
        if let Some(key) = bearer {
            wire.extend_from_slice(b"Authorization: Bearer ");
            wire.extend_from_slice(key);
            wire.extend_from_slice(b"\r\n");
        }
        wire.extend_from_slice(b"\r\n");
        wire.extend_from_slice(body);
        self.remaining(self.timer.now())?;
        let (mac, lease) = (self.mac, self.lease);
        let result = https::exchange(
            self,
            mac,
            lease,
            host,
            &wire,
            https::Target::Body(sink),
            limit,
        );
        self.remaining(self.timer.now())?;
        result
    }

    fn pair(&mut self, out: &mut Output) -> Result<Bytes> {
        let timer = self.timer;
        let start = timer.now();
        let remaining = || PAIR_US.saturating_sub(timer.now().wrapping_sub(start) / timer.0);
        let exp = crate::drivers::rtc::unix_seconds().ok_or("cannot publish without UTC")? + 300;
        let mut secret = Zeroizing::new([0u8; 32]);
        prompt::random(&mut secret[..])?;
        let public = x25519_dalek::x25519(*secret, x25519_dalek::X25519_BASEPOINT_BYTES);
        let mut encoded = [0; 44];
        let mut code = Zeroizing::new([0; 9]);
        unsafe { lab_identity(public.as_ptr(), encoded.as_mut_ptr(), code.as_mut_ptr()) };
        out("gateway: guest key created in RAM", None);
        let id = core::str::from_utf8(&code[..8]).map_err(|_| "bad guest code")?;
        let pk = core::str::from_utf8(&encoded[..43]).map_err(|_| "bad guest key")?;
        let publish = Zeroizing::new(format!(r#"{{"code":"{id}","pub":"{pk}","exp":{exp}}}"#));
        let mut json = Relay(Zeroizing::new(Vec::with_capacity(8193)));
        let status = self
            .post(
                "/api/pair/publish",
                publish.as_bytes(),
                None,
                &mut json,
                REQUEST_US,
            )
            .inspect_err(|_| out("gateway: cannot publish", None))?;
        out(&format!("gateway: publish HTTP {status}"), None);
        if status != 200 {
            return Err("cannot publish. Check UTC and relay");
        }
        let mut token = Zeroizing::new([0; 43]);
        if unsafe { lab_token(json.end(), token.as_mut_ptr()) } != 1 {
            return Err("cannot publish: invalid relay token");
        }
        let mut fetch = Zeroizing::new(Vec::with_capacity(96));
        fetch.extend_from_slice(br#"{"code":""#);
        fetch.extend_from_slice(id.as_bytes());
        fetch.extend_from_slice(br#"","token":""#);
        fetch.extend_from_slice(&token[..]);
        fetch.extend_from_slice(br#""}"#);
        out(
            "gateway: waiting for authorisation at kernelui.pages.dev/pair (5 minutes)",
            None,
        );
        out("gateway-code", Some(id));
        let mut last_status = None;
        let result = (|| {
            let mut scratch = [0u8; 1514];
            let mut unavailable = 0;
            for _ in 0..100 {
                if remaining() <= 3_000_000 {
                    break;
                }
                // Keep consuming the RX ring during human think time.
                let then = timer.now();
                timer.poll(3_100_000, "relay wait stalled", || {
                    self.recv(&mut scratch)?;
                    Ok(timer.now().wrapping_sub(then) / timer.0 >= 3_000_000)
                })?;
                json.0.fill(0);
                json.0.clear();
                let status = self.post(
                    "/api/pair/fetch",
                    &fetch,
                    None,
                    &mut json,
                    remaining().min(REQUEST_US),
                )?;
                last_status = Some(status);
                match status {
                    204 => {
                        unavailable = 0;
                        continue;
                    }
                    503 if unavailable < 2 => {
                        unavailable += 1;
                        continue;
                    }
                    404 => return Err(EXPIRED),
                    200 => {
                        let mut key = Zeroizing::new(alloc::vec![0u8;4112]);
                        let n = unsafe {
                            lab_open(json.end(), secret.as_ptr(), code.as_ptr(), key.as_mut_ptr())
                        };
                        if !(1..=4096).contains(&n) || !key[..n].iter().all(u8::is_ascii_graphic) {
                            return Err("authorised but sealed key invalid");
                        }
                        key.truncate(n);
                        return Ok(key);
                    }
                    _ => {
                        return Err(if status == 503 {
                            "fetch HTTP 503, relay busy"
                        } else {
                            "relay fetch rejected"
                        })
                    }
                }
            }
            Err(EXPIRED)
        })();
        out("gateway-code", Some(""));
        if let Some(status) = last_status {
            out(&format!("gateway: last fetch HTTP {status}"), None);
        }
        result
    }
}

struct Relay(Bytes);
impl Relay {
    fn end(&mut self) -> *mut u8 {
        self.0.push(0);
        self.0.as_mut_ptr()
    }
}
impl Sink for Relay {
    fn status(&mut self, _: u16) {}
    fn byte(&mut self, b: u8) -> Option<bool> {
        if self.0.len() >= 8192 || b == 0 {
            return None;
        }
        self.0.push(b);
        Some(false)
    }
}

struct Model<'a, 'b> {
    out: &'a mut Output<'b>,
    chunk: bool,
    malformed: bool,
}
impl Sink for Model<'_, '_> {
    fn sent(&mut self) {
        (self.out)("gateway: TLS ready, prompt sent", None);
    }
    fn status(&mut self, code: u16) {
        (self.out)(&format!("gateway: prompt HTTP {code}"), None);
    }
    fn byte(&mut self, b: u8) -> Option<bool> {
        let state = unsafe { lab_sse(b) };
        if state < 0 {
            self.malformed = true;
            return None;
        }
        if state == 1 && !self.chunk {
            self.chunk = true;
            (self.out)("gateway: first model chunk received", None);
        }
        Some(state == 2)
    }
}

// No general model program execution in this boot mode. Only one ASCII
// string literal can reach the ordinary desktop parser and renderer.
fn text(source: &str) -> Option<&str> {
    let literal = source
        .trim()
        .strip_prefix("root")?
        .trim_start()
        .strip_prefix('=')?
        .trim_start()
        .strip_prefix("Text")?
        .trim_start()
        .strip_prefix('(')?
        .trim_end()
        .strip_suffix(')')?
        .trim()
        .strip_prefix('"')?
        .strip_suffix('"')?;
    (!literal.trim().is_empty()
        && literal.len() <= 96
        && literal
            .bytes()
            .all(|b| (32..=126).contains(&b) && !matches!(b, b'"' | b'\\')))
    .then_some(literal)
}

pub(super) fn run(
    link: &mut dyn Link,
    mac: [u8; 6],
    lease: DhcpMessage,
    timer: Timer,
    ack_at: u64,
    out: &mut Output,
) -> Result<()> {
    let _scratch = Scratch;
    let mut net = Network {
        link,
        mac,
        lease,
        timer,
        ack_at,
    };
    // Two independent connections over the same DHCP lease. A non-2xx is
    // useful HTTP evidence, never proof of permission to use a model.
    let head =
        format!("HEAD /v1/models HTTP/1.1\r\nHost: {MODEL_HOST}\r\nConnection: close\r\n\r\n");
    for i in 1..=2 {
        net.remaining(timer.now())?;
        let result = https::exchange(
            &mut net,
            mac,
            lease,
            MODEL_HOST,
            head.as_bytes(),
            https::Target::Diagnostic(None),
            REQUEST_US,
        );
        net.remaining(timer.now())?;
        match result {
            Ok(status) => out(
                &format!("gateway: {MODEL_HOST} check {i}/2 DNS TCP TLS ok, HTTP {status}"),
                None,
            ),
            Err(e) => out(
                &format!("gateway: {MODEL_HOST} check {i}/2 failed: {e}"),
                None,
            ),
        }
    }
    let key = net.pair(out)?;
    out(
        "gateway: authorised, sealed key opened. Asking for a desktop greeting",
        None,
    );
    let mut model = Model {
        out,
        chunk: false,
        malformed: false,
    };
    let status = net.post(
        "/v1/chat/completions",
        PROMPT,
        Some(&key),
        &mut model,
        60_000_000,
    );
    // No transport retry past the charge boundary, including an ambiguous send.
    let mut buf = Zeroizing::new([0; 256]);
    let result = match status {
        Ok(200) => {
            let n = unsafe { lab_finish(buf.as_mut_ptr()) };
            core::str::from_utf8(&buf[..n])
                .ok()
                .and_then(text)
                .filter(|s| {
                    !s.as_bytes()
                        .windows(key.len())
                        .any(|part| part == key.as_slice())
                })
                .ok_or(if model.chunk {
                    INVALID
                } else {
                    "authorised but no reply"
                })
        }
        Ok(_) => Err("authorised but no reply. Check Gateway access and credit"),
        Err(super::ccmp::LEASE_EXPIRED) => return Err(super::ccmp::LEASE_EXPIRED),
        Err(_) if model.malformed => Err(INVALID),
        Err(e) => {
            (model.out)(&format!("gateway: {e}"), None);
            Err(if model.chunk {
                "incomplete model reply"
            } else {
                "authorised but no reply"
            })
        }
    };
    match result {
        Ok(s) => out("gateway-text", Some(s)),
        Err(e) => out(&format!("gateway: {e}. No model retry"), None),
    }
    Ok(())
}
