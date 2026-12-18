// SPDX-License-Identifier: MIT
//! Original byte encoders for the pinned 8000C firmware. No native Rust
//! layout crosses the device boundary. Numbers below are wire offsets.
use super::association::{self, Band, Beacon, Exchange};
use super::firmware::{word, Result};
use super::{survey::Survey, wpa};
use alloc::{format, vec::Vec};
use zeroize::Zeroizing;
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
// The channel capacity TLV fixes the schedule offset, independent of pass size.

const CAPACITY: usize = 52;
pub const TAIL: usize = 48 + 8 * CAPACITY;
pub fn config(mac: [u8; 6]) -> [u8; 36 + CAPACITY] {
    let mut body = [0; 36 + CAPACITY];
    // Linux mvm/scan.c iwl_mvm_fill_scan_config_v1 lists both bands
    // in one config. Version 7 channel descriptors carry the channel number.
    let channels = Band::ALL.into_iter().flat_map(Band::channels);
    let count = channels.clone().count();
    put(&mut body, 0, 0x2ef09 | ((count as u32) << 26));
    put(&mut body, 4, 3);
    put(&mut body, 8, 3);
    put(&mut body, 12, 0x0fff0fff);
    body[24..28].copy_from_slice(&[10, 110, 44, 90]);
    body[28..34].copy_from_slice(&mac);
    body[34] = 1;
    for (n, &channel) in channels.enumerate() {
        body[36 + n] = channel;
    }
    body
}
pub fn scan(band: Band) -> [u8; TAIL + 1220] {
    let mut body = [0; TAIL + 1220];
    put(&mut body, 8, 2);
    // Passive, pass all, iteration complete, adaptive dwell. No probe
    // template, directed SSIDs or active-channel flags.
    put(&mut body, 12, 0x202c);
    body[16..24].copy_from_slice(&[10, 110, 44, 2, 10, 0, 44, 1]);
    put(&mut body, 40, 2);
    body[45] = band.channels().len() as u8;
    for (n, &channel) in band.channels().iter().enumerate() {
        body[48 + 8 * n + 4] = channel;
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
    Band::for_channel(channel)?;
    Some((channel, -i16::from(energy)))
}
// At most one incoming EAPOL-Key. M1 can share the association RX page,
// and M3 can precede the Q5 completion of M2. No general data queue.
pub struct KeyEvents {
    ap: [u8; 6],
    local: [u8; 6],
    channel: u16,
    associated: bool,
    pub body: Option<Zeroizing<Vec<u8>>>,
    pub slot: Option<u8>,
    pub status: Option<u8>,
}
impl KeyEvents {
    pub fn new(ap: &Beacon, local: [u8; 6]) -> Self {
        Self {
            ap: ap.bssid,
            local,
            channel: ap.channel,
            associated: false,
            body: None,
            slot: None,
            status: None,
        }
    }
    fn receive(&mut self, data: &[u8], channel: u16) -> Result<()> {
        if !self.associated || self.channel != channel {
            return Ok(());
        }
        if let Some(body) =
            association::checked_frame(data).and_then(|f| wpa::key_body(f, &self.ap, &self.local))
        {
            if self.body.is_some() {
                return Err("duplicate EAPOL-Key");
            }
            self.body = Some(Zeroizing::new(body.to_vec()));
        }
        Ok(())
    }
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
    scan_band: Band,
    pub complete: bool,
    pub survey: Survey,
    pub exchange: Option<Exchange>,
    pub exchange_frames: u32,
    auth_retried: bool,
    pub keys: Option<KeyEvents>,
    pub data: Option<super::ccmp::Probe>,
    phy_gp2: u32,
    pub session_active: bool,
    pub disconnect: Option<(&'static str, u16)>,
    session_uid: Option<u32>,
    // Preserve the two replies independently of later packets on the same page.
    add_reply: Option<[u32; 4]>,
    notification: Option<[u32; 6]>,
    pub last_len: usize,
    pub pending: Option<(u16, u8)>,
    pub last: u16,
    pub status: u32,
    phy: Option<(u16, i16)>,
}
impl Events {
    // Reuse the firmware scan slot only after its completion notification.
    pub fn begin_scan(&mut self, band: Band) -> Result<()> {
        if self.scanning {
            return Err("previous scan still active");
        }
        self.complete = false;
        self.phy = None;
        self.scan_band = band;
        self.scanning = true;
        Ok(())
    }

    // Linux v6.12 mvm/time-event.c iwl_mvm_time_event_response obtains
    // the UID here. OpenBSD if_iwm.c iwm_send_time_event_cmd permits zero,
    // while fw/api/time-event.h describes bit 0 as success. Accept either
    // receipt without error bits. Only the separate START can authorize TX.
    fn time_event_reply(&mut self, data: &[u8]) -> Result<()> {
        if data.len() != 16 {
            return Err("invalid ADD response length");
        }
        let reply = [
            word(data, 0)?,
            word(data, 4)?,
            word(data, 8)?,
            word(data, 12)?,
        ];
        self.add_reply = Some(reply);
        let [status, kind, uid, mac] = reply;
        if kind != 0 || mac != 0 {
            return Err("ADD type or MAC context mismatch");
        }
        if status & !1 != 0 {
            return Err("ADD response error bits");
        }
        self.session_uid = Some(uid);
        Ok(())
    }

    // fw/api/time-event.h iwl_time_event_notif and iwl_mvm_te_notif.
    fn time_event_notice(&mut self, data: &[u8]) -> Result<()> {
        let Some(uid) = self.session_uid else {
            return Ok(());
        };
        if word(data, 8)? != uid {
            return Ok(());
        }
        self.session_active = false;
        if data.len() != 24 {
            return Err("invalid time event notification length");
        }
        let mac = word(data, 12)?;
        let action = word(data, 16)?;
        let status = word(data, 20)?;
        self.notification = Some([word(data, 0)?, word(data, 4)?, uid, mac, action, status]);
        if mac != 0 {
            return Err("notification MAC context mismatch");
        }
        if status == 0 {
            return Err("time event not executed");
        }
        // A successful END retires the temporary association protection.
        // The associated MAC owns the channel after M4 and key installation.
        // DHCP can outlive the 2000 TU protection window.
        if action == 2 && self.data.is_some() {
            self.session_uid = None;
            return Ok(());
        }
        if action & 2 != 0 {
            return Err("time event ended");
        }
        if action != 1 {
            return Err("unexpected time event action");
        }
        self.session_active = true;
        Ok(())
    }

    pub fn log_time_event(&mut self, log: &mut dyn FnMut(&str)) {
        if let Some([status, kind, uid, mac]) = self.add_reply.take() {
            log(&format!(
                "wifi: TE ADD reply status={status:08x} type={kind} uid={uid} mac_ctx={mac}"
            ));
        }
        if let Some([gp2, session, uid, mac, action, status]) = self.notification.take() {
            if action & 2 != 0 {
                log("wifi: association TIME END");
            }
            log(&format!("wifi: TE notify gp2={gp2} session={session} uid={uid} mac_ctx={mac} action={action:#x} status={status}"));
        }
    }

    pub fn begin_exchange(&mut self, exchange: Exchange) {
        self.phy = None;
        self.exchange_frames = 0;
        self.exchange = Some(exchange);
    }

    // One completed auth TX may consume an extra Q5 descriptor. Keep
    // protocol slots (including EAPOL and DHCP) independent of that extra
    // descriptor. Only one TX is outstanding and its buffer is reused
    // only after completion. Never rewind the hardware write pointer.
    pub fn queue_slot(&self, logical: u8) -> u8 {
        logical.wrapping_add(u8::from(self.auth_retried))
    }

    pub fn retry_auth(&mut self, step: association::Step, why: &str) -> bool {
        if self.auth_retried
            || step != association::Step::Auth
            || why != "matching response timeout"
            || !self
                .exchange
                .as_ref()
                .is_some_and(|x| matches!(x.tx, Some(1 | 2)) && x.response.is_none())
        {
            return false;
        }
        self.auth_retried = true;
        true
    }

    pub fn timeout_detail(&self) -> &'static str {
        if self.exchange_frames == 0 {
            "no frame arrived"
        } else {
            "frame arrived but did not match"
        }
    }

    fn mpdu(&mut self, data: &[u8]) -> Result<()> {
        if self.exchange.is_some() {
            self.exchange_frames = self.exchange_frames.saturating_add(1);
        }
        let Some((channel, dbm)) = self.phy.take() else {
            if let Some(probe) = &mut self.data {
                probe.rx.missing_phy = probe.rx.missing_phy.saturating_add(1);
            }
            return Ok(());
        };
        if let Some(probe) = &mut self.data {
            if let Some(reason) = probe.disconnect_reason(data, channel) {
                self.disconnect = Some(reason);
                return Err("AP disconnected station");
            }
            probe.receive(data, channel);
            return Ok(());
        }
        if self.scanning {
            if Band::for_channel(channel) == Some(self.scan_band) {
                self.survey.observe(data, channel, dbm, self.phy_gp2);
            }
        } else if let Some(exchange) = &mut self.exchange {
            exchange.reply(data, channel);
            if let Some(keys) = &mut self.keys {
                keys.associated = exchange
                    .response
                    .is_some_and(|r| r.validate(association::Step::Assoc).is_ok());
            }
        }
        if let Some(keys) = &mut self.keys {
            keys.receive(data, channel)?;
        }
        Ok(())
    }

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
            self.last_len = data.len();
            self.status = word(data, 0).unwrap_or(0);
            if id == 2 {
                return Err("firmware error response");
            }
            if page[7] == 0 && self.pending == Some((id, page[6])) {
                if id == 0x17 && (data.len() != 4 || self.status != 1) {
                    return Err("CCMP station key rejected");
                }
                if id == 0x18 && (data.len() < 4 || self.status & 0xff != 1) {
                    return Err("station status");
                }
                if id == 0x2b && word(data, 0)? != 0 {
                    return Err("binding rejected");
                }
                if id == 0x29 {
                    self.time_event_reply(data)?;
                }
                self.pending = None;
            } else if id == 0x1c && page[7] == association::QUEUE {
                let logical = page[6].wrapping_sub(u8::from(self.auth_retried));
                if let Some(probe) = &mut self.data {
                    probe.completion(logical, data)?;
                } else if let Some(exchange) = &mut self.exchange {
                    exchange.completion(logical, data)?;
                } else if let Some(keys) = &mut self.keys {
                    if keys.slot == Some(logical) && keys.status.is_none() {
                        if data.len() < 44 || data[0] != 1 {
                            return Err("invalid EAPOL TX status");
                        }
                        keys.status = Some(data[36]);
                    }
                }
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
                    0xc0 if self.scanning
                        || self.exchange.is_some()
                        || self.keys.is_some()
                        || self.data.is_some() =>
                    {
                        self.phy = signal(data);
                        self.phy_gp2 = word(data, 4).unwrap_or(0);
                    }
                    0xc1 => self.mpdu(data)?,
                    // iwl_umac_scan_complete, UID zero. An iteration or a beacon
                    // cannot release the channel for association.
                    0x10f | 0xf if self.scanning && word(data, 0)? == 0 => {
                        if data.len() < 16 || data[6] != 1 {
                            return Err("scan aborted or malformed");
                        }
                        self.complete = true;
                        self.scanning = false;
                        self.phy = None;
                    }
                    0x2a => self.time_event_notice(data)?,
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
