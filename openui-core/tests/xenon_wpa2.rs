#![allow(dead_code)]
//! End-to-end WPA2 four-way handshake tests against a simulated hostapd-style AP.
extern crate alloc;
#[path = "../../kernel/src/arch/xenon/crypto.rs"]
mod crypto;
#[path = "../../kernel/src/arch/xenon/wpa2.rs"]
mod wpa2;

use wpa2::{Wpa2Supplicant, WpaEvent, Wpa2Keys};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

const AA: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0x01];
const SPA: [u8; 6] = [0x88, 0x9f, 0xfa, 0x11, 0x22, 0x33];

fn rsn_ie() -> Vec<u8> {
    // [0x30, 18, version(1), group CCMP, 1 pair CCMP, 1 akm PSK]
    hex("30120100000fac040100000fac040100000fac02")
}

fn m1_eapol(anonce: &[u8; 32], replay: u64) -> Vec<u8> {
    let mut e = vec![0u8; 99];
    e[0] = 2;
    e[1] = 3;
    e[2..4].copy_from_slice(&95u16.to_be_bytes());
    e[4] = 2;
    e[5..7].copy_from_slice(&0x008au16.to_be_bytes()); // ver=2 | pairwise | ack
    e[7..9].copy_from_slice(&16u16.to_be_bytes());
    e[9..17].copy_from_slice(&replay.to_be_bytes());
    e[17..49].copy_from_slice(anonce);
    e
}

struct MockAp {
    pmk: [u8; 32],
    anonce: [u8; 32],
    ptk: Option<Vec<u8>>,
    gtk: [u8; 16],
    replay: u64,
}

impl MockAp {
    fn new(pass: &str, ssid: &str) -> Self {
        let mut pmk = [0u8; 32];
        crypto::pbkdf2_hmac_sha1(pass.as_bytes(), ssid.as_bytes(), 4096, &mut pmk);
        Self {
            pmk,
            anonce: core::array::from_fn(|i| (i as u8).wrapping_mul(3).wrapping_add(7)),
            ptk: None,
            gtk: core::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(11)),
            replay: 1,
        }
    }

    fn derive_from_m2(&mut self, m2: &[u8]) -> bool {
        // Verify M2 MIC using our KCK derived from M1 ANonce + M2 SNonce.
        assert!(m2.len() >= 99);
        assert_eq!(m2[1], 3);
        let eapol_len = u16::from_be_bytes([m2[2], m2[3]]) as usize;
        assert_eq!(4 + eapol_len, m2.len());
        assert_eq!(m2[4], 2);
        let ki = u16::from_be_bytes([m2[5], m2[6]]);
        assert_eq!(ki, 0x010a, "initial M2 has MIC+KEY_TYPE+AES and SECURE clear (hostap !ptk_set)");
        assert_eq!(u16::from_be_bytes([m2[7], m2[8]]), 0, "RSN M2 key_length must be 0");

        let mut data = Vec::new();
        if AA <= SPA {
            data.extend_from_slice(&AA);
            data.extend_from_slice(&SPA);
        } else {
            data.extend_from_slice(&SPA);
            data.extend_from_slice(&AA);
        }
        let snonce = &m2[17..49];
        if self.anonce.as_slice() < snonce {
            data.extend_from_slice(&self.anonce);
            data.extend_from_slice(snonce);
        } else {
            data.extend_from_slice(snonce);
            data.extend_from_slice(&self.anonce);
        }
        let mut ptk = vec![0u8; 48];
        crypto::prf_sha1(&self.pmk, b"Pairwise key expansion", &data, &mut ptk);

        let mut tmp = m2.to_vec();
        let got_mic = tmp[81..97].to_vec();
        tmp[81..97].fill(0);
        let want = crypto::hmac_sha1(&ptk[..16], &tmp);
        if got_mic != want[..16] {
            return false;
        }
        let kd_len = u16::from_be_bytes([m2[97], m2[98]]) as usize;
        assert_eq!(&m2[99..99 + kd_len], &rsn_ie(), "M2 must carry station RSN IE");
        self.ptk = Some(ptk);
        true
    }

    fn m3(&self, wrap_gtk: bool) -> Vec<u8> {
        let ptk = self.ptk.as_ref().expect("M2 must succeed before M3");
        // Build GTK KDE: dd, len, OUI+type(00 0f ac 01), GTK(16) = 22 bytes body+hdr?
        // Full IE = tag(1) + len(1) + selector(4) + gtk(16) = 22 bytes total.
        let mut plain = vec![0xddu8, 20];
        plain.extend_from_slice(&[0x00, 0x0f, 0xac, 0x01]);
        plain.extend_from_slice(&self.gtk);
        assert_eq!(plain.len(), 22);
        let kd_wire: Vec<u8> = if wrap_gtk {
            let pad_to = (plain.len() + 7) / 8 * 8;
            plain.resize(pad_to, 0u8);
            plain[22] = 0xdd; // hostapd pads with 0xdd first byte then zeros
            crypto::aes_wrap(&ptk[16..32].try_into().unwrap(), &plain).unwrap()
        } else {
            plain
        };

        let ki: u16 = if wrap_gtk { 0x13ca } else { 0x03ca }; // secure|mic|install|ack|pairwise|sha1 (+encr)
        let eapol_len = 95 + kd_wire.len();
        let mut e = vec![0u8; 4 + eapol_len];
        e[0] = 2;
        e[1] = 3;
        e[2..4].copy_from_slice(&(eapol_len as u16).to_be_bytes());
        e[4] = 2;
        e[5..7].copy_from_slice(&ki.to_be_bytes());
        e[7..9].copy_from_slice(&16u16.to_be_bytes());
        e[9..17].copy_from_slice(&self.replay.to_be_bytes());
        e[17..49].copy_from_slice(&self.anonce);
        e[65..73].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0, 5]); // RSC
        e[97..99].copy_from_slice(&(kd_wire.len() as u16).to_be_bytes());
        e[99..99 + kd_wire.len()].copy_from_slice(&kd_wire);
        let mic = crypto::hmac_sha1(&ptk[..16], &e);
        e[81..97].copy_from_slice(&mic[..16]);
        e
    }

    fn verify_m4(&self, m4: &[u8]) -> bool {
        let ptk = self.ptk.as_ref().unwrap();
        assert_eq!(m4.len(), 99);
        assert_eq!(u16::from_be_bytes([m4[2], m4[3]]), 95);
        assert_eq!(u16::from_be_bytes([m4[5], m4[6]]), 0x030a);
        assert_eq!(u16::from_be_bytes([m4[7], m4[8]]), 0);
        let mut tmp = m4.to_vec();
        let mic = tmp[81..97].to_vec();
        tmp[81..97].fill(0);
        let calc = crypto::hmac_sha1(&ptk[..16], &tmp);
        mic == calc[..16]
    }
}

#[test]
fn full_wpa2_psk_handshake_with_encrypted_gtk() {
    let pass = "correct horse battery staple";
    let ssid = "KuiHomeWiFi";
    let mut ap = MockAp::new(pass, ssid);
    let mut sm = Wpa2Supplicant::new(
        pass.as_bytes(),
        ssid.as_bytes(),
        SPA,
        AA,
        &rsn_ie(),
        0,
        0xdead_beef_1234_5678,
    )
    .unwrap();

    // Ignores non-EAPOL / malformed frames.
    let mut tx = Vec::new();
    assert_eq!(sm.on_eapol(&[0, 1, 0, 0], 0, &mut tx), WpaEvent::Ignored);
    assert!(tx.is_empty());

    let m1 = m1_eapol(&ap.anonce, ap.replay);
    assert_eq!(sm.on_eapol(&m1, 10, &mut tx), WpaEvent::M2Sent);
    assert_eq!(tx.len(), 1);
    let m2_first = tx.pop().unwrap();

    // AP retransmits M1 (lost M2): supplicant must resend identical M2 and keep PTK.
    assert_eq!(sm.on_eapol(&m1, 1200, &mut tx), WpaEvent::Retransmitted);
    assert_eq!(tx.pop().unwrap(), m2_first);

    assert!(ap.derive_from_m2(&m2_first), "AP verified M2 MIC");

    let m3 = ap.m3(true);
    assert_eq!(sm.on_eapol(&m3, 50, &mut tx), {
        // Should complete.
        WpaEvent::Complete(Wpa2Keys {
            tk: ap.ptk.as_ref().unwrap()[32..48].try_into().unwrap(),
            gtk: {
                let mut g = [0u8; 32];
                g[..16].copy_from_slice(&ap.gtk);
                g
            },
            gtk_len: 16,
            gtk_idx: 1,
        })
    });
    assert_eq!(tx.len(), 1);
    assert!(ap.verify_m4(&tx[0]), "AP verified M4 MIC");

    // Duplicate M3 (lost M4): resends cached M4 without re-running key install.
    let mut tx2 = Vec::new();
    assert_eq!(sm.on_eapol(&m3, 80, &mut tx2), WpaEvent::Retransmitted);
    assert_eq!(tx2.len(), 1);
}

#[test]
fn unencrypted_kde_and_mic_corruption_and_wrong_password() {
    let pass = "passphrase123";
    let mut ap = MockAp::new(pass, "TestNet");
    let mut sm = Wpa2Supplicant::new(pass.as_bytes(), b"TestNet", SPA, AA, &rsn_ie(), 0, 42).unwrap();
    let mut tx = Vec::new();
    sm.on_eapol(&m1_eapol(&ap.anonce, 1), 0, &mut tx);
    let m2 = tx.pop().unwrap();
    assert!(ap.derive_from_m2(&m2));

    // Tampered MIC M3 must be ignored (not accepted, no M4).
    let mut bad = ap.m3(true);
    bad[60] ^= 0x40;
    assert_eq!(sm.on_eapol(&bad, 20, &mut tx), WpaEvent::Ignored);
    assert!(tx.is_empty());

    // Valid unencrypted key data path also works.
    let m3_plain = ap.m3(false);
    assert!(matches!(sm.on_eapol(&m3_plain, 30, &mut tx), WpaEvent::Complete(_)));
    assert_eq!(tx.len(), 1);

    // Wrong password: AP cannot verify M2 MIC.
    let mut ap2 = MockAp::new("wrong password", "TestNet");
    let mut sm2 = Wpa2Supplicant::new(pass.as_bytes(), b"TestNet", SPA, AA, &rsn_ie(), 0, 99).unwrap();
    let mut tx2 = Vec::new();
    sm2.on_eapol(&m1_eapol(&ap2.anonce, 1), 0, &mut tx2);
    assert!(!ap2.derive_from_m2(&tx2[0]), "wrong PMK must produce invalid M2 MIC");

    // Timeout retransmits M2 three times then fails cleanly.
    let mut sm3 = Wpa2Supplicant::new(pass.as_bytes(), b"TestNet", SPA, AA, &rsn_ie(), 0, 7).unwrap();
    let mut tx3 = Vec::new();
    sm3.on_eapol(&m1_eapol(&ap.anonce, 1), 0, &mut tx3);
    tx3.clear();
    for t in [1600, 3200, 4800] {
        assert!(matches!(sm3.tick(t, &mut tx3), Some(WpaEvent::M2Sent)));
        assert_eq!(tx3.len(), 1);
        tx3.clear();
    }
    assert!(matches!(sm3.tick(7000, &mut tx3), Some(WpaEvent::Failed(_))));
    assert!(tx3.is_empty());
}

#[test]
fn passphrase_bounds_checked() {
    assert!(Wpa2Supplicant::new(b"short", b"SSID", SPA, AA, &rsn_ie(), 0, 1).is_err());
    let long = vec![b'a'; 64];
    assert!(Wpa2Supplicant::new(&long, b"SSID", SPA, AA, &rsn_ie(), 0, 1).is_err());
    assert!(Wpa2Supplicant::new(b"goodpassword", b"", SPA, AA, &rsn_ie(), 0, 1).is_err());
}
