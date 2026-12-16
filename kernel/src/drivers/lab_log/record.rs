//! Capture only boot_log messages, never serial traffic, keyboard events,
//! raw frames, boot arguments or desktop output.
use super::volume::SLOT;
use alloc::{format, string::String, vec::Vec};

#[derive(Default)]
pub struct Record {
    lines: String,
    full: bool,
}

// Probe producers log typed status fields, never network names or key
// material. Drop the entire line on a sensitive label (SSIDs may contain
// spaces), except known fixed prompts and errors that have no value.
pub(super) fn sanitize(line: &str) -> &str {
    if !line.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return "[redacted]";
    }
    if matches!(
        line,
        "wifi: type the SSID of your access point"
            | "wifi: We recommend an isolated test AP and a disposable passphrase."
            | "wifi: type passphrase (8-63 printable US ASCII characters, spaces count)"
    ) {
        return line;
    }
    let lower = line.to_ascii_lowercase();
    let mac = lower.as_bytes().windows(17).any(|part| {
        part.iter().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                matches!(b, b':' | b'-')
            } else {
                b.is_ascii_hexdigit()
            }
        })
    });
    // Keep diagnostic field names and fixed error strings. Any extra
    // sensitive field on the same line still rejects the whole message.
    let labels = lower
        .replace("mac_ctx=", "context_id=")
        .replace("empty ssid", "empty name")
        .replace(
            "ssid must be 1-32 printable us ascii characters",
            "invalid name",
        )
        .replace(
            "passphrase must be 8-63 printable us ascii characters",
            "invalid input",
        )
        .replace("mac context", "context")
        .replace("associated mac:", "associated:")
        .replace("mac access timeout", "access timeout")
        .replace("mac_clock_ready", "clock_ready")
        .replace("m3 anonce mismatch", "m3 mismatch")
        .replace("m3 invalid gtk kde", "m3 invalid kde")
        .replace("m3 missing rsne or gtk", "m3 missing field");
    let sensitive = labels
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            (word.len() == 12 && word.bytes().all(|b| b.is_ascii_hexdigit()))
                || matches!(
                    word,
                    "ssid"
                        | "bssid"
                        | "token"
                        | "authorization"
                        | "bearer"
                        | "password"
                        | "passphrase"
                        | "nonce"
                        | "anonce"
                        | "snonce"
                        | "psk"
                        | "pmk"
                        | "ptk"
                        | "gtk"
                        | "mac"
                )
        });
    if !mac
        && (!sensitive
            || matches!(
                line,
                "wifi: adding PHY and MAC contexts, binding and station"
                    | "wifi: EAPOL M3 data=RSNE+GTK"
                    | "wifi: M3 confirmed PTK locally, M4 transmitted. No key installed, stopping"
            ))
    {
        return line;
    }
    if line.starts_with("wifi: ") {
        "wifi: [redacted]"
    } else if line.starts_with("i219: MAC ") {
        "i219: MAC [redacted]"
    } else {
        "[redacted]"
    }
}

pub struct Checkpoint {
    len: usize,
    full: bool,
}

impl Record {
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            len: self.lines.len(),
            full: self.full,
        }
    }

    pub fn rewind(&mut self, mark: Checkpoint) {
        self.lines.truncate(mark.len);
        self.full = mark.full;
    }

    pub fn online(self) -> Vec<u8> {
        let mut bytes = self.lines.into_bytes();
        const LIMIT: usize = 60 * 1024;
        const END: &[u8] = b"[boot log truncated]\n";
        if bytes.len() > LIMIT {
            let last = bytes[..LIMIT - END.len()].iter().rposition(|&b| b == b'\n');
            bytes.truncate(last.map_or(0, |i| i + 1));
            bytes.extend_from_slice(END);
        }
        bytes
    }

    pub fn line(&mut self, msg: &str) {
        if self.full {
            return;
        }
        let line = sanitize(msg);
        if self.lines.len() + line.len() + 1 > SLOT - 256 {
            self.lines.push_str("[boot log truncated]\n");
            self.full = true;
        } else {
            self.lines.push_str(line);
            self.lines.push('\n');
        }
    }

    pub fn finish(self, seq: usize, sha: &str, wpa: bool, utc: Option<u64>) -> Vec<u8> {
        let entry = if wpa {
            "kui (8260 wpa2)"
        } else {
            "kui (8260 probe)"
        };
        let mut out = format!("--- kui boot {seq} build={sha} entry={entry}");
        if let Some(t) = utc {
            out.push_str(&format!(" utc_unix={t}"));
        }
        out.push_str(" ---\n");
        out.push_str(&self.lines);
        out.into_bytes()
    }
}
