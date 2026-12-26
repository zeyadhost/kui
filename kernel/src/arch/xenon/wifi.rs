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
        let mut i = 19usize;
        while i + 2 <= entry.len() {
            let id = entry[i];
            let len = entry[i + 1] as usize;
            i += 2;
            if i + len > entry.len() {
                break;
            }
            match id {
                0 => ssid = clean_ssid(&entry[i..i + len]),
                3 if len >= 1 => channel = entry[i],
                48 => security = Security::Rsn,
                _ => {}
            }
            i += len;
        }
        let ap = AccessPoint {
            bssid,
            ssid,
            channel,
            rssi_dbm,
            security,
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

fn send_bulk(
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
                    log.push(format!("wifi: {fw}", fw = summary.brief));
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
