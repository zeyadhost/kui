// SPDX-License-Identifier: MIT
//! IEEE 802.11-2012 §§11.6.1, 11.6.6 and Annex M. One pairwise
//! WPA2-PSK/CCMP exchange. Release only data keys to the lab after M4 TX.
use super::firmware::Result;
use aes_kw::KwAes128;
use alloc::{format, vec, vec::Vec};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

pub const RSNE: &[u8] = &[
    48, 20, 1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 2, 0, 0,
];
pub const LLC: &[u8] = &[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];
pub const MAX_KEY: usize = 512;
const FIXED: usize = 99;
const MIC: core::ops::Range<usize> = 81..97;

// Allow transition networks only if they offer both PSK and CCMP.
// This probe cannot meet a mandatory protected-management-frame policy.
pub fn compatible(ie: &[u8]) -> bool {
    fn suites<'a>(data: &'a [u8], selector: &[u8]) -> Option<&'a [u8]> {
        let n = u16::from_le_bytes(data.get(..2)?.try_into().ok()?) as usize;
        let end = 2 + n * 4;
        data.get(2..end)?
            .chunks_exact(4)
            .any(|x| x == selector)
            .then(|| &data[end..])
    }
    if ie.get(0..8).is_none()
        || ie[0] != 48
        || ie[1] as usize + 2 != ie.len()
        || ie[2..8] != RSNE[2..8]
    {
        return false;
    }
    let Some(tail) = suites(&ie[8..], &RSNE[10..14]).and_then(|s| suites(s, &RSNE[16..20])) else {
        return false;
    };
    if tail.is_empty() {
        return true;
    }
    if tail.len() < 2 || tail[0] & 0x40 != 0 {
        return false;
    }
    if tail.len() == 2 {
        return true;
    }
    // PMKID count and optional group management cipher.
    tail.len() >= 4 && tail[2..4] == [0, 0] && matches!(tail.len(), 4 | 8)
}

fn hmac(key: &[u8], parts: &[&[u8]], out: &mut [u8]) {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("HMAC key length");
    for part in parts {
        mac.update(part);
    }
    let mut hash = mac.finalize().into_bytes();
    out.copy_from_slice(&hash[..out.len()]);
    hash.as_mut_slice().zeroize();
}

fn derive(
    pmk: &[u8],
    ap: &[u8; 6],
    sta: &[u8; 6],
    anonce: &[u8],
    snonce: &[u8],
    ptk: &mut [u8; 48],
) {
    for (i, block) in ptk.chunks_mut(20).enumerate() {
        hmac(
            pmk,
            &[
                b"Pairwise key expansion\0",
                ap.min(sta),
                ap.max(sta),
                anonce.min(snonce),
                anonce.max(snonce),
                &[i as u8],
            ],
            block,
        );
    }
}

fn mic(kck: &[u8], body: &[u8], out: &mut [u8; 16]) {
    hmac(kck, &[&body[..MIC.start], &[0; 16], &body[MIC.end..]], out);
}

pub struct Credentials {
    pub ssid: Zeroizing<Vec<u8>>,
    pmk: Zeroizing<Vec<u8>>,
    pub snonce: Zeroizing<Vec<u8>>,
}

pub const MAX_PASSPHRASE: usize = 63;
pub const PASSPHRASE_ERROR: &str = "passphrase must be 8-63 printable US ASCII characters";

impl Credentials {
    pub fn new(ssid: Zeroizing<Vec<u8>>, password: &mut [u8]) -> Result<Self> {
        if !(1..=32).contains(&ssid.len()) {
            password.zeroize();
            return Err("SSID must be 1-32 bytes");
        }
        if !(8..=MAX_PASSPHRASE).contains(&password.len())
            || !password.iter().all(|c| (b' '..=b'~').contains(c))
        {
            password.zeroize();
            return Err(PASSPHRASE_ERROR);
        }
        let mut pmk = Zeroizing::new(vec![0; 32]);
        pbkdf2::pbkdf2_hmac::<Sha1>(password, &ssid, 4096, &mut pmk);
        password.zeroize();
        Ok(Self {
            ssid,
            pmk,
            snonce: Zeroizing::new(vec![0; 32]),
        })
    }
}

// The only accepted traffic is an unfragmented, unprotected FromDS
// unicast PAE frame for this station on the associated BSS.
pub fn key_body<'a>(frame: &'a [u8], ap: &[u8; 6], sta: &[u8; 6]) -> Option<&'a [u8]> {
    if frame.len() < 24
        || frame[1] & !0x38 != 2
        || frame[4..10] != *sta
        || frame[10..16] != *ap
        || frame[16..22] != *ap
        || frame[22] & 15 != 0
    {
        return None;
    }
    let offset = match frame[0] {
        0x08 => 24,
        0x88 if frame.get(24)? & 0x80 == 0 => 26,
        _ => return None,
    };
    let body = frame.get(offset..)?.strip_prefix(LLC)?;
    valid_framing(body).then_some(body)
}

// Only complete descriptors may claim the one pending RX slot. The state
// machine still rejects unexpected messages and invalid MICs terminally.
fn valid_framing(b: &[u8]) -> bool {
    (FIXED..=MAX_KEY).contains(&b.len())
        && matches!(b[0], 1 | 2)
        && b[1] == 3
        && b[4] == 2
        && b[7..9] == [0, 16]
        && usize::from(u16::from_be_bytes([b[2], b[3]])) + 4 == b.len()
        && usize::from(u16::from_be_bytes([b[97], b[98]])) + FIXED == b.len()
}

pub struct DataKeys {
    pub pair: Zeroizing<[u8; 16]>,
    pub group: Zeroizing<[u8; 16]>,
    pub id: u8,
    pub rsc: u64,
}

fn inspect_data<'a>(mut bytes: &'a [u8], beacon: &[u8]) -> Result<&'a [u8]> {
    let mut rsn = false;
    let mut gtk = None;
    while !bytes.is_empty() {
        if bytes.len() < 8 && bytes[0] == 0xdd && bytes[1..].iter().all(|&x| x == 0) {
            break;
        }
        let len = 2 + usize::from(*bytes.get(1).ok_or("M3 truncated IE")?);
        let ie = bytes.get(..len).ok_or("M3 truncated IE")?;
        match ie[0] {
            48 if !rsn && ie == beacon => rsn = true,
            48 => return Err("M3 RSNE mismatch"),
            221 if ie.get(2..6) == Some(&[0, 15, 172, 1]) => {
                if gtk.is_some() || len != 24 || ie[6] & !7 != 0 || ie[7] != 0 {
                    return Err("M3 invalid GTK KDE");
                }
                gtk = Some(ie);
            }
            _ => {}
        }
        bytes = &bytes[len..];
    }
    if !rsn {
        return Err("M3 missing RSNE or GTK");
    }
    gtk.ok_or("M3 missing RSNE or GTK")
}

pub struct Handshake<'a> {
    ap: [u8; 6],
    sta: [u8; 6],
    rsne: &'a [u8],
    keys: Credentials,
    ptk: Zeroizing<Vec<u8>>,
    anonce: Zeroizing<Vec<u8>>,
    replay: Option<u64>,
    finished: bool,
    data_keys: Option<DataKeys>,
}
impl<'a> Handshake<'a> {
    pub fn new(ap: [u8; 6], sta: [u8; 6], rsne: &'a [u8], keys: Credentials) -> Result<Self> {
        if !compatible(rsne) || keys.snonce.len() != 32 || keys.snonce.iter().all(|&n| n == 0) {
            return Err("WPA2 parameters");
        }
        Ok(Self {
            ap,
            sta,
            rsne,
            keys,
            ptk: Zeroizing::new(vec![0; 48]),
            anonce: Zeroizing::new(vec![0; 32]),
            replay: None,
            finished: false,
            data_keys: None,
        })
    }

    pub fn into_data_keys(mut self) -> Result<DataKeys> {
        self.data_keys.take().ok_or("M3 keys unavailable")
    }

    // A parse or verification failure consumes the attempt. Never retry with
    // the same SNonce. Callers must observe TX completion before advancing.
    pub fn reply(&mut self, b: &[u8], log: &mut dyn FnMut(&str)) -> Result<Zeroizing<Vec<u8>>> {
        if self.finished {
            return Err("handshake stopped");
        }
        self.finished = true;
        if !valid_framing(b) {
            return Err("invalid EAPOL-Key framing");
        }
        let count = u64::from_be_bytes(b[9..17].try_into().unwrap());
        let info = u16::from_be_bytes([b[5], b[6]]);
        let nonce = &b[17..49];
        let data = &b[FIXED..];
        let (response, extra) = if let Some(prev) = self.replay {
            if info != 0x13ca {
                return Err("expected pairwise M3");
            }
            log(&format!("wifi: EAPOL M3 RX replay={count} data=wrapped"));
            if count <= prev {
                return Err("M3 replay");
            }
            if nonce != &self.anonce[..] {
                return Err("M3 ANonce mismatch");
            }
            let mut check = Zeroizing::new([0u8; 16]);
            mic(&self.ptk[..16], b, &mut check);
            if !bool::from(check[..].ct_eq(&b[MIC])) {
                return Err("M3 MIC failed");
            }
            log("wifi: EAPOL M3 MIC verified");
            if data.len() < 24 || !data.len().is_multiple_of(8) {
                return Err("M3 wrapped length");
            }
            let kw = KwAes128::new_from_slice(&self.ptk[16..32]).map_err(|_| "KEK length")?;
            let mut plain = Zeroizing::new(vec![0; data.len()]);
            let decoded = kw
                .unwrap_key(data, &mut plain)
                .map_err(|_| "M3 unwrap failed")?;
            let gtk = inspect_data(decoded, self.rsne)?;
            // IEEE 802.11 EAPOL-Key RSC, low six octets in PN0..PN5 order.
            let rsc = u64::from_le_bytes(b[65..73].try_into().unwrap());
            if rsc >> 48 != 0 {
                return Err("M3 invalid group counter");
            }
            let mut pair = Zeroizing::new([0; 16]);
            pair.copy_from_slice(&self.ptk[32..48]);
            let mut group = Zeroizing::new([0; 16]);
            group.copy_from_slice(&gtk[8..]);
            self.data_keys = Some(DataKeys {
                pair,
                group,
                id: gtk[6] & 3,
                rsc,
            });
            log("wifi: EAPOL M3 data=RSNE+GTK");
            (0x030au16, &[][..])
        } else {
            if info != 0x008a
                || nonce == [0; 32]
                || nonce == &self.keys.snonce[..]
                || b[MIC] != [0; 16]
            {
                return Err("expected pairwise M1");
            }
            let kind = if data.is_empty() {
                "none"
            } else if data.len() == 22 && data.starts_with(&[221, 20, 0, 15, 172, 4]) {
                "PMKID"
            } else {
                return Err("M1 key data");
            };
            log(&format!("wifi: EAPOL M1 RX replay={count} data={kind}"));
            self.anonce.copy_from_slice(nonce);
            derive(
                &self.keys.pmk,
                &self.ap,
                &self.sta,
                nonce,
                &self.keys.snonce,
                (&mut self.ptk[..]).try_into().unwrap(),
            );
            self.keys.pmk.zeroize();
            self.replay = Some(count);
            self.finished = false;
            (0x010au16, RSNE)
        };
        let mut out = Zeroizing::new(vec![0u8; FIXED + extra.len()]);
        out[0] = b[0];
        out[1] = 3;
        out[2..4].copy_from_slice(&((FIXED - 4 + extra.len()) as u16).to_be_bytes());
        out[4] = 2;
        out[5..7].copy_from_slice(&response.to_be_bytes());
        out[9..17].copy_from_slice(&count.to_be_bytes());
        if !self.finished {
            out[17..49].copy_from_slice(&self.keys.snonce);
            self.keys.snonce.zeroize();
        }
        out[97..99].copy_from_slice(&(extra.len() as u16).to_be_bytes());
        out[FIXED..].copy_from_slice(extra);
        let mut tag = Zeroizing::new([0u8; 16]);
        mic(&self.ptk[..16], &out, &mut tag);
        out[MIC].copy_from_slice(&tag[..]);
        if self.finished {
            self.ptk.zeroize();
            self.anonce.zeroize();
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // IEEE Std 802.11-2012 Annex M.4.3 case 3, M.7 tables M-13 to M-15.
    // All octets below are public examples or synthetic test data.
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }
    const AA: [u8; 6] = [0xa0, 0xa1, 0xa1, 0xa3, 0xa4, 0xa5];
    const SPA: [u8; 6] = [0xb0, 0xb1, 0xb2, 0xb3, 0xb4, 0xb5];
    fn anonce() -> Vec<u8> {
        hex("e0e1e2e3e4e5e6e7e8e9f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff000102030405")
    }
    fn sample() -> Credentials {
        Credentials {
            ssid: Zeroizing::new(vec![0; 8]),
            pmk: Zeroizing::new(hex(
                "0dc0d6eb90555ed6419756b9a15ec3e3209b63df707dd508d14581f8982721af",
            )),
            snonce: Zeroizing::new(hex(
                "c0c1c2c3c4c5c6c7c8c9d0d1d2d3d4d5d6d7d8d9dadbdcdddedfe0e1e2e3e4e5",
            )),
        }
    }
    #[test]
    fn lab_passphrase_boundaries_and_erasure() {
        // Repeated printable characters are valid at both endpoints.
        for (len, valid) in [(7, false), (8, true), (63, true), (64, false)] {
            let mut input = vec![b'~'; len];
            let result = Credentials::new(Zeroizing::new(vec![1]), &mut input);
            assert!(input.iter().all(|&byte| byte == 0));
            assert_eq!(result.is_ok(), valid);
            if !valid {
                assert_eq!(
                    result.err(),
                    Some("passphrase must be 8-63 printable US ASCII characters")
                );
            }
        }
    }

    #[test]
    fn lab_passphrase_rejects_non_ascii_and_control_bytes() {
        for byte in [0, 0x1f, 0x7f, 0x80, 0xff] {
            let mut input = [b'A'; 8];
            input[3] = byte;
            let result = Credentials::new(Zeroizing::new(vec![1]), &mut input);
            assert!(input.iter().all(|&byte| byte == 0));
            assert_eq!(
                result.err(),
                Some("passphrase must be 8-63 printable US ASCII characters")
            );
        }
    }

    #[test]
    fn lab_passphrase_takes_spaces_literally() {
        // Include leading, doubled internal and trailing spaces. Compare
        // against the original bytes, independently of prompt validation.
        let mut input = [b' ', b'A', b'!', b' ', b' ', b'z', b'~', b' '];
        let mut expected = Zeroizing::new([0; 32]);
        pbkdf2::pbkdf2_hmac::<Sha1>(&input, &[1], 4096, &mut *expected);
        let keys = Credentials::new(Zeroizing::new(vec![1]), &mut input).unwrap();
        assert!(input.iter().all(|&byte| byte == 0));
        assert!(keys.pmk[..] == expected[..]);
    }

    #[test]
    fn published_pmk_and_input_erasure() {
        let mut input = [b'a'; 32];
        let keys = Credentials::new(Zeroizing::new(vec![b'Z'; 32]), &mut input).unwrap();
        assert_eq!(input, [0; 32]);
        assert_eq!(keys.ssid.len(), 32);
        assert_eq!(
            *keys.pmk,
            hex("becb93866bb8c3832cb777c2f559807c8c59afcb6eae734885001300a981cc62")
        );
        let mut short = [b'a'; 7];
        assert!(Credentials::new(Zeroizing::new(vec![1]), &mut short).is_err());
        assert_eq!(short, [0; 7]);
    }
    #[test]
    fn published_ptk_and_hmac_sha1_truncation() {
        let k = sample();
        let mut out = [0; 48];
        derive(&k.pmk, &SPA, &AA, &anonce(), &k.snonce, &mut out);
        assert_eq!(out.as_slice(),hex("379f9852d0199236b94e407ce4c00ec847c9edc01c2c6e5b4910caddfb3e51a7b2360c79e9710fdd58bea93deaf06599"));
        // RFC 2202 section 3 test case 5, first 128 bits for descriptor v2.
        let mut tag = [0; 16];
        hmac(&[0x0c; 20], &[b"Test With Truncation"], &mut tag);
        assert_eq!(tag.as_slice(), hex("4c1a03424b55e07fe7f27be1d58bb932"));
    }
    // Independent fixture: Python cryptography aes_key_wrap of RSNE, GTK KDE
    // with a zero test key and dd00 padding. MICs from Python hmac.digest.
    fn incoming(third: bool) -> Vec<u8> {
        let mut b = vec![0u8; 99];
        b[..9].copy_from_slice(&[2, 3, 0, 95, 2, 0, 0x8a, 0, 16]);
        b[16] = 8;
        b[17..49].copy_from_slice(&anonce());
        if third {
            b[3] += 56;
            b[98] = 56;
            b[5..7].copy_from_slice(&[0x13, 0xca]);
            b[16] = 9;
            b[MIC].copy_from_slice(&hex("a1a607215d056c959d1fe99d85eb34a7"));
            b.extend(hex("ede24d41eae62725e697ad40ae18666e3d3c52b70b5d3f5a925f819276a025bd5dd9b9e4d94d02c89dd00a94503e6328f931e7f42cca9acb"));
        }
        b
    }
    fn start() -> Handshake<'static> {
        Handshake::new(AA, SPA, RSNE, sample()).unwrap()
    }
    #[test]
    fn release_only_verified_temporal_keys() {
        let mut quiet = |_: &str| {};
        let mut h = start();
        h.reply(&incoming(false), &mut quiet).unwrap();
        assert!(h.into_data_keys().is_err());
        let mut h = start();
        h.reply(&incoming(false), &mut quiet).unwrap();
        let mut bad = incoming(true);
        bad[81] ^= 1;
        assert!(h.reply(&bad, &mut quiet).is_err());
        assert!(h.into_data_keys().is_err());
        let mut h = start();
        h.reply(&incoming(false), &mut quiet).unwrap();
        h.reply(&incoming(true), &mut quiet).unwrap();
        let keys = h.into_data_keys().unwrap();
        assert_eq!(
            keys.pair.as_slice(),
            hex("b2360c79e9710fdd58bea93deaf06599")
        );
        assert_eq!(*keys.group, [0; 16]);
        assert_eq!(keys.rsc, 0);
    }

    #[test]
    fn complete_exchange_exact_mics_and_no_reinstall() {
        let mut h = start();
        let mut lines = Vec::new();
        let mut log = |s: &str| lines.push(s.to_owned());
        let two = h.reply(&incoming(false), &mut log).unwrap();
        assert_eq!(&two[MIC], hex("694af57b6e869e0a5e866e8295111ecb"));
        assert_eq!(&two[99..], RSNE);
        assert!(h.keys.pmk.is_empty() && h.keys.snonce.is_empty());
        let four = h.reply(&incoming(true), &mut log).unwrap();
        assert_eq!(&four[MIC], hex("96009bb2fcde1bec8e7f63cbbf8f400f"));
        assert_eq!(four.len(), 99);
        assert_eq!(&four[17..49], &[0; 32]);
        assert!(h.ptk.is_empty() && h.anonce.is_empty());
        assert_eq!(
            h.reply(&incoming(true), &mut log).unwrap_err(),
            "handshake stopped"
        );
        assert_eq!(
            lines,
            [
                "wifi: EAPOL M1 RX replay=8 data=none",
                "wifi: EAPOL M3 RX replay=9 data=wrapped",
                "wifi: EAPOL M3 MIC verified",
                "wifi: EAPOL M3 data=RSNE+GTK"
            ]
        );
    }
    #[test]
    fn fail_closed_on_order_length_replay_nonce_or_mic() {
        let mut silent = |_: &str| {};
        assert!(start().reply(&incoming(true), &mut silent).is_err());
        for n in 0..99 {
            assert!(start().reply(&incoming(false)[..n], &mut silent).is_err());
        }
        for (i, v, msg) in [
            (16, 7, "M3 replay"),
            (16, 8, "M3 replay"),
            (17, 3, "M3 ANonce mismatch"),
            (81, 0, "M3 MIC failed"),
            (99, 0, "M3 MIC failed"),
            (5, 0, "expected pairwise M3"),
        ] {
            let mut h = start();
            h.reply(&incoming(false), &mut silent).unwrap();
            let mut b = incoming(true);
            b[i] = v;
            assert_eq!(h.reply(&b, &mut silent).unwrap_err(), msg);
            assert!(h.reply(&incoming(true), &mut silent).is_err());
        }
    }
    #[test]
    fn wrong_secret_cannot_accept_m3() {
        let mut keys = Credentials::new(Zeroizing::new(vec![b'Z'; 32]), &mut [b'b'; 32]).unwrap();
        keys.snonce.copy_from_slice(&sample().snonce);
        let mut h = Handshake::new(AA, SPA, RSNE, keys).unwrap();
        h.reply(&incoming(false), &mut |_| {}).unwrap();
        assert_eq!(
            h.reply(&incoming(true), &mut |_| {}).unwrap_err(),
            "M3 MIC failed"
        );
        assert!(h.finished);
    }
}
