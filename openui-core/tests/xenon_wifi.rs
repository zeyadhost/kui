//! Marvell 88W8786U USB protocol and boot/scan state machine tests.
#![allow(dead_code)]
extern crate alloc;

#[path = "../../kernel/src/arch/xenon/usb_desc.rs"]
mod usb_desc;
#[path = "../../kernel/src/arch/xenon/wifi.rs"]
mod wifi;

use std::collections::VecDeque;

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn cmd_response(seq: u16, cmd: u16, result: u16, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 12 + body.len()];
    out[..4].copy_from_slice(&wifi::USB_TYPE_CMD.to_le_bytes());
    out[4..6].copy_from_slice(&(cmd | 0x8000).to_le_bytes());
    out[6..8].copy_from_slice(&((8 + body.len()) as u16).to_le_bytes());
    out[8..10].copy_from_slice(&seq.to_le_bytes());
    out[10..12].copy_from_slice(&result.to_le_bytes());
    out[12..].copy_from_slice(body);
    out
}

fn sample_bss(ch: u8, bssid: [u8; 6], rssi: u8, ssid: &[u8], secured: bool) -> Vec<u8> {
    let mut ie = vec![0u8, ssid.len() as u8];
    ie.extend_from_slice(ssid);
    ie.extend_from_slice(&[3, 1, ch]);
    if secured {
        ie.extend_from_slice(&[48, 2, 1, 0]);
    }
    let mut entry = Vec::new();
    entry.extend_from_slice(&bssid);
    entry.push(rssi);
    entry.extend_from_slice(&[0u8; 8]); // timestamp
    entry.extend_from_slice(&100u16.to_le_bytes()); // beacon period
    let cap: u16 = if secured { 0x0011 } else { 0x0001 };
    entry.extend_from_slice(&cap.to_le_bytes());
    entry.extend_from_slice(&ie);
    let mut out = Vec::new();
    out.extend_from_slice(&(entry.len() as u16).to_le_bytes());
    out.extend_from_slice(&entry);
    out
}

fn scan_response(entries: &[Vec<u8>]) -> Vec<u8> {
    let body_len: usize = entries.iter().map(Vec::len).sum();
    let mut body = Vec::new();
    body.extend_from_slice(&(body_len as u16).to_le_bytes());
    body.push(entries.len() as u8);
    for e in entries {
        body.extend_from_slice(e);
    }
    cmd_response(3, 0x0006, 0, &body)
}

#[test]
fn exact_boot_and_command_wire_frames() {
    let mut buf = [0u8; 128];
    let n = wifi::build_func_init(&mut buf, 1).unwrap();
    assert_eq!(n, 12);
    assert_eq!(
        &buf[..12],
        &[0xce, 0xfa, 0x0d, 0xf0, 0xa9, 0, 8, 0, 1, 0, 0, 0],
        "must match Free60 FUNC_INIT probe byte for byte"
    );

    assert_eq!(&wifi::build_mrvl_boot(), b"MRVL\x01\0\0\0\0\0\0\0\0\0\0\0");

    assert_eq!(wifi::wire_tx_len(12, 512), 12);
    assert_eq!(wifi::wire_tx_len(16, 512), 16);
    assert_eq!(wifi::wire_tx_len(512, 512), 513);
    assert_eq!(wifi::wire_tx_len(1024, 512), 1025);

    // GET_HW_SPEC size matches mwifiex sizeof(hw_spec) + S_DS_GEN = 63 + 8 = 71.
    let n = wifi::build_command(&mut buf, 2, 0x0003, &[0u8; 63]).unwrap();
    assert_eq!(n, 75);
    assert_eq!(u16_at(&buf, 4), 0x0003);
    assert_eq!(u16_at(&buf, 6), 71);
    assert_eq!(u16_at(&buf, 8), 2);

    // Legacy scan body: bss_mode=3, zero BSSID, NUMPROBES TLV, CHANLIST TLV (7-byte entries).
    let n = wifi::build_scan_command(&mut buf, 3, &[1, 6, 11]).unwrap();
    assert_eq!(u16_at(&buf, 4), 0x0006);
    assert_eq!(buf[12], 3);
    assert_eq!(&buf[13..19], &[0; 6]);
    assert_eq!(u16_at(&buf, 19), 0x0102); // NUMPROBES
    assert_eq!(u16_at(&buf, 21), 2);
    assert_eq!(u16_at(&buf, 23), 1);
    assert_eq!(u16_at(&buf, 25), 0x0101); // CHANLIST
    assert_eq!(u16_at(&buf, 27), 21); // 3 channels * 7 bytes
    assert_eq!(&buf[29..36], &[0, 1, 0, 0, 0, 40, 0]);
    assert_eq!(&buf[36..43], &[0, 6, 0, 0, 0, 40, 0]);
    assert_eq!(&buf[43..50], &[0, 11, 0, 0, 0, 40, 0]);
    assert_eq!(n, 50);
    assert_eq!(u16_at(&buf, 6) as usize, n - 4);
    assert!(wifi::build_scan_command(&mut buf, 3, &[]).is_none());
    assert!(wifi::build_scan_command(&mut buf, 3, &[0]).is_none());
    assert!(wifi::build_scan_command(&mut buf, 3, &[15]).is_none());
}

#[test]
fn probe_and_response_classification_rules() {
    let boot_rom = [1u8, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(wifi::classify_probe(&boot_rom), wifi::ProbeState::BootRom);
    assert_eq!(
        wifi::classify_probe(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        wifi::ProbeState::Unknown,
        "boot ROM reply must be exactly 8 bytes"
    );
    let ev = [0xce, 0xfa, 0xef, 0xbe, 7, 0, 0, 0];
    assert!(wifi::is_init_done_event(&ev));
    assert_eq!(wifi::classify_probe(&ev), wifi::ProbeState::Running);
    assert_eq!(
        wifi::classify_probe(&[0xce, 0xfa, 0x0d, 0xf0, 0xa9, 0x80, 8, 0, 1, 0, 0, 0]),
        wifi::ProbeState::Running
    );
    assert!(wifi::is_cmd_response(&ev, 0x00a9) == false);
}

#[test]
fn scan_response_parsing_dedup_and_bounds() {
    let e1 = sample_bss(1, [1, 2, 3, 4, 5, 6], 60, b"LivingRoom", false);
    let e2 = sample_bss(6, [6, 5, 4, 3, 2, 1], 45, b"Office-5G", true);
    let weak_dup = sample_bss(1, [1, 2, 3, 4, 5, 6], 70, b"LivingRoom", false);
    let mut aps = Vec::new();
    wifi::parse_scan_response(&scan_response(&[e1.clone(), e2.clone(), weak_dup]), &mut aps);
    assert_eq!(aps.len(), 2, "duplicate BSSID deduplicated");
    let office = aps.iter().find(|a| a.ssid == "Office-5G").unwrap();
    assert_eq!(office.channel, 6);
    assert_eq!(office.rssi_dbm, -45);
    assert_eq!(office.security, wifi::Security::Rsn);
    let living = aps.iter().find(|a| a.ssid == "LivingRoom").unwrap();
    assert_eq!(living.rssi_dbm, -60, "weaker duplicate must not replace stronger");

    // Truncated and corrupt lengths never panic or read out of bounds.
    let mut bad = scan_response(&[e2]);
    bad.truncate(18);
    wifi::parse_scan_response(&bad, &mut aps);
    let mut corrupt = scan_response(&[e1]);
    corrupt[15..17].copy_from_slice(&0xffffu16.to_le_bytes());
    wifi::parse_scan_response(&corrupt, &mut aps);
    for cut in 0..corrupt.len() {
        wifi::parse_scan_response(&corrupt[..cut], &mut aps);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MockMode {
    BootRom,
    Running,
    GarbageProbe,
}

struct MockRadio {
    mode: MockMode,
    mrvl_count: usize,
    first_message: Option<Vec<u8>>,
    out_frames: Vec<Vec<u8>>,
    inbox: VecDeque<Vec<u8>>,
}

impl MockRadio {
    fn new(mode: MockMode) -> Self {
        Self {
            mode,
            mrvl_count: 0,
            first_message: None,
            out_frames: Vec::new(),
            inbox: VecDeque::new(),
        }
    }
}

impl wifi::RadioBus for MockRadio {
    fn bulk(&mut self, ep: u8, data: &mut [u8], _timeout_ms: usize) -> Option<usize> {
        if ep & 0x80 == 0 {
            assert_eq!(ep, 1);
            assert!(!data.is_empty() && data.len() <= 513);
            let frame = data.to_vec();
            if self.first_message.is_none() {
                self.first_message = Some(frame.clone());
            }
            self.out_frames.push(frame.clone());

            if frame.starts_with(b"MRVL") {
                self.mrvl_count += 1;
                assert_eq!(self.mode, MockMode::BootRom, "MRVL sent to non-boot-ROM radio!");
                assert!(self.mrvl_count <= 1);
                self.inbox.push_back(vec![2, 0, 0, 0, 0, 0, 0, 0]); // boot ROM ack (not init done)
                self.inbox
                    .push_back([0xce, 0xfa, 0xef, 0xbe, 7, 0, 0, 0].to_vec()); // EVENT_INIT_DONE
                return Some(data.len());
            }

            let cmd = u16_at(&frame, 4);
            let seq = u16_at(&frame, 8);
            match cmd {
                0x00a9 => {
                    if self.mode == MockMode::GarbageProbe && self.mrvl_count == 0 && self.out_frames.len() <= 1 {
                        self.inbox.push_back(vec![0x55; 16]);
                    } else if self.mode == MockMode::BootRom
                        && self.out_frames.len() == 1
                        && self.mrvl_count == 0
                    {
                        self.inbox.push_back(vec![1, 0, 0, 0, 0, 0, 0, 0]);
                    } else {
                        self.inbox.push_back(cmd_response(seq, 0x00a9, 0, &[]));
                    }
                }
                0x0003 => {
                    let mut body = vec![0u8; 63];
                    body[8..14].copy_from_slice(&[0x00, 0x1b, 0x2d, 0xaa, 0xbb, 0xcc]);
                    body[18..22].copy_from_slice(&0x1234_5678u32.to_le_bytes());
                    self.inbox.push_back(cmd_response(seq, 0x0003, 0, &body));
                }
                0x0006 => {
                    // Find CHANLIST TLV (after NUMPROBES at byte 19).
                    assert_eq!(u16_at(&frame, 25), 0x0101);
                    let len = u16_at(&frame, 27) as usize;
                    let mut entries = Vec::new();
                    for off in (29..29 + len).step_by(7) {
                        let ch = frame[off + 1];
                        entries.push(sample_bss(
                            ch,
                            [0x10, 0x20, 0x30, 0x40, 0x50, ch],
                            50 + ch,
                            format!("Net-{ch}").as_bytes(),
                            ch % 2 == 0,
                        ));
                    }
                    self.inbox.push_back(scan_response(&entries));
                }
                0x00d9 => {
                    assert_eq!(frame.len(), 20, "RECONFIGURE_TX_BUFF wire length");
                    assert_eq!(u16_at(&frame, 12), 1);
                    assert_eq!(u16_at(&frame, 14), 2048);
                    self.inbox.push_back(cmd_response(seq, 0x00d9, 0, &[]));
                }
                0x0028 => {
                    assert_eq!(frame.len(), 16, "MAC_CONTROL wire length");
                    assert_eq!(u32_at(&frame, 12), 0x0001_0013);
                    self.inbox.push_back(cmd_response(seq, 0x0028, 0, &[]));
                }
                other => panic!("unexpected Marvell command {other:#x}"),
            }
            return Some(data.len());
        }
        assert_eq!(ep, 0x81);
        if let Some(frame) = self.inbox.pop_front() {
            let n = frame.len().min(data.len());
            data[..n].copy_from_slice(&frame[..n]);
            Some(n)
        } else {
            None
        }
    }

    fn delay_ms(&mut self, _ms: u64) {}
}

#[test]
fn boot_rom_mrvl_then_hw_spec_and_three_batch_scan() {
    let mut mock = MockRadio::new(MockMode::BootRom);
    let mut log = Vec::new();
    let summary = wifi::bring_up(&mut mock, 1, 0x81, &mut log);
    assert!(summary.running, "{log:#?}");
    assert_eq!(mock.mrvl_count, 1);
    assert_eq!(summary.mac, Some([0x00, 0x1b, 0x2d, 0xaa, 0xbb, 0xcc]));
    assert_eq!(summary.aps.len(), 11, "channels 1..=11 all scanned");
    assert!(summary.brief.contains("11 networks"), "{}", summary.brief);
    assert_eq!(
        mock.out_frames.iter().filter(|f| f.starts_with(b"MRVL")).count(),
        1
    );
    assert_eq!(
        u32_at(mock.first_message.as_ref().unwrap(), 0),
        wifi::USB_TYPE_CMD
    );
}

#[test]
fn already_running_firmware_never_receives_mrvl() {
    let mut mock = MockRadio::new(MockMode::Running);
    let mut log = Vec::new();
    let summary = wifi::bring_up(&mut mock, 1, 0x81, &mut log);
    assert!(summary.running, "{log:#?}");
    assert_eq!(mock.mrvl_count, 0);
    assert_eq!(summary.aps.len(), 11);
}

#[test]
fn inconclusive_probe_stops_without_touching_pipe() {
    let mut mock = MockRadio::new(MockMode::GarbageProbe);
    let mut log = Vec::new();
    let summary = wifi::bring_up(&mut mock, 1, 0x81, &mut log);
    assert!(!summary.running);
    assert_eq!(mock.mrvl_count, 0);
    assert_eq!(mock.out_frames.len(), 1, "only the safe probe was sent");
}

#[test]
fn command_endpoints_from_usb_config() {
    let mut raw = vec![
        9u8, 2, 46, 0, 1, 1, 0, 128, 50,
        9, 4, 0, 0, 4, 255, 255, 255, 0,
    ];
    for ep in [0x01u8, 0x81, 0x02, 0x82] {
        raw.extend_from_slice(&[7, 5, ep, 2, 0, 2, 0]);
    }
    let cfg = usb_desc::parse_config_descriptor(&raw).unwrap();
    assert_eq!(wifi::command_endpoints(&cfg), Some((0x01, 0x81)));
}
