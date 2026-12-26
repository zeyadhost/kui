//! Original clean-room WPA2-PSK (CCMP) four-way handshake supplicant (MIT).
//!
//! EAPOL-Key field offsets and Key Information bits follow IEEE 802.11i and
//! hostap's wire layout (`src/common/wpa_common.h`, `src/rsn_supp/wpa.c`), read
//! as protocol reference only. All crypto primitives come from `super::crypto`.
use super::crypto::{aes_unwrap, hmac_sha1, pbkdf2_hmac_sha1, prf_sha1};
use alloc::{format, string::String, vec, vec::Vec};

const EAPOL_TYPE_KEY: u8 = 3;
const EAPOL_KEY_TYPE_RSN: u8 = 2;

const KEY_INFO_TYPE_MASK: u16 = 0x0007;
const KEY_INFO_SHA1_AES: u16 = 0x0002;
const KEY_INFO_KEY_TYPE: u16 = 0x0008; // 1 = pairwise
const KEY_INFO_ACK: u16 = 0x0080;
const KEY_INFO_MIC: u16 = 0x0100;
const KEY_INFO_SECURE: u16 = 0x0200;
const KEY_INFO_ENCR_KEY_DATA: u16 = 0x1000;

// Offsets from the start of the EAPOL PDU (version byte):
// 0: version, 1: type, 2..4: length (BE), 4: key type, 5..7: key_info (BE),
// 7..9: key_length (BE), 9..17: replay counter, 17..49: nonce, 49..65: IV,
// 65..73: RSC, 73..81: key id/reserved, 81..97: MIC, 97..99: key data len,
// 99..: key data.
const MIC_OFF: usize = 81;
const KEY_DATA_OFF: usize = 99;
const FIXED_KEY_BODY_LEN: usize = 95; // Key descriptor body without key_data

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wpa2Keys {
    pub tk: [u8; 16],
    pub gtk: [u8; 32],
    pub gtk_len: u8,
    pub gtk_idx: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WpaEvent {
    M2Sent,
    Retransmitted,
    Ignored,
    Complete(Wpa2Keys),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    WaitM1,
    WaitM3,
    Done,
    Failed,
}

pub struct Wpa2Supplicant {
    pmk: [u8; 32],
    aa: [u8; 6],
    spa: [u8; 6],
    rsn_ie_full: Vec<u8>, // 802.11 IE including [0x30, len] header for M2 key data
    stage: Stage,
    snonce: [u8; 32],
    anonce: [u8; 32],
    anonce_set: bool,
    kck: [u8; 16],
    kek: [u8; 16],
    tk: [u8; 16],
    m1_replay: u64,
    last_m2: Vec<u8>,
    last_m4: Option<Vec<u8>>,
    retries: u8,
    deadline_ms: u64,
    rng_state: u64,
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn put_be16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_be_bytes());
}

fn ct_eq_16(a: &[u8], b: &[u8]) -> bool {
    if a.len() < 16 || b.len() < 16 {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

impl Wpa2Supplicant {
    /// `passphrase` is used only during PMK derivation and never stored.
    /// `rsn_ie_full` is the complete 802.11 RSN IE (`[0x30, len, body...]`).
    pub fn new(
        passphrase: &[u8],
        ssid_bytes: &[u8],
        our_mac: [u8; 6],
        bssid: [u8; 6],
        rsn_ie_full: &[u8],
        now_ms: u64,
        seed: u64,
    ) -> Result<Self, &'static str> {
        if passphrase.len() < 8 || passphrase.len() > 63 {
            return Err("WPA2 passphrase must be 8..63 characters");
        }
        if ssid_bytes.is_empty() || ssid_bytes.len() > 32 {
            return Err("invalid SSID length");
        }
        if rsn_ie_full.len() < 4 || rsn_ie_full[0] != 0x30 || rsn_ie_full[1] as usize + 2 != rsn_ie_full.len() {
            return Err("invalid RSN IE");
        }
        let mut pmk = [0u8; 32];
        pbkdf2_hmac_sha1(passphrase, ssid_bytes, 4096, &mut pmk);
        let mut snonce = [0u8; 32];
        let mut s = Self {
            pmk,
            aa: bssid,
            spa: our_mac,
            rsn_ie_full: rsn_ie_full.to_vec(),
            stage: Stage::WaitM1,
            snonce,
            anonce: [0; 32],
            anonce_set: false,
            kck: [0; 16],
            kek: [0; 16],
            tk: [0; 16],
            m1_replay: 0,
            last_m2: Vec::new(),
            last_m4: None,
            retries: 0,
            deadline_ms: now_ms,
            rng_state: seed ^ 0x9e37_79b9_7f4a_7c15,
        };
        let nonce = s.next_nonce();
        snonce.copy_from_slice(&nonce);
        s.snonce = snonce;
        Ok(s)
    }

    fn next_bytes(&mut self, out: &mut [u8]) {
        for b in out.iter_mut() {
            let mut x = self.rng_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            self.rng_state = x;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^= x >> 31;
            *b = (x >> 56) as u8;
        }
    }

    fn next_nonce(&mut self) -> [u8; 32] {
        let mut n = [0u8; 32];
        self.next_bytes(&mut n);
        n
    }

    fn derive_ptk(&mut self, anonce: &[u8; 32]) {
        let mut data = Vec::with_capacity(76);
        if self.aa < self.spa {
            data.extend_from_slice(&self.aa);
            data.extend_from_slice(&self.spa);
        } else {
            data.extend_from_slice(&self.spa);
            data.extend_from_slice(&self.aa);
        }
        if anonce.as_slice() < self.snonce.as_slice() {
            data.extend_from_slice(anonce);
            data.extend_from_slice(&self.snonce);
        } else {
            data.extend_from_slice(&self.snonce);
            data.extend_from_slice(anonce);
        }
        let mut ptk = [0u8; 48];
        prf_sha1(&self.pmk, b"Pairwise key expansion", &data, &mut ptk);
        self.kck.copy_from_slice(&ptk[..16]);
        self.kek.copy_from_slice(&ptk[16..32]);
        self.tk.copy_from_slice(&ptk[32..48]);
        ptk.fill(0);
        self.anonce = *anonce;
        self.anonce_set = true;
    }

    fn build_m2(&self, eapol_version: u8, replay: &[u8]) -> Vec<u8> {
        let kd_len = self.rsn_ie_full.len();
        let eapol_len = FIXED_KEY_BODY_LEN + kd_len;
        let mut out = vec![0u8; 4 + eapol_len];
        out[0] = if (1..=2).contains(&eapol_version) { eapol_version } else { 2 };
        out[1] = EAPOL_TYPE_KEY;
        put_be16(&mut out, 2, eapol_len as u16);
        out[4] = EAPOL_KEY_TYPE_RSN;
        // Initial 4-way M2 has SECURE clear (hostap sets SECURE only when sm->ptk_set is already true).
        put_be16(
            &mut out,
            5,
            KEY_INFO_SHA1_AES | KEY_INFO_KEY_TYPE | KEY_INFO_MIC,
        );
        put_be16(&mut out, 7, 0); // RSN M2 key length = 0 (matches hostap)
        out[9..17].copy_from_slice(&replay[..8]);
        out[17..49].copy_from_slice(&self.snonce);
        // 49..81 IV, RSC, key_id remain zero.
        put_be16(&mut out, 97, kd_len as u16);
        out[KEY_DATA_OFF..KEY_DATA_OFF + kd_len].copy_from_slice(&self.rsn_ie_full);
        // MIC over whole EAPOL frame (version..end) with MIC field already zero.
        let mic = hmac_sha1(&self.kck, &out);
        out[MIC_OFF..MIC_OFF + 16].copy_from_slice(&mic[..16]);
        out
    }

    fn build_m4(&self, m3: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; KEY_DATA_OFF];
        out[0] = m3[0];
        out[1] = EAPOL_TYPE_KEY;
        put_be16(&mut out, 2, FIXED_KEY_BODY_LEN as u16);
        out[4] = EAPOL_KEY_TYPE_RSN;
        let m3_ki = be16(&m3[5..7]);
        put_be16(&mut out, 5, (m3_ki & KEY_INFO_SECURE) | KEY_INFO_SHA1_AES | KEY_INFO_KEY_TYPE | KEY_INFO_MIC);
        put_be16(&mut out, 7, 0);
        out[9..17].copy_from_slice(&m3[9..17]);
        put_be16(&mut out, 97, 0);
        let mic = hmac_sha1(&self.kck, &out);
        out[MIC_OFF..MIC_OFF + 16].copy_from_slice(&mic[..16]);
        out
    }

    pub fn on_eapol(&mut self, eapol: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) -> WpaEvent {
        if self.stage == Stage::Failed {
            return WpaEvent::Ignored;
        }
        if eapol.len() < 4 || eapol[1] != EAPOL_TYPE_KEY {
            return WpaEvent::Ignored;
        }
        let len_field = be16(&eapol[2..4]) as usize;
        if len_field < FIXED_KEY_BODY_LEN || eapol.len() < 4 + len_field {
            return WpaEvent::Ignored;
        }
        let pdu = &eapol[..4 + len_field];
        if pdu[4] != EAPOL_KEY_TYPE_RSN {
            return WpaEvent::Ignored;
        }
        let ki = be16(&pdu[5..7]);
        if ki & KEY_INFO_TYPE_MASK != KEY_INFO_SHA1_AES || ki & KEY_INFO_KEY_TYPE == 0 {
            return WpaEvent::Ignored;
        }

        // Message 1: ACK set, MIC clear.
        if ki & KEY_INFO_ACK != 0 && ki & KEY_INFO_MIC == 0 {
            let mut anonce = [0u8; 32];
            anonce.copy_from_slice(&pdu[17..49]);
            if anonce.iter().all(|&b| b == 0) {
                return WpaEvent::Ignored;
            }
            if self.stage == Stage::WaitM3 && self.anonce_set && anonce == self.anonce {
                // AP retransmitted M1: resend exact M2 so PTK stays consistent.
                tx.push(self.last_m2.clone());
                return WpaEvent::Retransmitted;
            }
            if self.stage == Stage::Done {
                // Fresh 4-way rekey initiated by AP.
                self.stage = Stage::WaitM1;
                self.anonce_set = false;
            }
            let replay = u64::from_be_bytes(pdu[9..17].try_into().unwrap());
            self.m1_replay = replay;
            let sn = self.next_nonce();
            self.snonce = sn;
            self.derive_ptk(&anonce);
            let m2 = self.build_m2(pdu[0], &pdu[9..17]);
            self.last_m2 = m2.clone();
            self.stage = Stage::WaitM3;
            self.retries = 0;
            self.deadline_ms = now_ms + 1500;
            tx.push(m2);
            return WpaEvent::M2Sent;
        }

        // Message 3: ACK set, MIC set.
        if ki & KEY_INFO_ACK != 0 && ki & KEY_INFO_MIC != 0 {
            if self.stage == Stage::Done {
                if let Some(m4) = self.last_m4.as_ref() {
                    // Only answer replays we already accepted (same or later counter).
                    let rc = u64::from_be_bytes(pdu[9..17].try_into().unwrap());
                    if rc >= self.m1_replay {
                        tx.push(m4.clone());
                        return WpaEvent::Retransmitted;
                    }
                }
                return WpaEvent::Ignored;
            }
            if self.stage != Stage::WaitM3 {
                return WpaEvent::Ignored;
            }
            let mut tmp = pdu.to_vec();
            let expected = tmp[MIC_OFF..MIC_OFF + 16].to_vec();
            tmp[MIC_OFF..MIC_OFF + 16].fill(0);
            let calc = hmac_sha1(&self.kck, &tmp);
            if !ct_eq_16(&calc[..16], &expected) {
                return WpaEvent::Ignored; // Bad MIC: drop and let AP retransmit.
            }
            let rc = u64::from_be_bytes(pdu[9..17].try_into().unwrap());
            if rc < self.m1_replay {
                return WpaEvent::Ignored; // Stale replay counter.
            }
            self.m1_replay = rc;

            let kd_len = be16(&pdu[97..99]) as usize;
            let Some(key_data) = pdu.get(KEY_DATA_OFF..KEY_DATA_OFF + kd_len) else {
                return WpaEvent::Ignored;
            };
            let gtk_len = be16(&pdu[7..9]) as usize;
            if !(16..=32).contains(&gtk_len) {
                return WpaEvent::Failed(format!("unexpected GTK length {gtk_len}"));
            }

            let plain_kd: Vec<u8> = if ki & KEY_INFO_ENCR_KEY_DATA != 0 {
                if kd_len < 24 || kd_len % 8 != 0 {
                    return WpaEvent::Failed(String::from("invalid wrapped key data length"));
                }
                let Some(unwrapped) = aes_unwrap(&self.kek, key_data) else {
                    return WpaEvent::Failed(String::from("AES key unwrap failed"));
                };
                unwrapped
            } else {
                key_data.to_vec()
            };

            // Find GTK KDE: IE tag 0xdd, OUI 00:0f:ac, data type 0x01.
            let mut found_gtk: Option<[u8; 32]> = None;
            let mut pos = 0usize;
            while pos + 2 <= plain_kd.len() {
                let tag = plain_kd[pos];
                let l = plain_kd[pos + 1] as usize;
                if pos + 2 + l > plain_kd.len() {
                    break;
                }
                let body = &plain_kd[pos + 2..pos + 2 + l];
                if tag == 0xdd && body.len() >= 4 && body[..4] == [0x00, 0x0f, 0xac, 0x01] && body.len() - 4 >= gtk_len {
                    let mut g = [0u8; 32];
                    g[..gtk_len].copy_from_slice(&body[4..4 + gtk_len]);
                    found_gtk = Some(g);
                    break;
                }
                pos += 2 + l;
            }
            let Some(gtk) = found_gtk else {
                return WpaEvent::Failed(String::from("GTK KDE not found in M3"));
            };

            // Send M4 first (plaintext) before caller installs firmware keys.
            let m4 = self.build_m4(pdu);
            self.last_m4 = Some(m4.clone());
            tx.push(m4);
            self.stage = Stage::Done;
            self.retries = 0;
            let mut keys = Wpa2Keys {
                tk: self.tk,
                gtk,
                gtk_len: gtk_len as u8,
                gtk_idx: ((ki >> 4) & 0x03) as u8,
            };
            if keys.gtk_idx == 0 {
                keys.gtk_idx = 1;
            }
            self.kck.fill(0);
            self.kek.fill(0);
            return WpaEvent::Complete(keys);
        }

        WpaEvent::Ignored
    }

    /// Advance timers; retransmits M2 while waiting for M3. Returns Some(Failed)
    /// once retransmissions are exhausted.
    pub fn tick(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) -> Option<WpaEvent> {
        if self.stage != Stage::WaitM3 || now_ms < self.deadline_ms {
            return None;
        }
        if self.retries >= 3 {
            self.stage = Stage::Failed;
            self.kck.fill(0);
            self.kek.fill(0);
            return Some(WpaEvent::Failed(String::from("WPA2 handshake timed out waiting for M3")));
        }
        self.retries += 1;
        self.deadline_ms = now_ms + 1500;
        tx.push(self.last_m2.clone());
        Some(WpaEvent::M2Sent)
    }
}
