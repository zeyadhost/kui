// SPDX-License-Identifier: MIT
//! Original byte encoders for the pinned 8000C firmware. No native Rust
//! layout crosses the device boundary. Numbers below are wire offsets.
use super::firmware::{word, Result};
use alloc::{string::String, vec::Vec};
fn put(buf: &mut [u8], off: usize, value: u32) {
    buf[off..off + 4].copy_from_slice(&value.to_le_bytes());
}

// OpenBSD if_iwmreg.h iwm_cmd_header_wide, iwm_tfd. DQA queue zero,
// one outstanding command, one DMA32 transfer buffer per 128-byte TFD.
pub fn command(id: u16, slot: u8, addr: u32, data: &[u8]) -> Result<(Vec<u8>, [u8; 128])> {
    let header = if id > 255 { 8 } else { 4 };
    if data.len() > 4092 - header {
        return Err("command too long");
    }
    let mut cmd = Vec::with_capacity(header + data.len());
    cmd.extend_from_slice(&[id as u8, (id >> 8) as u8, slot, 0]);
    if header == 8 {
        cmd.extend_from_slice(&(data.len() as u32).to_le_bytes());
    }
    cmd.extend_from_slice(data);
    let mut descriptor = [0; 128];
    descriptor[3] = 1;
    put(&mut descriptor, 4, addr);
    put(&mut descriptor, 8, (cmd.len() as u32) << 4);
    Ok((cmd, descriptor))
}

// NetBSD if_iwm.c iwm_notif_intr, legacy 256-entry FH ring. Advertise
// batches of eight; the device must never catch the consumer.
pub fn replenish(next: u8) -> u32 {
    u32::from(next.wrapping_sub(1) & !7)
}

// Linux v6.12 fw/api/alive.h iwl_alive_ntf_v3 and FreeBSD if_iwmreg.h
// iwm_lmac_alive. ALIVE arrives unsolicited, not as a command reply.
#[derive(Debug, PartialEq)]
pub struct Alive {
    pub major: u32,
    pub minor: u32,
    pub scd: u32,
}
pub fn alive(data: &[u8]) -> Result<Alive> {
    if data.len() != 68 || word(data, 0)? & 0xffff != 0xcafe {
        return Err("ALIVE status/length");
    }
    Ok(Alive {
        major: word(data, 4)?,
        minor: word(data, 8)?,
        scd: word(data, 40)?,
    })
}

// OpenBSD if_iwm.c iwm_send_paging_cmd. CSS followed by five blocks,
// the last containing six pages. Addresses are in units of 4096 bytes.
pub fn paging(css: u32) -> [u8; 144] {
    let mut body = [0; 144];
    put(&mut body, 0, 0x306);
    put(&mut body, 4, 15);
    put(&mut body, 8, 5);
    put(&mut body, 12, css >> 12);
    for n in 0..5 {
        put(&mut body, 16 + 4 * n, (css >> 12) + 1 + 8 * n as u32);
    }
    body
}

// OpenBSD if_iwm.c iwm_add_aux_sta, if_iwmreg.h iwm_add_sta_cmd.
// Firmware-only auxiliary context on Q1. All data TIDs disabled.
pub const AUX_QUEUE: [u8; 12] = [0, 1, 8, 1, 1, 0, 5, 64, 0, 0, 0, 0];
pub fn aux() -> [u8; 48] {
    let mut body = [0; 48];
    body[2..4].fill(0xff);
    body[4] = 4;
    body[16] = 1;
    body[35] = 4;
    body[40] = 2;
    body
}

// Linux v6.12 fw/api/scan.h iwl_scan_config_v1, iwl_scan_req_umac.v7,
// iwl_scan_req_umac_tail_v1. Cross-checked with FreeBSD if_iwm_scan.c iwm_umac_scan.
// The channel capacity TLV fixes the schedule offset, even for 11 channels.
const CHANNELS: usize = 11;
const CAPACITY: usize = 52;
pub const TAIL: usize = 48 + 8 * CAPACITY;
pub fn config(mac: [u8; 6]) -> [u8; 36 + CAPACITY] {
    let mut body = [0; 36 + CAPACITY];
    put(&mut body, 0, 0x2ef09 | ((CHANNELS as u32) << 26));
    put(&mut body, 4, 3);
    put(&mut body, 8, 3);
    put(&mut body, 12, 0x0fff0fff);
    body[24..28].copy_from_slice(&[10, 110, 44, 90]);
    body[28..34].copy_from_slice(&mac);
    body[34] = 1;
    for n in 0..CHANNELS {
        body[36 + n] = (n + 1) as u8;
    }
    body
}
pub fn scan() -> [u8; TAIL + 1220] {
    let mut body = [0; TAIL + 1220];
    put(&mut body, 8, 2);
    // Passive, pass all, iteration complete, adaptive dwell. No probe
    // template, directed SSIDs or active-channel flags.
    put(&mut body, 12, 0x202c);
    body[16..24].copy_from_slice(&[10, 110, 44, 2, 10, 0, 44, 1]);
    put(&mut body, 40, 2);
    body[45] = CHANNELS as u8;
    for n in 0..CHANNELS {
        body[48 + 8 * n + 4] = (n + 1) as u8;
        body[48 + 8 * n + 5] = 1;
    }
    body[TAIL + 2] = 1;
    body
}

// OpenBSD if_iwmreg.h iwm_rx_phy_info, iwm_rx_mpdu_res_start and
// NetBSD if_iwm.c iwm_get_signal_strength. Energy is the magnitude in dBm.
pub fn signal(data: &[u8]) -> Option<(u16, i16)> {
    let channel = u16::from_le_bytes(data.get(22..24)?.try_into().ok()?);
    let energy = data
        .get(28..31)?
        .iter()
        .copied()
        .filter(|n| *n != 0)
        .min()?;
    (1..=11)
        .contains(&channel)
        .then_some((channel, -i16::from(energy)))
}
#[derive(Debug)]
pub struct Beacon {
    pub ssid: String,
    pub bssid: [u8; 6],
    pub channel: u16,
    pub dbm: i16,
}
pub fn beacon(data: &[u8], (channel, dbm): (u16, i16)) -> Option<Beacon> {
    let n = word(data, 0).ok()? as u16 as usize;
    let frame = data.get(4..4 + n)?;
    if word(data, 4 + n).ok()? & 3 != 3 || frame.first() != Some(&0x80) {
        return None;
    }
    let bssid = frame.get(16..22)?.try_into().ok()?;
    let mut ies = frame.get(36..)?;
    while ies.len() >= 2 {
        let len = usize::from(ies[1]);
        let payload = ies.get(2..2 + len)?;
        if ies[0] == 0 {
            if len > 32 {
                return None;
            }
            let ssid = if len == 0 {
                "<hidden>".into()
            } else {
                payload
                    .iter()
                    .map(|b| {
                        if b.is_ascii_graphic() || *b == b' ' {
                            char::from(*b)
                        } else {
                            '?'
                        }
                    })
                    .collect()
            };
            return Some(Beacon {
                ssid,
                bssid,
                channel,
                dbm,
            });
        }
        ies = &ies[2 + len..];
    }
    None
}

// FreeBSD if_iwm.c iwm_handle_rxb, OpenBSD if_iwmreg.h iwm_rx_packet.
// A completed page may contain several 64-byte-aligned notifications.
// Keep asynchronous events even if they arrive beside a command response.
#[derive(Default)]
pub struct Events {
    pub boot: Option<Alive>,
    pub calibration: Vec<Vec<u8>>,
    pub init_done: bool,
    pub scanning: bool,
    pub complete: bool,
    pub result: Option<Beacon>,
    pub pending: Option<(u16, u8)>,
    pub last: u16,
    pub status: u32,
    phy: Option<(u16, i16)>,
}
impl Events {
    pub fn page(&mut self, mut page: &[u8]) -> Result<()> {
        while page.len() >= 8 {
            let raw = word(page, 0)?;
            if raw == 0 || raw == 0x55550000 {
                break;
            }
            let end = 4 + (raw as usize & 0x3fff);
            let data = page.get(8..end).ok_or("RX length")?;
            let id = u16::from_le_bytes([page[4], page[5]]);
            self.last = id;
            self.status = word(data, 0).unwrap_or(0);
            if id == 2 {
                return Err("firmware error response");
            }
            if page[7] == 0 && self.pending == Some((id, page[6])) {
                if id == 0x18 && (data.len() < 4 || self.status & 0xff != 1) {
                    return Err("aux status");
                }
                self.pending = None;
            } else if page[7] & 0x80 != 0 {
                match id {
                    1 => self.boot = Some(alive(data)?),
                    4 => self.init_done = true,
                    0x6b => {
                        let h = word(data, 0)?;
                        let size = 4 + (h >> 16) as usize;
                        if !matches!(h as u16, 1 | 2 | 4 | 5)
                            || self.calibration.len() >= 64
                            || size > 4088
                        {
                            return Err("calibration limits");
                        }
                        self.calibration
                            .push(data.get(..size).ok_or("calibration length")?.to_vec());
                    }
                    0xc0 if self.scanning => self.phy = signal(data),
                    0xc1 if self.scanning && self.result.is_none() => {
                        if let Some(phy) = self.phy {
                            self.result = beacon(data, phy);
                        }
                    }
                    0x10f | 0xf if self.scanning => self.complete = true,
                    _ => {}
                }
            } else if page[5] & 0x40 != 0 && self.pending.is_some_and(|(_, slot)| slot == page[6]) {
                return Err("command rejected");
            }
            page = page.get(end.next_multiple_of(64)..).unwrap_or_default();
        }
        Ok(())
    }
}
