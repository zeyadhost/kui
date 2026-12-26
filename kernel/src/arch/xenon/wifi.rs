//! Original clean-room Marvell 88W8786U USB Wi-Fi bring-up for Xbox 360.
//!
//! The internal Slim radio (USB 045e:0765) boots firmware from its own SPI flash
//! and does not use a host-downloaded firmware file. Protocol constants and the
//! boot ROM handshake are facts described by the Linux `mwifiex` protocol and
//! Free60's `0001-mwifiex-xbox360-88w8786u.patch` (read as reference only).
//!
//! Safety rules learned from hardware bring-up reports:
//! - Probe with a framed FUNC_INIT command before ever sending anything else.
//! - Never send "MRVL" or an unframed packet to firmware that is already running
//!   (it wedges the bulk pipe).
//! - Only send legacy scan (0x0006) for this firmware family; do not enable STA
//!   power save or send SET_BSS_MODE (both rejected by this firmware).
use super::usb_desc::ConfigInfo;
use alloc::{format, string::String, vec::Vec};

pub const VENDOR_ID: u16 = 0x045e;
pub const PRODUCT_ID: u16 = 0x0765;

pub const USB_TYPE_CMD: u32 = 0xF00D_FACE;
pub const USB_TYPE_EVENT: u32 = 0xBEEF_FACE;

const CMD_GET_HW_SPEC: u16 = 0x0003;
const CMD_80211_SCAN: u16 = 0x0006;
const CMD_FUNC_INIT: u16 = 0x00a9;
const RET_BIT: u16 = 0x8000;
const EVENT_INIT_DONE: u32 = 0x0000_0007;

const TLV_TYPE_CHANLIST: u16 = 0x0101;
const TLV_TYPE_NUMPROBES: u16 = 0x0102;

const RX_CAP: usize = 2048;
const MAX_TX_BODY: usize = 512;
const MAX_AP_RESULTS: usize = 32;
const MAX_SCAN_SSIDS_IN_LOG: usize = 8;

/// Radio transport provided by the USB host controller driver. For OUT (`ep` bit
/// 7 clear) `data.len()` is the exact number of bytes to write on the wire and
/// success returns `Some(data.len())`. For IN (`ep` bit 7 set) `data` is buffer
/// capacity and `Some(n)` is the number of bytes received (`n <= data.len()`).
/// `None` means timeout or transfer failure (driver clears endpoint halts).
pub trait RadioBus {
    fn bulk(&mut self, ep: u8, data: &mut [u8], timeout_ms: usize) -> Option<usize>;
    fn delay_ms(&mut self, ms: u64);
    /// Last bulk qTD token observed by the USB host (0 when unavailable). Non-secret diagnostics only.
    fn last_token(&self) -> u32 {
        0
    }
    /// Last EHCI USBSTS value observed after a bulk transfer (0 when unavailable).
    fn last_sts(&self) -> u32 {
        0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Open,
    LegacyEnc,
    Rsn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessPoint {
    pub bssid: [u8; 6],
    pub ssid: String,
    pub channel: u8,
    pub rssi_dbm: i32,
    pub security: Security,
    pub ssid_raw: Vec<u8>,
    pub beacon_period: u16,
    pub cap_info: u16,
    pub rsn_ie_body: Vec<u8>,
    pub rates: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HwSpec {
    pub mac: [u8; 6],
    pub fw_release: u32,
    pub fw_cap: u32,
}

#[derive(Default)]
pub struct WifiSummary {
    pub running: bool,
    pub mac: Option<[u8; 6]>,
    pub aps: Vec<AccessPoint>,
    pub brief: String,
    pub key_api_major: u8,
}

/// Command/event endpoint pair on interface class 0xff for 88W8786U.
pub fn command_endpoints(cfg: &ConfigInfo) -> Option<(u8, u8)> {
    if cfg.config_value == 0 {
        return None;
    }
    for iface in &cfg.interfaces {
        if iface.class != 0xff {
            continue;
        }
        let bulk = |input, number| {
            iface
                .endpoints
                .iter()
                .find(|ep| {
                    ep.is_in() == input
                        && ep.attributes == 2
                        && ep.max_packet == 512
                        && (number == 0 || ep.number() == number)
                })
                .map(|ep| ep.address)
        };
        if let (Some(out), Some(input)) =
            (bulk(false, 1).or_else(|| bulk(false, 0)), bulk(true, 1).or_else(|| bulk(true, 0)))
        {
            return Some((out, input));
        }
    }
    None
}

fn put_u16(buf: &mut [u8], at: usize, value: u16) {
    buf[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn get_u16(buf: &[u8], at: usize) -> Option<u16> {
    let bytes = buf.get(at..at + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn get_u32(buf: &[u8], at: usize) -> Option<u32> {
    let bytes = buf.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Build `[TYPE_CMD:u32][command:u16][size:u16][seq_num:u16][result:u16][body...]`
/// and return the exact wire byte count (4-byte USB type + `size`).
pub fn build_command(out: &mut [u8], seq: u16, cmd: u16, body: &[u8]) -> Option<usize> {
    if body.len() > MAX_TX_BODY || out.len() < 12 + body.len() {
        return None;
    }
    out[..12 + body.len()].fill(0);
    put_u32(out, 0, USB_TYPE_CMD);
    put_u16(out, 4, cmd);
    put_u16(out, 6, (8 + body.len()) as u16);
    // STA interface uses bss_num = 0, bss_type = 0 (low byte of sequence word).
    put_u16(out, 8, seq & 0x00ff);
    out[12..12 + body.len()].copy_from_slice(body);
    Some(12 + body.len())
}

pub fn build_func_init(out: &mut [u8], seq: u16) -> Option<usize> {
    build_command(out, seq, CMD_FUNC_INIT, &[])
}

pub fn build_mrvl_boot() -> [u8; 16] {
    let mut msg = [0u8; 16];
    msg[..4].copy_from_slice(b"MRVL");
    msg[4] = 1;
    msg
}

/// Legacy `802_11_SCAN` body: bss_mode ANY, wildcard (zero) BSSID, NUMPROBES TLV
/// and CHANLIST TLV with 7-byte packed channel scan parameter entries.
pub fn build_scan_command(out: &mut [u8], seq: u16, channels: &[u8]) -> Option<usize> {
    if channels.is_empty() || channels.len() > 8 {
        return None;
    }
    for &ch in channels {
        if !(1..=14).contains(&ch) {
            return None;
        }
    }
    let mut body = [0u8; MAX_TX_BODY];
    body[0] = 3; // HostCmd_BSS_MODE_ANY
    body[1..7].copy_from_slice(&[0; 6]); // zero BSSID disables BSSID filter
    let mut p = 7;
    // NUMPROBES TLV: one probe request per channel.
    put_u16(&mut body, p, TLV_TYPE_NUMPROBES);
    put_u16(&mut body, p + 2, 2);
    put_u16(&mut body, p + 4, 1);
    p += 6;
    // CHANLIST TLV header.
    put_u16(&mut body, p, TLV_TYPE_CHANLIST);
    put_u16(&mut body, p + 2, (7 * channels.len()) as u16);
    p += 4;
    for &ch in channels {
        body[p] = 0; // radio_type: BG (2.4 GHz)
        body[p + 1] = ch;
        body[p + 2] = 0; // active scan bitmap
        put_u16(&mut body, p + 3, 0); // min_scan_time: firmware default
        put_u16(&mut body, p + 5, 40); // max_scan_time: 40 ms dwell
        p += 7;
    }
    build_command(out, seq, CMD_80211_SCAN, &body[..p])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeState {
    BootRom,
    Running,
    Unknown,
}

pub fn classify_probe(buf: &[u8]) -> ProbeState {
    match get_u32(buf, 0) {
        Some(USB_TYPE_CMD) | Some(USB_TYPE_EVENT) => ProbeState::Running,
        Some(1) if buf.len() == 8 => ProbeState::BootRom,
        _ => ProbeState::Unknown,
    }
}

pub fn is_init_done_event(buf: &[u8]) -> bool {
    buf.len() >= 8 && get_u32(buf, 0) == Some(USB_TYPE_EVENT) && get_u32(buf, 4) == Some(EVENT_INIT_DONE)
}

pub fn is_cmd_response(buf: &[u8], expect_cmd: u16) -> bool {
    if buf.len() < 12 || get_u32(buf, 0) != Some(USB_TYPE_CMD) {
        return false;
    }
    match get_u16(buf, 4) {
        Some(c) => c & RET_BIT != 0 && c & !RET_BIT == expect_cmd,
        None => false,
    }
}

pub fn cmd_result(buf: &[u8]) -> u16 {
    get_u16(buf, 10).unwrap_or(u16::MAX)
}

pub fn parse_hw_spec(buf: &[u8]) -> Option<HwSpec> {
    if !is_cmd_response(buf, CMD_GET_HW_SPEC) || cmd_result(buf) != 0 || buf.len() < 34 {
        return None;
    }
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&buf[20..26]);
    Some(HwSpec {
        mac,
        fw_release: get_u32(buf, 30)?,
        fw_cap: get_u32(buf, 46).unwrap_or(0),
    })
}

fn clean_ssid(raw: &[u8]) -> String {
    raw.iter()
        .take(32)
        .map(|&b| if (0x20..=0x7e).contains(&b) { b as char } else { '.' })
        .collect()
}

/// Parse legacy scan response BSS descriptors. Every slice is bounds checked
/// and all claimed sizes are clamped to the bytes actually received.
pub fn parse_scan_response(buf: &[u8], aps: &mut Vec<AccessPoint>) {
    if !is_cmd_response(buf, CMD_80211_SCAN) || cmd_result(buf) != 0 || buf.len() < 15 {
        return;
    }
    let bss_bytes = get_u16(buf, 12).unwrap_or(0) as usize;
    let count = buf[14] as usize;
    let end = 15usize.saturating_add(bss_bytes).min(buf.len());
    let mut pos = 15usize;
    for _ in 0..count {
        if pos + 2 > end {
            break;
        }
        let beacon_size = get_u16(buf, pos).unwrap_or(0) as usize;
        let start = pos + 2;
        let Some(stop) = start.checked_add(beacon_size) else {
            break;
        };
        if beacon_size == 0 || stop > end {
            break;
        }
        pos = stop;
        let entry = &buf[start..stop];
        if entry.len() < 19 {
            continue;
        }
        let mut bssid = [0u8; 6];
        bssid.copy_from_slice(&entry[..6]);
        let rssi_dbm = -(entry[6] as i32);
        let cap = get_u16(entry, 17).unwrap_or(0);
        let mut security = if cap & 0x0010 != 0 {
            Security::LegacyEnc
        } else {
            Security::Open
        };
        let mut channel = 0u8;
        let mut ssid = String::new();
        let mut ssid_raw = Vec::new();
        let mut rsn_ie_body = Vec::new();
        let mut rates = Vec::new();
        let mut i = 19usize;
        while i + 2 <= entry.len() {
            let id = entry[i];
            let len = entry[i + 1] as usize;
            i += 2;
            if i + len > entry.len() {
                break;
            }
            match id {
                0 => {
                    ssid = clean_ssid(&entry[i..i + len]);
                    ssid_raw = entry[i..i + len.min(32)].to_vec();
                }
                3 if len >= 1 => channel = entry[i],
                48 => {
                    security = Security::Rsn;
                    rsn_ie_body = entry[i..i + len].to_vec();
                }
                // Supported Rates (1) and Extended Supported Rates (50).
                1 | 50 => {
                    rates.extend_from_slice(&entry[i..i + len]);
                }
                _ => {}
            }
            i += len;
        }
        let beacon_period = get_u16(entry, 15).unwrap_or(100).max(1);
        let ap = AccessPoint {
            bssid,
            ssid,
            channel,
            rssi_dbm,
            security,
            ssid_raw,
            beacon_period,
            cap_info: cap,
            rsn_ie_body,
            rates,
        };
        if let Some(existing) = aps.iter_mut().find(|old| old.bssid == bssid) {
            if ap.rssi_dbm > existing.rssi_dbm {
                *existing = ap;
            }
        } else if aps.len() < MAX_AP_RESULTS {
            aps.push(ap);
        }
    }
}

/// Marvell host-to-device framing: a multiple of bulk max packet size needs
/// one extra byte on the wire so firmware sees packet termination.
pub fn wire_tx_len(payload_len: usize, mps: usize) -> usize {
    if mps > 0 && payload_len % mps == 0 {
        payload_len + 1
    } else {
        payload_len
    }
}

pub fn send_bulk(
    bus: &mut impl RadioBus,
    ep: u8,
    payload: &[u8],
    mps: usize,
    timeout_ms: usize,
) -> bool {
    let n = wire_tx_len(payload.len(), mps);
    if n > MAX_TX_BODY + 16 + 8 {
        return false;
    }
    let mut wire = [0u8; MAX_TX_BODY + 16 + 8];
    wire[..payload.len()].copy_from_slice(payload);
    wire[payload.len()..n].fill(0);
    bus.bulk(ep, &mut wire[..n], timeout_ms) == Some(n)
}

fn await_cmd_response(
    bus: &mut impl RadioBus,
    in_ep: u8,
    expect_cmd: u16,
    timeout_ms: usize,
) -> Option<Vec<u8>> {
    let mut rx = [0u8; RX_CAP];
    let slice_ms = 100usize;
    let mut waited = 0usize;
    let mut packets = 0usize;
    while waited < timeout_ms && packets < 64 {
        packets += 1;
        match bus.bulk(in_ep, &mut rx, slice_ms) {
            Some(n) => {
                let n = n.min(RX_CAP);
                let frame = &rx[..n];
                if is_cmd_response(frame, expect_cmd) {
                    return Some(frame.to_vec());
                }
            }
            None => {
                // Empty bulk polling slice; keep waiting within budget.
            }
        }
        waited += slice_ms;
    }
    None
}

pub fn bring_up(bus: &mut impl RadioBus, out_ep: u8, in_ep: u8, log: &mut Vec<String>) -> WifiSummary {
    let mut summary = WifiSummary {
        brief: String::from("not ready"),
        ..WifiSummary::default()
    };

    // 1. Framed FUNC_INIT probe distinguishes boot ROM from running firmware.
    let mut probe = [0u8; 12];
    let Some(probe_len) = build_func_init(&mut probe, 1) else {
        return summary;
    };
    if !send_bulk(bus, out_ep, &probe[..probe_len], 512, 1000) {
        log.push(String::from("wifi: state probe write failed"));
        return summary;
    }

    let mut state = ProbeState::Unknown;
    let mut rx = [0u8; RX_CAP];
    for _ in 0..3 {
        match bus.bulk(in_ep, &mut rx, 1200) {
            Some(n) => {
                let n = n.min(RX_CAP);
                let s = classify_probe(&rx[..n]);
                if s != ProbeState::Unknown {
                    state = s;
                    break;
                }
            }
            None => {}
        }
    }

    match state {
        ProbeState::Running => {
            summary.running = true;
            log.push(String::from("wifi: flash firmware already running"));
        }
        ProbeState::BootRom => {
            log.push(String::from("wifi: radio in boot ROM; booting flash firmware"));
            let mrvl = build_mrvl_boot();
            if !send_bulk(bus, out_ep, &mrvl, 512, 1000) {
                log.push(String::from("wifi: MRVL write failed"));
                return summary;
            }
            let mut booted = false;
            for _ in 0..4 {
                if let Some(n) = bus.bulk(in_ep, &mut rx, 1500) {
                    let n = n.min(RX_CAP);
                    if is_init_done_event(&rx[..n]) {
                        booted = true;
                        break;
                    }
                }
            }
            if !booted {
                log.push(String::from("wifi: flash boot timed out (no EVENT_INIT_DONE)"));
                return summary;
            }
            summary.running = true;
            log.push(String::from("wifi: booted flash firmware (EVENT_INIT_DONE)"));
        }
        ProbeState::Unknown => {
            log.push(String::from("wifi: radio state probe inconclusive; not touching pipe"));
            return summary;
        }
    }

    // 2. Runtime init (matches mwifiex STA init minus commands this firmware lacks).
    let mut tx = [0u8; MAX_TX_BODY + 16];
    if let Some(n) = build_func_init(&mut tx, 1) {
        if send_bulk(bus, out_ep, &tx[..n], 512, 1000) {
            match await_cmd_response(bus, in_ep, CMD_FUNC_INIT, 1500) {
                Some(resp) if cmd_result(&resp) == 0 => log.push(String::from("wifi: FUNC_INIT ok")),
                Some(resp) => log.push(format!(
                    "wifi: FUNC_INIT status {:#x}, continuing",
                    cmd_result(&resp)
                )),
                None => log.push(String::from("wifi: FUNC_INIT timeout, continuing")),
            }
        }
    }

    // 3. GET_HW_SPEC (read-only): firmware release + permanent MAC address.
    if let Some(n) = build_command(&mut tx, 2, CMD_GET_HW_SPEC, &[0u8; 63]) {
        if send_bulk(bus, out_ep, &tx[..n], 512, 1000) {
            if let Some(resp) = await_cmd_response(bus, in_ep, CMD_GET_HW_SPEC, 2000) {
                if let Some(spec) = parse_hw_spec(&resp) {
                    summary.key_api_major = key_api_major_from_hw_spec(&resp);
                    summary.mac = Some(spec.mac);
                    summary.brief = format!(
                        "fw {:08x} mac {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        spec.fw_release,
                        spec.mac[0],
                        spec.mac[1],
                        spec.mac[2],
                        spec.mac[3],
                        spec.mac[4],
                        spec.mac[5]
                    );
                    log.push(format!("wifi: {} keyapi=v{}", summary.brief, summary.key_api_major));
                } else {
                    log.push(format!(
                        "wifi: GET_HW_SPEC failed result={:#x}",
                        cmd_result(&resp)
                    ));
                }
            } else {
                log.push(String::from("wifi: GET_HW_SPEC timed out"));
            }
        }
    }

    // 3b. Match mwifiex init: RECONFIGURE_TX_BUFF (2K on 88W8786U), then MAC_CONTROL last.
    {
        let mut cbuf = [0u8; 64];
        if let Some(n) = build_reconfigure_tx_buf(&mut cbuf, 90, 2048) {
            if send_bulk(bus, out_ep, &cbuf[..n], 512, 1000) {
                match await_cmd_response(bus, in_ep, CMD_RECONFIGURE_TX_BUFF, 1500) {
                    Some(r) if cmd_result(&r) == 0 => {
                        log.push(String::from("wifi: TX buffer configured (2K)"));
                    }
                    other => {
                        let st = other.as_ref().map(|b| cmd_result(b)).unwrap_or(0xffff);
                        log.push(format!("wifi: TX buffer config status {st:#x} (continuing)"));
                    }
                }
            }
        }
        if let Some(n) = build_mac_control(&mut cbuf, 91, DEFAULT_MAC_FILTER) {
            if send_bulk(bus, out_ep, &cbuf[..n], 512, 1000) {
                match await_cmd_response(bus, in_ep, CMD_MAC_CONTROL, 1500) {
                    Some(r) if cmd_result(&r) == 0 => {
                        log.push(String::from("wifi: MAC control configured (RX/TX + EthernetII)"));
                    }
                    other => {
                        let st = other.as_ref().map(|b| cmd_result(b)).unwrap_or(0xffff);
                        log.push(format!("wifi: MAC control status {st:#x}"));
                    }
                }
            }
        }
    }

    // 4. Legacy wildcard scan in small 4-channel batches (keeps each firmware
    // response well inside our 2 KiB receive buffer, matching mwifiex defaults).
    let batches: [&[u8]; 3] = [&[1, 2, 3, 4], &[5, 6, 7, 8], &[9, 10, 11]];
    let mut seq = 3u16;
    for channels in batches {
        let Some(n) = build_scan_command(&mut tx, seq, channels) else {
            break;
        };
        seq = seq.wrapping_add(1);
        if !send_bulk(bus, out_ep, &tx[..n], 512, 1000) {
            log.push(String::from("wifi: scan command write failed"));
            break;
        }
        match await_cmd_response(bus, in_ep, CMD_80211_SCAN, 3500) {
            Some(resp) if cmd_result(&resp) == 0 => {
                parse_scan_response(&resp, &mut summary.aps);
            }
            Some(resp) => {
                log.push(format!(
                    "wifi: legacy scan rejected status={:#x}",
                    cmd_result(&resp)
                ));
                break;
            }
            None => {
                log.push(String::from("wifi: legacy scan timed out"));
                break;
            }
        }
    }

    summary.aps.sort_by(|a, b| b.rssi_dbm.cmp(&a.rssi_dbm));
    log.push(format!(
        "wifi: scan found {} network(s){}",
        summary.aps.len(),
        if summary.mac.is_some() { "" } else { " (no MAC read)" }
    ));
    for ap in summary.aps.iter().take(MAX_SCAN_SSIDS_IN_LOG) {
        let sec = match ap.security {
            Security::Open => "open",
            Security::LegacyEnc => "enc",
            Security::Rsn => "WPA2",
        };
        let name = if ap.ssid.is_empty() {
            "<hidden>"
        } else {
            ap.ssid.as_str()
        };
        log.push(format!(
            "  ap ch {:2} {:4} dBm {} \"{}\"",
            ap.channel, ap.rssi_dbm, sec, name
        ));
    }
    if summary.running && summary.aps.is_empty() {
        summary.brief = if summary.mac.is_some() {
            format!("{}; 0 APs", summary.brief)
        } else {
            String::from("firmware running; scan empty")
        };
    } else if !summary.aps.is_empty() {
        summary.brief = format!("{} networks found", summary.aps.len());
    }
    bus.delay_ms(1);
    summary
}

// ---------------------------------------------------------------------------
// Marvell STA association, WPA key install and endpoint-2 data framing
// ---------------------------------------------------------------------------

pub const CMD_80211_ASSOCIATE: u16 = 0x0012;
pub const CMD_80211_DEAUTHENTICATE: u16 = 0x0024;
pub const CMD_KEY_MATERIAL: u16 = 0x005e;
pub const CMD_RECONFIGURE_TX_BUFF: u16 = 0x00d9;
pub const CMD_MAC_CONTROL: u16 = 0x0028;

/// mwifiex initial curr_pkt_filter: RX_ON(1)|TX_ON(2)|ETHERNETII_ENABLE(16)|DYNAMIC_BW_ENABLE(65536).
pub const DEFAULT_MAC_FILTER: u32 = 0x0001_0013;

pub const EVENT_LINK_LOST: u32 = 0x0000_0003;
pub const EVENT_LINK_SENSED: u32 = 0x0000_0004;
pub const EVENT_DEAUTHENTICATED: u32 = 0x0000_0008;
pub const EVENT_DISASSOCIATED: u32 = 0x0000_0009;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiSecurityMode {
    Open,
    Wpa2Psk,
    Unsupported,
}

pub fn command_event_cause(pkt: &[u8]) -> Option<(u32, &[u8])> {
    if pkt.len() < 8 || get_u32(pkt, 0) != Some(USB_TYPE_EVENT) {
        return None;
    }
    Some((get_u32(pkt, 4)?, &pkt[8..]))
}

/// Find endpoint-2 bulk data OUT/IN pair for 88W8786U.
pub fn data_endpoints(cfg: &ConfigInfo) -> Option<(u8, u8)> {
    for iface in &cfg.interfaces {
        let find = |input| {
            iface
                .endpoints
                .iter()
                .find(|ep| ep.is_in() == input && ep.attributes == 2 && ep.max_packet == 512 && ep.number() == 2)
                .map(|ep| ep.address)
        };
        if let (Some(out), Some(input)) = (find(false), find(true)) {
            return Some((out, input));
        }
    }
    None
}

pub fn security_mode(ap: &AccessPoint) -> WifiSecurityMode {
    if !ap.rsn_ie_body.is_empty() {
        let b = &ap.rsn_ie_body;
        if b.len() < 8 || get_u16(b, 0) != Some(1) {
            return WifiSecurityMode::Unsupported;
        }
        let group_ccmp = b[2..6] == [0x00, 0x0f, 0xac, 0x04];
        let Some(pw_cnt) = get_u16(b, 6).map(|v| v as usize) else {
            return WifiSecurityMode::Unsupported;
        };
        let mut pos = 8usize;
        let mut pair_ccmp = false;
        for _ in 0..pw_cnt {
            let Some(end) = pos.checked_add(4) else {
                return WifiSecurityMode::Unsupported;
            };
            if end > b.len() {
                return WifiSecurityMode::Unsupported;
            }
            if b[pos..end] == [0x00, 0x0f, 0xac, 0x04] {
                pair_ccmp = true;
            }
            pos = end;
        }
        if pos + 2 > b.len() {
            return WifiSecurityMode::Unsupported;
        }
        let akm_cnt = get_u16(b, pos).unwrap_or(0) as usize;
        pos += 2;
        let mut psk = false;
        for _ in 0..akm_cnt {
            let Some(end) = pos.checked_add(4) else {
                return WifiSecurityMode::Unsupported;
            };
            if end > b.len() {
                return WifiSecurityMode::Unsupported;
            }
            // 00:0f:ac:02 = PSK, 00:0f:ac:04 = 802.1X SHA256 (not supported).
            if b[pos..end] == [0x00, 0x0f, 0xac, 0x02] {
                psk = true;
            }
            pos = end;
        }
        if group_ccmp && pair_ccmp && psk {
            return WifiSecurityMode::Wpa2Psk;
        }
        return WifiSecurityMode::Unsupported;
    }
    if ap.cap_info & 0x0010 == 0 {
        WifiSecurityMode::Open
    } else {
        WifiSecurityMode::Unsupported
    }
}

/// 18-byte WPA2-PSK/CCMP RSN IE body (station capabilities).
pub fn wpa2_rsn_ie_body() -> [u8; 20] {
    [
        0x01, 0x00, // version 1
        0x00, 0x0f, 0xac, 0x04, // group CCMP
        0x01, 0x00, // pairwise count 1
        0x00, 0x0f, 0xac, 0x04, // pairwise CCMP
        0x01, 0x00, // AKM count 1
        0x00, 0x0f, 0xac, 0x02, // AKM PSK
        0x00, 0x00, // RSN capabilities (standard non-PMF supplicant; 20-byte RSNE body)
    ]
}

/// Full 802.11 RSN IE including `[0x30, 20]` element header (identical in ASSOCIATE and EAPOL M2).
pub fn wpa2_rsn_ie_full() -> Vec<u8> {
    let body = wpa2_rsn_ie_body();
    let mut out = Vec::with_capacity(22);
    out.push(0x30);
    out.push(body.len() as u8);
    out.extend_from_slice(&body);
    out
}

fn push_tlv(buf: &mut Vec<u8>, tlv_type: u16, data: &[u8]) {
    buf.extend_from_slice(&tlv_type.to_le_bytes());
    buf.extend_from_slice(&(data.len() as u16).to_le_bytes());
    buf.extend_from_slice(data);
}

/// Build `HostCmd_CMD_802_11_ASSOCIATE` command frame matching mwifiex's layout.
pub fn build_assoc_command(out: &mut [u8], seq: u16, ap: &AccessPoint) -> Option<usize> {
    let mode = security_mode(ap);
    if mode == WifiSecurityMode::Unsupported {
        return None;
    }
    let ch = if ap.channel == 0 { 1 } else { ap.channel };
    let bcast_filter = !(0x8000u16 | 0x4000 | 0x1000 | 0x0800 | 0x0200); // CAPINFO_MASK
    let mut body = Vec::with_capacity(200);
    body.extend_from_slice(&ap.bssid);
    body.extend_from_slice(&(ap.cap_info & bcast_filter).to_le_bytes());
    body.extend_from_slice(&10u16.to_le_bytes()); // listen interval = MWIFIEX_DEFAULT_LISTEN_INTERVAL
    body.extend_from_slice(&(if ap.beacon_period == 0 { 100 } else { ap.beacon_period }).to_le_bytes());
    body.push(0); // dtim period (driver leaves 0)

    let ssid_bytes: &[u8] = if !ap.ssid_raw.is_empty() { &ap.ssid_raw } else { ap.ssid.as_bytes() };
    if ssid_bytes.is_empty() || ssid_bytes.len() > 32 {
        return None;
    }
    push_tlv(&mut body, 0, ssid_bytes); // WLAN_EID_SSID
    // mwifiex uses mwifiex_ds_param_set { u8 current_chan } => sizeof = 1 byte.
    push_tlv(&mut body, 3, &[ch]); // WLAN_EID_DS_PARAMS
    // mwifiex_cf_param_set is 6 bytes (cfp_cnt, cfp_period, cfp_max_duration, cfp_duration_remaining).
    push_tlv(&mut body, 4, &[0u8; 6]); // WLAN_EID_CF_PARAMS
    // Intersection of AP rates with 802.11b/g rates, preserving AP basic-rate bits (mwifiex_setup_rates_from_bssdesc).
    const BG_RATES: [u8; 12] = [0x02, 0x04, 0x0b, 0x16, 0x0c, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6c];
    let mut rates = Vec::with_capacity(12);
    for &r in &ap.rates {
        let r7 = r & 0x7f;
        if BG_RATES.contains(&r7) && !rates.contains(&r) {
            rates.push(r);
        }
    }
    if rates.is_empty() {
        rates.extend_from_slice(&[0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6c]);
    }
    push_tlv(&mut body, 1, &rates);
    push_tlv(&mut body, 0x011f, &0u16.to_le_bytes()); // TLV_TYPE_AUTH_TYPE = OPEN_SYSTEM (0)
    if mode == WifiSecurityMode::Wpa2Psk {
        // mwifiex_append_rsn_ie_wpa_wpa2 uses header.type = IE element id (48 = 0x30).
        push_tlv(&mut body, 48, &wpa2_rsn_ie_body());
    }
    build_command(out, seq, CMD_80211_ASSOCIATE, &body)
}

/// RECONFIGURE_TX_BUFF (0x00d9): action=SET(1), buff_size=2048 (2K, per Free60 Xbox setting),
/// mp_end_port=0, reserved=0 (8-byte host_cmd_ds_txbuf_cfg body).
pub fn build_reconfigure_tx_buf(out: &mut [u8], seq: u16, buf_size: u16) -> Option<usize> {
    let mut body = [0u8; 8];
    put_u16(&mut body, 0, 1);
    put_u16(&mut body, 2, buf_size);
    build_command(out, seq, CMD_RECONFIGURE_TX_BUFF, &body)
}

/// MAC_CONTROL (0x0028): 4-byte u32 LE filter value (struct host_cmd_ds_mac_control).
pub fn build_mac_control(out: &mut [u8], seq: u16, filter: u32) -> Option<usize> {
    build_command(out, seq, CMD_MAC_CONTROL, &filter.to_le_bytes())
}

pub fn build_deauth_command(out: &mut [u8], seq: u16, bssid: &[u8; 6], reason: u16) -> Option<usize> {
    let mut body = [0u8; 8];
    body[..6].copy_from_slice(bssid);
    body[6..8].copy_from_slice(&reason.to_le_bytes());
    build_command(out, seq, CMD_80211_DEAUTHENTICATE, &body)
}

/// Validate `ASSOCIATE` command response; returns status codes on failure.
pub fn check_assoc_response(buf: &[u8]) -> Result<(), (u16, u16)> {
    if buf.len() < 18 || !is_cmd_response(buf, CMD_80211_ASSOCIATE) {
        return Err((0xffff, cmd_result(buf)));
    }
    let status = get_u16(buf, 14).unwrap_or(0xffff);
    let res = cmd_result(buf);
    if status != 0 {
        Err((status, res))
    } else {
        Ok(())
    }
}

/// Extract key API major revision from `GET_HW_SPEC` response API_REV TLV.
pub fn key_api_major_from_hw_spec(buf: &[u8]) -> u8 {
    if buf.len() < 75 {
        return 0;
    }
    let end = 4usize
        .saturating_add(get_u16(buf, 6).unwrap_or(0) as usize)
        .min(buf.len());
    let mut pos = 75usize; // 4 (USB type) + 8 (host_cmd hdr) + 63 (hw_spec fixed struct)
    while pos + 4 <= end {
        let Some(ty) = get_u16(buf, pos) else { break };
        let Some(len) = get_u16(buf, pos + 2).map(|v| v as usize) else { break };
        if pos + 4 + len > end || len == 0 {
            break;
        }
        if ty == 0x01c7 && len >= 4 {
            // TLV_TYPE_API_REV: api_id u16 LE, major_ver u8, minor_ver u8.
            if get_u16(buf, pos + 4) == Some(1) {
                // KEY_API_VER_ID = 1.
                return buf[pos + 6];
            }
        }
        pos += 4 + len;
    }
    0
}

/// Build `HostCmd_CMD_802_11_KEY_MATERIAL` for an AES-CCMP 16-byte key, V1 or V2
/// depending on firmware's advertised key API revision.
pub fn build_key_material(
    out: &mut [u8],
    seq: u16,
    key_api_v2: bool,
    pairwise: bool,
    bssid: &[u8; 6],
    gtk_idx: u8,
    key: &[u8],
) -> Option<usize> {
    if key.len() != 16 {
        return None;
    }
    if key_api_v2 {
        // V2: action(2) + TLV hdr(4) + fixed(10: mac,idx,type,key_info) + aes_param(42: pn8,len2,key32).
        let mut body = [0u8; 58];
        put_u16(&mut body, 0, 1); // HostCmd_ACT_GEN_SET
        put_u16(&mut body, 2, 0x019c); // TLV_TYPE_KEY_PARAM_V2 = 0x0100 + 156
        put_u16(&mut body, 4, 52); // TLV len = 10 + 42
        if pairwise {
            body[6..12].copy_from_slice(bssid);
            body[12] = 0; // pairwise key index 0
            body[14..16].copy_from_slice(&(4u16 | 2 | 16 | 32 | 8).to_le_bytes()); // ENABLED|UNICAST|TX|RX|DEFAULT
        } else {
            body[6..12].copy_from_slice(&[0xff; 6]);
            body[12] = gtk_idx & 0x0f;
            body[14..16].copy_from_slice(&(4u16 | 1 | 32 | 8).to_le_bytes()); // ENABLED|MCAST|RX|DEFAULT
        }
        body[13] = 2; // key_type KEY_TYPE_ID_AES = 2
        put_u16(&mut body, 24, 16); // aes.key_len
        body[26..42].copy_from_slice(key);
        build_command(out, seq, CMD_KEY_MATERIAL, &body)
    } else {
        // V1: action(2) + TLV hdr(4) + key_type_id(2) + key_info(2) + key_len(2) + key(16).
        let mut body = [0u8; 28];
        put_u16(&mut body, 0, 1);
        put_u16(&mut body, 2, 0x0100); // TLV_TYPE_KEY_MATERIAL
        put_u16(&mut body, 4, 22); // 16 + KEYPARAMSET_FIXED_LEN(6)
        put_u16(&mut body, 6, 2); // key_type_id = KEY_TYPE_ID_AES
        let kinfo: u16 = if pairwise { 4 | 2 } else { 4 | 1 }; // KEY_ENABLED(4) | KEY_UNICAST(2) / KEY_MCAST(1)
        put_u16(&mut body, 8, kinfo);
        put_u16(&mut body, 10, 16); // key_len
        body[12..28].copy_from_slice(key);
        build_command(out, seq, CMD_KEY_MATERIAL, &body)
    }
}

/// Wrap an Ethernet II frame for Marvell USB endpoint 2 using TxPD at offset 0
/// and payload at offset 64 (64-byte aligned, matching mwifiex TxPD alignment).
pub fn build_data_tx(eth_frame: &[u8], out: &mut [u8], priority: u8) -> Option<usize> {
    if eth_frame.len() < 14 || eth_frame.len() > 1600 {
        return None;
    }
    // Put Ethernet frame right after the 20-byte TxPD (offset 20), or offset 24 when
    // (20 + len) % 64 == 0 so the total transfer is never a multiple of 64 or 512 (no ZLP on EP2 OUT).
    let off = if (20 + eth_frame.len()) % 64 == 0 { 24 } else { 20 };
    let total = off + eth_frame.len();
    if out.len() < total {
        return None;
    }
    out[..total].fill(0);
    out[0] = 0; // bss_type STA
    out[1] = 0; // bss_num 0
    out[2..4].copy_from_slice(&(eth_frame.len() as u16).to_le_bytes());
    out[4..6].copy_from_slice(&(off as u16).to_le_bytes()); // tx_pkt_offset
    out[6..8].copy_from_slice(&0u16.to_le_bytes()); // tx_pkt_type = data
    out[12] = priority.min(7);
    out[off..off + eth_frame.len()].copy_from_slice(eth_frame);
    Some(total)
}

/// Convert a bulk packet from Marvell EP2 (`rxpd` at byte 0) into Ethernet II.
pub fn parse_data_rx(pkt: &[u8], out_eth: &mut Vec<u8>) -> bool {
    if pkt.len() < 19 {
        return false;
    }
    let rx_len = get_u16(pkt, 2).unwrap_or(0) as usize;
    let off = get_u16(pkt, 4).unwrap_or(0) as usize;
    let pkt_type = get_u16(pkt, 6).unwrap_or(0);
    if pkt_type == 0x00e5 {
        return false; // Management frame, not data.
    }
    if off < 19 || off >= pkt.len() {
        return false;
    }
    let end = if rx_len == 0 {
        pkt.len()
    } else {
        off.saturating_add(rx_len).min(pkt.len())
    };
    if end < off + 14 {
        return false;
    }

    let (et, payload_start) = if off + 22 <= end {
        let llc = &pkt[off + 14..off + 20];
        if llc == [0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00] || llc == [0xaa, 0xaa, 0x03, 0x00, 0x00, 0xf8] {
            (u16::from_be_bytes([pkt[off + 20], pkt[off + 21]]), off + 22)
        } else {
            (u16::from_be_bytes([pkt[off + 12], pkt[off + 13]]), off + 14)
        }
    } else {
        (u16::from_be_bytes([pkt[off + 12], pkt[off + 13]]), off + 14)
    };

    let mut payload = &pkt[payload_start..end];
    let mut eth_type = et;
    if eth_type == 0x8100 && payload.len() >= 4 {
        // Strip 802.1Q VLAN tag if firmware leaves one in place.
        eth_type = u16::from_be_bytes([payload[2], payload[3]]);
        payload = &payload[4..];
    }

    out_eth.clear();
    out_eth.reserve(14 + payload.len());
    out_eth.extend_from_slice(&pkt[off..off + 6]); // dst
    out_eth.extend_from_slice(&pkt[off + 6..off + 12]); // src
    out_eth.extend_from_slice(&eth_type.to_be_bytes());
    out_eth.extend_from_slice(payload);
    true
}
