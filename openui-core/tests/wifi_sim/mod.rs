#![allow(dead_code)]
//! Shared simulated Marvell 88W8786U radio + WPA2 AP + DHCP/DNS/ICMP/TCP/HTTP server
//! for host tests and QEMU usb-redir EHCI integration tests.
use super::{crypto, wifi};

pub const OPEN_BSSID: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0x06];
pub const WPA_BSSID: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0x11];
pub const SECRET_PASS: &str = "lab-passphrase-123";
pub const OPEN_SSID: &str = "KuiOpenLab";
pub const WPA_SSID: &str = "KuiSecureLab";
const ROUTER_IP: [u8; 4] = [192, 168, 50, 1];
const ROUTER_MAC: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x01];
const CLIENT_IP: [u8; 4] = [192, 168, 50, 50];
pub const OUR_MAC: [u8; 6] = [0x88, 0x9f, 0xfa, 0x16, 0x0c, 0x11];

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn put_be16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_be_bytes());
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn put_be32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

pub fn cmd_frame(seq: u16, cmd: u16, result: u16, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 12 + body.len()];
    out[..4].copy_from_slice(&wifi::USB_TYPE_CMD.to_le_bytes());
    out[4..6].copy_from_slice(&(cmd | 0x8000).to_le_bytes());
    out[6..8].copy_from_slice(&((8 + body.len()) as u16).to_le_bytes());
    out[8..10].copy_from_slice(&seq.to_le_bytes());
    out[10..12].copy_from_slice(&result.to_le_bytes());
    out[12..].copy_from_slice(body);
    out
}

pub fn rsn_ie_body() -> [u8; 20] {
    wifi::wpa2_rsn_ie_body()
}

pub fn sample_ap_entry(ch: u8, bssid: [u8;6], rssi: u8, ssid: &str, wpa: bool) -> Vec<u8> {
    let mut ie = vec![0u8, ssid.len() as u8];
    ie.extend_from_slice(ssid.as_bytes());
    ie.extend_from_slice(&[3, 1, ch]);
    if wpa {
        ie.push(0x30);
        ie.push(rsn_ie_body().len() as u8);
        ie.extend_from_slice(&rsn_ie_body());
    }
    // Supported Rates IE with basic-rate bits on 1/2/5.5/11.
    ie.extend_from_slice(&[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
    let mut entry = Vec::new();
    entry.extend_from_slice(&bssid);
    entry.push(rssi);
    entry.extend_from_slice(&[0u8; 8]);
    entry.extend_from_slice(&100u16.to_le_bytes());
    let cap: u16 = if wpa { 0x0411 } else { 0x0401 };
    entry.extend_from_slice(&cap.to_le_bytes());
    entry.extend_from_slice(&ie);
    let mut out = Vec::new();
    out.extend_from_slice(&(entry.len() as u16).to_le_bytes());
    out.extend_from_slice(&entry);
    out
}

pub fn wrap_rxpd_snap(eth: &[u8], bssid: &[u8;6]) -> Vec<u8> {
    // Firmware converts 802.11 data to 802.3 + LLC/SNAP header on RX:
    // rxpd (20 bytes, offset 20) + dst(6)+src(6)+len(2) + aa aa 03 00 00 00 + type(2) + payload.
    let mut out = vec![0u8; 20];
    out[0] = 0;
    out[1] = 0;
    out[4..6].copy_from_slice(&20u16.to_le_bytes()); // rx_pkt_offset
    let mut frame = Vec::new();
    frame.extend_from_slice(&eth[..6]); // dst
    frame.extend_from_slice(&eth[6..12]); // src
    let rest_len = 8 + (eth.len() - 14);
    frame.extend_from_slice(&(rest_len as u16).to_be_bytes()); // 802.3 length field (ignored by parser)
    frame.extend_from_slice(&[0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00]);
    frame.extend_from_slice(&eth[12..14]); // snap_type = ethertype
    frame.extend_from_slice(&eth[14..]);
    out[2..4].copy_from_slice(&((frame.len()) as u16).to_le_bytes()); // rx_pkt_length
    let _ = bssid;
    out.extend_from_slice(&frame);
    out
}

pub fn wrap_ip(mac_src: [u8; 6], mac_dst: [u8; 6], src: [u8; 4], dst: [u8; 4], proto: u8, payload: &[u8]) -> Vec<u8> {
    let mut ip = vec![0u8; 20];
    ip[0] = 0x45;
    put_be16(&mut ip, 2, (20 + payload.len()) as u16);
    ip[8] = 64;
    ip[9] = proto;
    ip[12..16].copy_from_slice(&src);
    ip[16..20].copy_from_slice(&dst);
    ip.extend_from_slice(payload);
    let mut f = mac_dst.to_vec();
    f.extend_from_slice(&mac_src);
    f.extend_from_slice(&0x0800u16.to_be_bytes());
    f.extend_from_slice(&ip);
    f
}

fn tcp_checksum(src: [u8;4], dst: [u8;4], seg: &[u8]) -> u16 {
    let mut buf = Vec::with_capacity(12 + seg.len());
    buf.extend_from_slice(&src);
    buf.extend_from_slice(&dst);
    buf.push(0);
    buf.push(6);
    buf.extend_from_slice(&(seg.len() as u16).to_be_bytes());
    buf.extend_from_slice(seg);
    let mut s = 0u32;
    for (i, &v) in buf.iter().enumerate() {
        if i % 2 == 0 { s += u32::from(v) << 8 } else { s += u32::from(v) }
    }
    while s >> 16 != 0 { s = (s & 0xffff) + (s >> 16); }
    !(s as u16)
}

fn csum_sum(b: &[u8]) -> u16 {
    let mut s = 0u32;
    for (i, &v) in b.iter().enumerate() {
        if i % 2 == 0 { s += u32::from(v) << 8 } else { s += u32::from(v) }
    }
    while s >> 16 != 0 { s = (s & 0xffff) + (s >> 16); }
    s as u16
}

pub struct ApSim {
    bssid: [u8; 6],
    ssid: &'static str,
    wpa: bool,
    pass: &'static str,
    pmk: [u8; 32],
    anonce: [u8; 32],
    snonce: [u8; 32],
    ptk: Vec<u8>,
    gtk: [u8; 16],
    replay: u64,
    expect_m3_at: Option<u64>,
    m4_ok: bool,
}

impl ApSim {
    fn new(bssid: [u8; 6], ssid: &'static str, wpa: bool, pass: &'static str) -> Self {
        let mut pmk = [0u8; 32];
        crypto::pbkdf2_hmac_sha1(pass.as_bytes(), ssid.as_bytes(), 4096, &mut pmk);
        Self {
            bssid,
            ssid,
            wpa,
            pass,
            pmk,
            anonce: [0x11; 32],
            snonce: [0; 32],
            ptk: Vec::new(),
            gtk: core::array::from_fn(|i| (i as u8).wrapping_mul(3).wrapping_add(0x40)),
            replay: 1,
            expect_m3_at: None,
            m4_ok: false,
        }
    }

    fn m1(&self) -> Vec<u8> {
        let mut e = vec![0u8; 99];
        e[0] = 2;
        e[1] = 3;
        put_be16(&mut e, 2, 95);
        e[4] = 2;
        put_be16(&mut e, 5, 0x008a);
        put_be16(&mut e, 7, 16);
        e[9..17].copy_from_slice(&self.replay.to_be_bytes());
        e[17..49].copy_from_slice(&self.anonce);
        e
    }

    fn ptk_for_nonce(&self, snonce: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        if self.bssid <= OUR_MAC {
            data.extend_from_slice(&self.bssid);
            data.extend_from_slice(&OUR_MAC);
        } else {
            data.extend_from_slice(&OUR_MAC);
            data.extend_from_slice(&self.bssid);
        }
        if self.anonce.as_slice() < snonce {
            data.extend_from_slice(&self.anonce);
            data.extend_from_slice(snonce);
        } else {
            data.extend_from_slice(snonce);
            data.extend_from_slice(&self.anonce);
        }
        let mut ptk = vec![0u8; 48];
        crypto::prf_sha1(&self.pmk, b"Pairwise key expansion", &data, &mut ptk);
        ptk
    }

    fn on_eapol(&mut self, eapol: &[u8], now: u64, out_eapol: &mut Vec<Vec<u8>>) {
        if !self.wpa || eapol.len() < 99 || eapol[1] != 3 {
            return;
        }
        let ki = be16(&eapol[5..7]);
        let kd_len = be16(&eapol[97..99]) as usize;
        if ki & 0x0080 != 0 {
            return; // ACK flag is AP->STA direction (M1/M3), never STA->AP.
        }
        let nonce_zero = eapol[17..49].iter().all(|&b| b == 0);
        if kd_len > 0 && !nonce_zero {
            // M2 from station (ACK clear, MIC set, SNonce + RSN IE present).
            let snonce = &eapol[17..49];
            let ptk = self.ptk_for_nonce(snonce);
            let mut tmp = eapol.to_vec();
            let mic = tmp[81..97].to_vec();
            tmp[81..97].fill(0);
            if crypto::hmac_sha1(&ptk[..16], &tmp)[..16] != mic[..16] {
                // Real APs silently drop M2 with wrong MIC.
                return;
            }
            self.ptk = ptk;
            self.snonce = snonce.try_into().unwrap();

            // Build M3 with wrapped GTK KDE.
            let mut kd = vec![0xddu8, 20, 0x00, 0x0f, 0xac, 0x01];
            kd.extend_from_slice(&self.gtk);
            kd.resize(24, 0);
            kd[22] = 0xdd;
            let wrapped = crypto::aes_wrap(&self.ptk[16..32].try_into().unwrap(), &kd).unwrap();
            let elen = 95 + wrapped.len();
            let mut m3 = vec![0u8; 4 + elen];
            m3[0] = 2;
            m3[1] = 3;
            put_be16(&mut m3, 2, elen as u16);
            m3[4] = 2;
            put_be16(&mut m3, 5, 0x13ca);
            put_be16(&mut m3, 7, 16);
            m3[9..17].copy_from_slice(&self.replay.to_be_bytes());
            m3[17..49].copy_from_slice(&self.anonce);
            put_be16(&mut m3, 97, wrapped.len() as u16);
            m3[99..99 + wrapped.len()].copy_from_slice(&wrapped);
            let mic = crypto::hmac_sha1(&self.ptk[..16], &m3);
            m3[81..97].copy_from_slice(&mic[..16]);
            self.replay += 1;
            out_eapol.push(m3);
            let _ = now;
        } else if ki & 0x0100 != 0 && eapol.len() >= 99 {
            // M4 from station (ACK clear, MIC set, zero nonce and empty key data).
            let mut tmp = eapol.to_vec();
            let mic = tmp[81..97].to_vec();
            tmp[81..97].fill(0);
            if !self.ptk.is_empty() && crypto::hmac_sha1(&self.ptk[..16], &tmp)[..16] == mic[..16] {
                self.m4_ok = true;
            }
            let _ = kd_len;
        }
    }
}

pub struct DelayedFrame {
    at_ms: u64,
    is_data: bool,
    bytes: Vec<u8>,
}

pub struct SimMarvell {
    pub now_ms: u64,
    pub cmd_rx: Vec<DelayedFrame>,
    pub data_rx: Vec<DelayedFrame>,
    pub cmd_tx_log: Vec<Vec<u8>>,
    pub our_client_mac: [u8; 6],
    pub associated: Option<[u8; 6]>,
    pub assoc_ok_count: usize,
    pub m4_ok: bool,
    pub m4_seen_ms: Option<u64>,
    pub first_ptk_cmd_ms: Option<u64>,
    pub ptk_match_ok: bool,
    pub gtk_match_ok: bool,
    pub keys_installed: u32,
    pub aps: Vec<ApSim>, // [0] open, [1] WPA2
    // Router services on data port:
    pub router_dhcp_lease_ms: u64,
    // Simple TCP/HTTP server state (single active server conn)
    pub srv_port: u16,
    pub srv_est: bool,
    pub srv_isn: u32,
    pub srv_rcv_nxt: u32,
    pub srv_req: Vec<u8>,
    pub srv_resp: Vec<u8>,
    pub srv_acked: usize,
    pub srv_sent: Vec<(usize, Vec<u8>, u64)>,
    pub srv_fin_sent: bool,
    pub retransmits_seen: usize,
    pub booted_fw: bool,
    pub key_api_major: u8,
    pub tcp_cli_port: u16,
    pub m1_resend: Option<(usize, u64, u8)>,
    pub srv_peer_fin: bool,
}

impl SimMarvell {
    pub fn new() -> Self {
        Self {
            now_ms: 0,
            cmd_rx: Vec::new(),
            data_rx: Vec::new(),
            cmd_tx_log: Vec::new(),
            our_client_mac: OUR_MAC,
            associated: None,
            assoc_ok_count: 0,
            m4_ok: false,
            m4_seen_ms: None,
            first_ptk_cmd_ms: None,
            ptk_match_ok: false,
            gtk_match_ok: false,
            keys_installed: 0,
            aps: vec![
                ApSim::new(OPEN_BSSID, OPEN_SSID, false, ""),
                ApSim::new(WPA_BSSID, WPA_SSID, true, SECRET_PASS),
            ],
            router_dhcp_lease_ms: 120_000,
            srv_port: 0,
            srv_est: false,
            srv_isn: 0x7777_0000,
            srv_rcv_nxt: 0,
            srv_req: Vec::new(),
            srv_resp: Vec::new(),
            srv_acked: 0,
            srv_sent: Vec::new(),
            srv_fin_sent: false,
            retransmits_seen: 0,
            booted_fw: false,
            key_api_major: 2,
            tcp_cli_port: 0,
            m1_resend: None,
            srv_peer_fin: false,
        }
    }

    fn push_delayed(&mut self, is_data: bool, bytes: Vec<u8>, delay_ms: u64) {
        let at = self.now_ms + delay_ms;
        self.cmd_rx.retain(|f| !(f.at_ms <= self.now_ms && !is_data && false));
        if is_data {
            self.data_rx.push(DelayedFrame { at_ms: at, is_data: true, bytes });
        } else {
            self.cmd_rx.push(DelayedFrame { at_ms: at, is_data: false, bytes });
        }
    }

    fn send_eth_to_client(&mut self, eth: Vec<u8>) {
        // Firmware RX frame uses SNAP header, eth already standard Ethernet II.
        let pkt = wrap_rxpd_snap(&eth, &OPEN_BSSID);
        self.push_delayed(true, pkt, 2);
    }

    fn send_eapol_from_ap(&mut self, bssid: [u8; 6], eapol: Vec<u8>) {
        let mut eth = Vec::with_capacity(14 + eapol.len());
        eth.extend_from_slice(&self.our_client_mac);
        eth.extend_from_slice(&bssid);
        eth.extend_from_slice(&0x888eu16.to_be_bytes());
        eth.extend_from_slice(&eapol);
        self.send_eth_to_client(eth);
    }

    fn router_send_ip(&mut self, src_ip: [u8;4], dst_ip: [u8;4], proto: u8, payload: &[u8]) {
        // Compute IP checksum.
        let mut eth = wrap_ip(ROUTER_MAC, self.our_client_mac, src_ip, dst_ip, proto, payload);
        let cs = {
            let ip = &eth[14..34];
            let mut s = 0u32;
            for (i, &v) in ip.iter().enumerate() { if i%2==0 { s += u32::from(v)<<8 } else { s += u32::from(v) } }
            while s >> 16 != 0 { s = (s & 0xffff) + (s >> 16); }
            !(s as u16)
        };
        put_be16(&mut eth, 14 + 10, cs);
        self.send_eth_to_client(eth);
    }

    fn router_send_tcp(&mut self, seq: u32, ack: u32, flags: u8, data: &[u8]) {
        let mut seg = vec![0u8; 20 + data.len()];
        put_be16(&mut seg, 0, self.srv_port);
        put_be16(&mut seg, 2, self.tcp_cli_port);
        put_be32(&mut seg, 4, seq);
        put_be32(&mut seg, 8, ack);
        seg[12] = 5 << 4;
        seg[13] = flags;
        put_be16(&mut seg, 14, 65535);
        seg[20..].copy_from_slice(data);
        let cs = tcp_checksum(ROUTER_IP, CLIENT_IP, &seg);
        put_be16(&mut seg, 16, cs);
        self.router_send_ip(ROUTER_IP, CLIENT_IP, 6, &seg);
    }
}

impl SimMarvell {
    pub fn clear_cmd_inbox(&mut self) {
        self.cmd_rx.clear();
    }

    fn on_cmd_out(&mut self, frame: &[u8]) {
        if frame.starts_with(b"MRVL") {
            assert!(!self.booted_fw, "MRVL sent to already running firmware");
            self.booted_fw = true;
            // ack then EVENT_INIT_DONE (type 7)
            self.push_delayed(false, vec![2, 0, 0, 0, 0, 0, 0, 0], 2);
            let mut ev = Vec::new();
            ev.extend_from_slice(&wifi::USB_TYPE_EVENT.to_le_bytes());
            ev.extend_from_slice(&7u32.to_le_bytes());
            self.push_delayed(false, ev, 8);
            return;
        }
        assert!(frame.len() >= 12);
        assert_eq!(u32::from_le_bytes(frame[0..4].try_into().unwrap()), wifi::USB_TYPE_CMD);
        let cmd = u16::from_le_bytes([frame[4], frame[5]]);
        let seq = u16::from_le_bytes([frame[8], frame[9]]);
        self.cmd_tx_log.push(frame.to_vec());
        match cmd {
            0x0006 => {
                // Scan command -> return all APs in our lab (filtered to requested channels).
                let mut body = Vec::new();
                let e1 = sample_ap_entry(6, OPEN_BSSID, 42, OPEN_SSID, false);
                let e2 = sample_ap_entry(11, WPA_BSSID, 38, WPA_SSID, true);
                let total = e1.len() + e2.len();
                body.extend_from_slice(&(total as u16).to_le_bytes());
                body.push(2);
                body.extend_from_slice(&e1);
                body.extend_from_slice(&e2);
                self.push_delayed(false, cmd_frame(seq, cmd, 0, &body), 5);
            }
            wifi::CMD_80211_ASSOCIATE => {
                assert_eq!(frame[0..4], wifi::USB_TYPE_CMD.to_le_bytes());
                let bssid: [u8; 6] = frame[12..18].try_into().unwrap();
                let ok = self.aps.iter().any(|a| a.bssid == bssid);
                if ok {
                    self.associated = Some(bssid);
                    self.assoc_ok_count += 1;
                    let mut rbody = vec![0x11, 0x04, 0x00, 0x00, 0x01, 0xc0]; // cap, status 0, aid 0xc001
                    rbody.resize(6, 0);
                    self.push_delayed(false, cmd_frame(seq, cmd, 0, &rbody), 15);
                    self.push_delayed(false, {
                        let mut ev = Vec::new();
                        ev.extend_from_slice(&wifi::USB_TYPE_EVENT.to_le_bytes());
                        ev.extend_from_slice(&wifi::EVENT_LINK_SENSED.to_le_bytes());
                        ev
                    }, 20);
                    // If WPA AP: start 4-way after 40 ms.
                    if let Some(pos) = self.aps.iter().position(|a| a.bssid == bssid && a.wpa) {
                        let m1 = self.aps[pos].m1();
                        self.send_eapol_from_ap(bssid, m1);
                        self.m1_resend = Some((pos, self.now_ms + 700, 0));
                    }
                } else {
                    self.push_delayed(false, cmd_frame(seq, cmd, 0x8000, &[]), 15);
                }
            }
            wifi::CMD_KEY_MATERIAL => {
                assert_eq!(u16::from_le_bytes([frame[12], frame[13]]), 1);
                let is_v2 = frame.len() == 70;
                let is_v1 = frame.len() == 40;
                assert!(is_v2 || is_v1, "unexpected KEY_MATERIAL frame length {}", frame.len());
                let (pairwise, key_slice) = if is_v2 {
                    let mac_bcast = frame[18..24] == [0xff; 6];
                    assert_eq!(u16::from_le_bytes([frame[36], frame[37]]), 16);
                    assert_eq!(frame[25], 2); // KEY_TYPE_ID_AES
                    (!mac_bcast, &frame[38..54])
                } else {
                    let ki = u16::from_le_bytes([frame[20], frame[21]]);
                    assert_eq!(u16::from_le_bytes([frame[22], frame[23]]), 16);
                    (ki & 2 != 0, &frame[24..40])
                };
                if pairwise && self.first_ptk_cmd_ms.is_none() {
                    self.first_ptk_cmd_ms = Some(self.now_ms);
                }
                if let Some(b) = self.associated {
                    if let Some(ap) = self.aps.iter().find(|a| a.bssid == b && a.wpa) {
                        if pairwise {
                            assert_eq!(key_slice, &ap.ptk[32..48], "PTK TK mismatch!");
                            self.ptk_match_ok = true;
                        } else {
                            assert_eq!(key_slice, &ap.gtk[..], "GTK mismatch!");
                            self.gtk_match_ok = true;
                        }
                        self.keys_installed += 1;
                    }
                }
                self.push_delayed(false, cmd_frame(seq, cmd, 0, &[]), 3);
            }
            wifi::CMD_80211_DEAUTHENTICATE => {
                self.push_delayed(false, cmd_frame(seq, cmd, 0, &[]), 5);
            }
            0x00a9 => {
                // Framed FUNC_INIT (safe state probe in boot ROM, real init once running).
                if !self.booted_fw {
                    assert_eq!(frame.len(), 12, "probe FUNC_INIT must be 12 bytes");
                    self.push_delayed(false, vec![1, 0, 0, 0, 0, 0, 0, 0], 2);
                } else {
                    self.push_delayed(false, cmd_frame(seq, 0x00a9, 0, &[]), 2);
                }
            }
            0x0003 => {
                assert!(self.booted_fw);
                // hw_spec 63 bytes: hw_if_ver(2), version(2), res(2), mcast(2), mac(6) at body 8..14, etc.
                let mut body = vec![0u8; 63];
                body[0..2].copy_from_slice(&1u16.to_le_bytes());
                body[8..14].copy_from_slice(&self.our_client_mac);
                body[14..16].copy_from_slice(&0x0010u16.to_le_bytes()); // region code
                body[18..22].copy_from_slice(&0x2b0c8703u32.to_le_bytes()); // fw release number
                // Append API_REV TLV (type 0x01C7, len 4, api_id 1, major, minor).
                body.extend_from_slice(&0x01c7u16.to_le_bytes());
                body.extend_from_slice(&4u16.to_le_bytes());
                body.extend_from_slice(&1u16.to_le_bytes());
                body.push(self.key_api_major);
                body.push(1);
                self.push_delayed(false, cmd_frame(seq, 0x0003, 0, &body), 3);
            }
            0x00d9 => {
                assert_eq!(frame.len(), 20, "RECONFIGURE_TX_BUFF must be 20 wire bytes");
                assert_eq!(u16::from_le_bytes([frame[12], frame[13]]), 1);
                assert_eq!(u16::from_le_bytes([frame[14], frame[15]]), 2048);
                self.push_delayed(false, cmd_frame(seq, 0x00d9, 0, &[]), 2);
            }
            0x0028 => {
                assert_eq!(frame.len(), 16, "MAC_CONTROL must be 16 wire bytes");
                let filt = u32::from_le_bytes([frame[12], frame[13], frame[14], frame[15]]);
                assert_eq!(filt, 0x0001_0013, "MAC_CONTROL filter must be 0x10013");
                self.push_delayed(false, cmd_frame(seq, 0x0028, 0, &[]), 2);
            }
            other => panic!("unexpected firmware command {other:#x}"),
        }
    }

    fn on_data_out(&mut self, frame: &[u8]) {
        let off = u16::from_le_bytes([frame[4], frame[5]]) as usize;
        let len = u16::from_le_bytes([frame[2], frame[3]]) as usize;
        assert!(off == 20 || off == 24, "tx_pkt_offset must be 20 or 24, got {off}");
        assert!(off + len <= frame.len(), "frame must contain full eth payload");
        assert_ne!((off + len) % 512, 0, "EP2 OUT transfer must never be a multiple of 512 (ZLP risk)");
        let eth = &frame[off..off + len];
        assert_eq!(eth.len(), len);
        let et = be16(&eth[12..14]);
        if et == 0x888e {
            // EAPOL to BSSID.
            let dst: [u8; 6] = eth[..6].try_into().unwrap();
            let replies = {
                if let Some(ap) = self.aps.iter_mut().find(|a| a.bssid == dst) {
                    let mut r = Vec::new();
                    ap.on_eapol(&eth[14..], self.now_ms, &mut r);
                    if ap.m4_ok && self.m4_seen_ms.is_none() {
                        self.m4_seen_ms = Some(self.now_ms);
                    }
                    self.m4_ok |= ap.m4_ok;
                    r
                } else {
                    Vec::new()
                }
            };
            if !replies.is_empty() {
                self.m1_resend = None;
            }
            for r in replies {
                self.send_eapol_from_ap(dst, r);
            }
            return;
        }

        // IP router services (ARP, DHCP, ICMP, DNS, TCP).
        if et == 0x0806 {
            if be16(&eth[20..22]) == 1 {
                let tpa: [u8; 4] = eth[38..42].try_into().unwrap();
                if tpa == ROUTER_IP {
                    let sha: [u8; 6] = eth[22..28].try_into().unwrap();
                    let spa: [u8; 4] = eth[28..32].try_into().unwrap();
                    let mut f = vec![0u8; 42];
                    f[..6].copy_from_slice(&sha);
                    f[6..12].copy_from_slice(&ROUTER_MAC);
                    put_be16(&mut f, 12, 0x0806);
                    put_be16(&mut f, 14, 1);
                    put_be16(&mut f, 16, 0x0800);
                    f[18] = 6; f[19] = 4;
                    put_be16(&mut f, 20, 2);
                    f[22..28].copy_from_slice(&ROUTER_MAC);
                    f[28..32].copy_from_slice(&ROUTER_IP);
                    f[32..38].copy_from_slice(&sha);
                    f[38..42].copy_from_slice(&spa);
                    self.send_eth_to_client(f);
                }
            }
            return;
        }
        if et != 0x0800 || eth.len() < 34 {
            return;
        }
        let ip = &eth[14..];
        let ihl = ((ip[0] & 0xf) as usize) * 4;
        let total = be16(&ip[2..4]) as usize;
        if total < ihl || 14 + total > eth.len() {
            return;
        }
        let sip: [u8;4] = ip[12..16].try_into().unwrap();
        let seg = &ip[ihl..total];
        match ip[9] {
            17 => {
                if seg.len() < 8 { return; }
                let sport = be16(&seg[0..2]);
                let dport = be16(&seg[2..4]);
                let body = &seg[8..];
                if dport == 67 && body.len() >= 240 {
                    let mut p = 240;
                    let mut mt = 0u8;
                    while p < body.len() && body[p] != 255 {
                        let c = body[p];
                        if c == 0 { p += 1; continue; }
                        if p + 1 >= body.len() { break; }
                        let l = body[p+1] as usize;
                        if c == 53 && l == 1 && p + 2 < body.len() { mt = body[p+2]; }
                        p += 2 + l;
                    }
                    let msg = if mt == 1 { 2u8 } else { 5u8 };
                    let mut d = vec![0u8;236];
                    d[0]=2;d[1]=1;d[2]=6;d[4..8].copy_from_slice(&body[4..8]);d[16..20].copy_from_slice(&CLIENT_IP);
                    let mut b = vec![99,130,83,99,53,1,msg,1,4,255,255,255,0,3,4,192,168,50,1,6,4,192,168,50,1,54,4,192,168,50,1,51,4,0,0,0,120,255];
                    d.append(&mut b);
                    let mut u = vec![0u8,67,0,68,((8+d.len())>>8) as u8,((8+d.len())&0xff) as u8,0,0];
                    u.extend_from_slice(&d);
                    self.router_send_ip(ROUTER_IP, [255,255,255,255], 17, &u);
                } else if dport == 53 && body.len() > 12 {
                    // DNS A record for openui.lab -> ROUTER_IP.
                    let id = be16(body);
                    let mut q_end = 12;
                    while q_end < body.len() && body[q_end] != 0 { q_end += 1 + body[q_end] as usize; }
                    let mut r = Vec::new();
                    r.extend_from_slice(&id.to_be_bytes());
                    r.extend_from_slice(&0x8180u16.to_be_bytes());
                    r.extend_from_slice(&1u16.to_be_bytes());
                    r.extend_from_slice(&1u16.to_be_bytes());
                    r.extend_from_slice(&[0u8; 4]);
                    r.extend_from_slice(&body[12..q_end + 5]);
                    r.extend_from_slice(&[0xc0, 0x0c]);
                    r.extend_from_slice(&1u16.to_be_bytes());
                    r.extend_from_slice(&1u16.to_be_bytes());
                    r.extend_from_slice(&60u32.to_be_bytes());
                    r.extend_from_slice(&4u16.to_be_bytes());
                    r.extend_from_slice(&ROUTER_IP);
                    let mut u = vec![0u8,53,0,0,((8+r.len())>>8) as u8,((8+r.len())&0xff) as u8,0,0];
                    put_be16(&mut u, 2, sport);
                    u.extend_from_slice(&r);
                    self.router_send_ip(ROUTER_IP, sip, 17, &u);
                }
            }
            1 => {
                if seg.len() >= 8 && seg[0] == 8 {
                    let mut r = seg.to_vec();
                    r[0] = 0; r[2] = 0; r[3] = 0;
                    let cs = !(csum_sum(&r) as u16);
                    put_be16(&mut r, 2, cs);
                    self.router_send_ip(ROUTER_IP, sip, 1, &r);
                }
            }
            6 => {
                if seg.len() < 20 { return; }
                let sport = be16(&seg[0..2]);
                let dport = be16(&seg[2..4]);
                let seq = be32(&seg[4..8]);
                let ack = be32(&seg[8..12]);
                let flags = seg[13];
                let doff = ((seg[12] >> 4) as usize) * 4;
                let data = &seg[doff.min(seg.len())..];
                if flags & 0x04 != 0 {
                    if self.srv_est && sport == self.tcp_cli_port {
                        self.srv_est = false;
                    }
                    return;
                }
                if dport != 8080 {
                    // RST|ACK
                    let mut rs = vec![0u8; 20];
                    put_be16(&mut rs, 0, dport);
                    put_be16(&mut rs, 2, sport);
                    put_be32(&mut rs, 4, seq.wrapping_add(1 + data.len() as u32));
                    rs[12] = 5 << 4;
                    rs[13] = 0x14;
                    let cs = tcp_checksum(ROUTER_IP, sip, &rs);
                    put_be16(&mut rs, 16, cs);
                    self.router_send_ip(ROUTER_IP, sip, 6, &rs);
                    return;
                }
                if flags & 0x02 != 0 && !self.srv_est {
                    self.srv_est = true;
                    self.srv_port = dport;
                    self.tcp_cli_port = sport;
                    self.srv_isn = 0x7777_0000;
                    self.srv_rcv_nxt = seq.wrapping_add(1);
                    self.srv_req.clear();
                    self.srv_resp.clear();
                    self.srv_acked = 0;
                    self.srv_sent.clear();
                    self.srv_fin_sent = false;
                    self.srv_peer_fin = false;
                    self.router_send_tcp(self.srv_isn, self.srv_rcv_nxt, 0x12, &[]);
                    return;
                }
                if !self.srv_est { return; }

                if flags & 0x10 != 0 {
                    let base = self.srv_isn.wrapping_add(1);
                    let acked = (ack.wrapping_sub(base) as i32).max(0) as usize;
                    if acked <= self.srv_resp.len() && acked >= self.srv_acked {
                        self.srv_acked = acked;
                    }
                    self.srv_sent.retain(|(o, d, _)| *o + d.len() > self.srv_acked);
                }
                if !data.is_empty() {
                    if seq == self.srv_rcv_nxt {
                        self.srv_req.extend_from_slice(data);
                        self.srv_rcv_nxt = self.srv_rcv_nxt.wrapping_add(data.len() as u32);
                    }
                    let sseq = self.srv_isn.wrapping_add(1).wrapping_add(self.srv_acked as u32);
                    self.router_send_tcp(sseq, self.srv_rcv_nxt, 0x10, &[]);
                }
                if flags & 0x01 != 0 && seq.wrapping_add(data.len() as u32) == self.srv_rcv_nxt {
                    self.srv_rcv_nxt = self.srv_rcv_nxt.wrapping_add(1);
                    self.srv_peer_fin = true;
                    let sseq = self.srv_isn.wrapping_add(1).wrapping_add(self.srv_acked as u32);
                    self.router_send_tcp(sseq, self.srv_rcv_nxt, 0x10, &[]);
                }
                if self.srv_resp.is_empty() && self.srv_req.windows(4).any(|w| w == b"\r\n\r\n") {
                    self.srv_resp = sample_lab_openui_http();
                }
            }
            _ => {}
        }
    }

    fn tick_router(&mut self) {
        if let Some((idx, next_at, count)) = self.m1_resend {
            if self.now_ms >= next_at {
                if count >= 4 {
                    self.m1_resend = None;
                } else {
                    let bssid = self.aps[idx].bssid;
                    let m1 = self.aps[idx].m1();
                    self.send_eapol_from_ap(bssid, m1);
                    self.m1_resend = Some((idx, self.now_ms + 700, count + 1));
                }
            }
        }
        // Delivered lazily on bulk() reads; timers for TCP retransmit & send below.
        if self.srv_fin_sent && self.srv_peer_fin {
            self.srv_est = false;
            return;
        }
        if self.srv_resp.is_empty() || !self.srv_est {
            return;
        }
        let mut retx = Vec::new();
        for (o, d, t) in self.srv_sent.iter_mut() {
            if self.now_ms.saturating_sub(*t) >= 500 {
                *t = self.now_ms;
                self.retransmits_seen += 1;
                retx.push((*o, d.clone()));
            }
        }
        for (o, d) in retx {
            let seq = self.srv_isn.wrapping_add(1).wrapping_add(o as u32);
            self.router_send_tcp(seq, self.srv_rcv_nxt, 0x18, &d);
        }
        let mut covered = self.srv_acked;
        loop {
            let next = self.srv_sent.iter().find(|(o, _, _)| *o == covered);
            match next {
                Some((_, d, _)) => covered += d.len(),
                None => break,
            }
        }
        let mut count = 0;
        while covered < self.srv_resp.len() && count < 4 {
            let outstanding: usize = self.srv_sent.iter().map(|(_, d, _)| d.len()).sum();
            if outstanding > 12 * 1024 { break; }
            let take = (self.srv_resp.len() - covered).min(1000);
            let off = covered;
            let data = self.srv_resp[off..off + take].to_vec();
            let seq = self.srv_isn.wrapping_add(1).wrapping_add(off as u32);
            self.srv_sent.push((off, data.clone(), self.now_ms));
            self.router_send_tcp(seq, self.srv_rcv_nxt, 0x18, &data);
            covered += take;
            count += 1;
        }
        if self.srv_acked >= self.srv_resp.len() && self.srv_sent.is_empty() && !self.srv_fin_sent {
            self.srv_fin_sent = true;
            let seq = self.srv_isn.wrapping_add(1).wrapping_add(self.srv_acked as u32);
            self.router_send_tcp(seq, self.srv_rcv_nxt, 0x11, &[]);
        }
    }
}

impl SimMarvell {
    pub fn bulk_out_raw(&mut self, ep: u8, data: &[u8]) {
        match ep {
            0x01 => self.on_cmd_out(data),
            0x02 => self.on_data_out(data),
            other => panic!("unexpected bulk OUT ep {other:#x}"),
        }
    }

    pub fn bulk_in_pop(&mut self, ep: u8) -> Option<Vec<u8>> {
        self.tick_router();
        let queue = if ep == 0x81 { &mut self.cmd_rx } else if ep == 0x82 { &mut self.data_rx } else { return None };
        let pos = queue.iter().position(|f| f.at_ms <= self.now_ms)?;
        Some(queue.remove(pos).bytes)
    }

    pub fn requeue_front(&mut self, ep: u8, frame: Vec<u8>) {
        let at = self.now_ms;
        if ep == 0x81 {
            self.cmd_rx.insert(0, DelayedFrame { at_ms: at, is_data: false, bytes: frame });
        } else if ep == 0x82 {
            self.data_rx.insert(0, DelayedFrame { at_ms: at, is_data: true, bytes: frame });
        }
    }

    pub fn inject_cmd_frame(&mut self, bytes: Vec<u8>) {
        self.cmd_rx.push(DelayedFrame { at_ms: self.now_ms, is_data: false, bytes });
    }

    pub fn pump_timers(&mut self) {
        self.tick_router();
    }
}

impl wifi::RadioBus for SimMarvell {
    fn bulk(&mut self, ep: u8, data: &mut [u8], _timeout_ms: usize) -> Option<usize> {
        if ep & 0x80 == 0 {
            self.bulk_out_raw(ep, data);
            return Some(data.len());
        }
        let bytes = self.bulk_in_pop(ep)?;
        let n = bytes.len().min(data.len());
        data[..n].copy_from_slice(&bytes[..n]);
        Some(n)
    }

    fn delay_ms(&mut self, ms: u64) {
        self.now_ms += ms;
    }
}

pub fn sample_lab_openui_http() -> Vec<u8> {
    let mut src = String::from("root = Window(\"Wi-Fi Lab\", 560, 380, [c])\nc = Column([t0, t1])\n");
    src.push_str("t0 = Text(\"Live from HTTP over Wi-Fi\", \"large\")\n");
    for i in 0..20 {
        src.push_str(&format!("t_extra_{i} = Text(\"sensor {i} status nominal across lab sample text block {i}\")\n"));
    }
    // Keep t_extra statements small and independent, valid assignments.
    let body = src.into_bytes();
    let h = format!("HTTP/1.1 200 OK\r\nContent-Type: application/openui\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let mut out = h.into_bytes();
    out.extend_from_slice(&body);
    out
}



