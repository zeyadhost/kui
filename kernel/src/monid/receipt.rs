// SPDX-License-Identifier: MIT
//! The paper host and guest share this small public projection. No arbitrary
//! response text, request, or credential crosses the receipt boundary.
use alloc::{format, string::String};

pub const QUOTE: u32 = 150; // micro-USD. A different catalog quote stops the run.
const CAPTURE: &str = include_str!("capture.txt");
const BASE32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const UNREPORTED: u32 = 2046;
const OFFLINE: u32 = 2047;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    Saved,
    Completed {
        fixture: bool,
        charge: Option<u32>,
        ms: u32,
        release: u8,
    },
}

// 11 bits for micro-USD, 14 for elapsed milliseconds, 8 for a compact
// v0.minor.patch tag, one fixture bit and a six-bit transcription check.
// This is a portable display summary, never proof of payment or authorization.
fn check(word: u64) -> u64 {
    let mut crc = 39;
    for i in (0..34).rev() {
        let mix = (crc >> 5) ^ ((word >> i) & 1);
        crc = ((crc << 1) & 63) ^ (mix * 3);
    }
    crc
}

fn money(amount: u32) -> String {
    format!("$0.{amount:06}")
}

impl Receipt {
    pub fn code(self) -> String {
        let word = match self {
            Self::Saved => u64::from(OFFLINE) << 22,
            Self::Completed {
                fixture,
                charge,
                ms,
                release,
            } => {
                (u64::from(fixture) << 33)
                    | (u64::from(charge.unwrap_or(UNREPORTED)) << 22)
                    | (u64::from(ms) << 8)
                    | u64::from(release)
            }
        };
        let bits = (word << 6) | check(word);
        (0..8)
            .rev()
            .map(|i| BASE32[((bits >> (5 * i)) & 31) as usize] as char)
            .collect()
    }

    #[cfg(not(target_os = "none"))]
    pub fn decode(code: &str) -> Option<Self> {
        if code.len() != 8 {
            return None;
        }
        let mut bits = 0u64;
        for b in code.bytes() {
            bits = (bits << 5) | BASE32.iter().position(|&c| c == b)? as u64;
        }
        let word = bits >> 6;
        if check(word) != bits & 63 {
            return None;
        }
        let fixture = word >> 33 != 0;
        let cost = ((word >> 22) & 2047) as u32;
        let ms = ((word >> 8) & 16383) as u32;
        let release = word as u8;
        match cost {
            OFFLINE if !fixture && ms == 0 && release == 0 => Some(Self::Saved),
            0..=2000 | UNREPORTED => Some(Self::Completed {
                fixture,
                charge: (cost != UNREPORTED).then_some(cost),
                ms,
                release,
            }),
            _ => None,
        }
    }

    // Only local literals and bounded integers are formatted into the program.
    pub fn surface(self) -> String {
        let (state, tag, actual, timing) = match self {
            Self::Saved => {
                let mut lines = CAPTURE.lines();
                let time = lines
                    .next()
                    .filter(|s| {
                        s.bytes()
                            .all(|b| b.is_ascii_digit() || b"-: UTC".contains(&b))
                    })
                    .unwrap_or("Time unavailable");
                let tag = lines
                    .next()
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit() || b"v.".contains(&b)))
                    .unwrap_or("Tag unavailable");
                (
                    format!("Saved capture  /  GitHub  /  {time}"),
                    String::from(tag),
                    String::from("Unavailable"),
                    String::from("No Monid billing in this capture"),
                )
            }
            Self::Completed {
                fixture,
                charge,
                ms,
                release,
            } => (
                String::from(if fixture {
                    "Fixture  /  COMPLETED"
                } else {
                    "Live  /  COMPLETED"
                }),
                if release == 0 {
                    String::from("Tag unavailable")
                } else {
                    format!("v0.{}.{}", release >> 4, release & 15)
                },
                charge
                    .map(money)
                    .unwrap_or_else(|| String::from("Unreported")),
                format!("Run time  {ms} ms"),
            ),
        };
        format!(
            r#"root = Card([Header("Monid receipt", "litescrape /github/releases"),Text("{state}"),Stat("zeyadhost/kui", "{tag}"),Row([Stat("Quoted USD", "{}"), Stat("Actual USD", "{actual}")]),Text("{timing}"),Text("Paper code  {}")])"#,
            money(QUOTE),
            self.code()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_amounts_and_no_invented_charges() {
        for receipt in [
            Receipt::Saved,
            Receipt::Completed {
                fixture: false,
                charge: None,
                ms: 421,
                release: 0,
            },
            Receipt::Completed {
                fixture: false,
                charge: Some(0),
                ms: 45,
                release: 33,
            },
            Receipt::Completed {
                fixture: false,
                charge: Some(2000),
                ms: 15000,
                release: 255,
            },
        ] {
            let code = receipt.code();
            assert_eq!(Receipt::decode(&code), Some(receipt));
            let mut typo = code.into_bytes();
            typo[4] = if typo[4] == b'B' { b'A' } else { b'B' };
            assert!(Receipt::decode(core::str::from_utf8(&typo).unwrap()).is_none());
        }
        let saved = Receipt::Saved.surface();
        for label in ["Saved capture", "UTC", "Unavailable", "v0.2.1"] {
            assert!(saved.contains(label));
        }
    }
}
