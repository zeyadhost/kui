// SPDX-License-Identifier: MIT
//! One station, one exchange per step. Only the lab handshake can send EAPOL.
//! IEEE 802.11 management frame bodies, with API 36 command field offsets
//! checked against OpenBSD if_iwmreg.h. All multibyte fields are little endian.
use super::firmware::{word, Result};
use super::regulatory::ChannelPlan;
use super::wpa;
use alloc::{boxed::Box, format, vec, vec::Vec};
use zeroize::Zeroizing;

// Local channel subset. Membership alone never grants transmit permission.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Band {
    #[default]
    Low,
    High,
}
impl Band {
    pub const ALL: [Self; 2] = [Self::Low, Self::High];

    pub fn channels(self) -> &'static [u8] {
        match self {
            Self::Low => &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13],
            Self::High => &[36, 40, 44, 48, 149, 153, 157, 161, 165],
        }
    }

    pub fn for_channel(channel: u16) -> Option<Self> {
        let n = u8::try_from(channel).ok()?;
        Self::ALL.into_iter().find(|b| b.channels().contains(&n))
    }
}

pub const QUEUE: u8 = 5; // IWM_DQA_MIN_MGMT_QUEUE
pub const QUEUE_CFG: [u8; 12] = [0, 0, 0, QUEUE, 1, 0, 1, 64, 0, 0, 0, 0];

// 500 kb/s units in firmware bitmap order, then Intel PLCP codes
// (if_iwmreg.h IWM_RATE_*_PLCP). Bit 7 in an IE marks a basic rate.
const RATES: [u8; 12] = [2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108];
const PLCP: [u8; 12] = [10, 20, 55, 110, 13, 15, 5, 7, 9, 11, 1, 3];

fn half(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn put(b: &mut [u8], at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

// Preserve exact SSID octets for association, independent of the local display.
#[derive(Clone)]
pub struct Beacon {
    pub bssid: [u8; 6],
    pub channel: u16,
    pub band: Band,
    tx_mask: u8,
    rx_mask: u8,
    pub dbm: i16,
    ssid: Vec<u8>,
    pub rates: Vec<u8>,
    pub ht: bool,
    caps: u16,
    basic: u16,
    rate_index: usize,
    pub rsne: Vec<u8>,
    pub gp2: u32,
    interval: u16,
    tsf: u64,
    dtim: Option<(u8, u8)>,
    secured: bool,
}

// if_iwmreg.h iwm_rx_mpdu_res_start and IWM_RX_MPDU_RES_STATUS_*.
// Require both CRC and overrun checks before interpreting the MAC header.
pub fn checked_frame(data: &[u8]) -> Option<&[u8]> {
    let end = 4 + usize::from(half(data, 0)?);
    if word(data, end).ok()? & 3 != 3 {
        return None;
    }
    data.get(4..end)
}

fn mpdu(data: &[u8]) -> Option<&[u8]> {
    let frame = checked_frame(data)?;
    // Management response or beacon, no DS, fragmentation, protection or HT control.
    if frame.get(1)? & 0xc7 != 0 || frame.get(22)? & 15 != 0 {
        return None;
    }
    Some(frame)
}

// Beacons and successful association responses both require Supported
// Rates (IE 1). Extended Supported Rates (IE 50) can only supplement it.
fn parse_rates<'a>(
    mut ies: &'a [u8],
    mut other: impl FnMut(u8, &'a [u8]) -> Option<()>,
) -> Option<(u16, u16)> {
    let mut seen = false;
    let mut supported = 0u16;
    let mut basic = 0u16;
    while !ies.is_empty() {
        let id = ies[0];
        let n = usize::from(*ies.get(1)?);
        let bytes = ies.get(2..2 + n)?;
        ies = &ies[2 + n..];
        if !matches!(id, 1 | 50) {
            other(id, bytes)?;
            continue;
        }
        if n == 0 || (id == 1 && (seen || n > 8)) {
            return None;
        }
        seen |= id == 1;
        for &r in bytes {
            if let Some(i) = RATES.iter().position(|&v| v == r & 127) {
                supported |= 1 << i;
                if r & 128 != 0 {
                    basic |= 1 << i;
                }
            } else if r & 128 != 0 {
                return None; // unsupported mandatory rate or membership selector
            }
        }
    }
    (seen && supported != 0).then_some((supported, basic))
}

// Linux mvm/mac-ctxt.c iwl_mvm_ack_rates: include mandatory rates below
// the lowest basic rate of each modulation, or all if that set is empty.
// These are ACK fallbacks only. Management TX still uses the advertised set.
fn ack_mask(basic: u8, mandatory: u8) -> u8 {
    let lower = (1u16 << basic.trailing_zeros()) - 1;
    basic | (mandatory & lower as u8)
}

// A visible name can be heard even when its basic rates, mode or security
// exclude association. Validate frame and channel before reporting reception.
#[derive(Clone, Copy)]
pub struct Advertisement<'a> {
    pub(super) frame: &'a [u8],
    pub(super) bssid: [u8; 6],
    pub ssid: &'a [u8],
    channel: u16,
}

pub fn advertisement(data: &[u8], channel: u16) -> Option<Advertisement<'_>> {
    let f = mpdu(data)?;
    let bssid: [u8; 6] = f.get(16..22)?.try_into().ok()?;
    if f[0] != 0x80
        || bssid[0] & 1 != 0
        || bssid == [0; 6]
        || f[10..16] != bssid
        || Band::for_channel(channel).is_none()
    {
        return None;
    }
    let mut ssid = None;
    let mut ies = f.get(36..)?;
    while !ies.is_empty() {
        let size = usize::from(*ies.get(1)?);
        let bytes = ies.get(2..2 + size)?;
        match ies[0] {
            0 => {
                if ssid.is_some() || size > 32 {
                    return None;
                }
                ssid = Some(bytes);
            }
            3 | 61 => {
                // Ignore adjacent-channel reception and conflicting primary IEs.
                if size != (if ies[0] == 3 { 1 } else { 22 }) || u16::from(bytes[0]) != channel {
                    return None;
                }
            }
            _ => {}
        }
        ies = &ies[2 + size..];
    }
    Some(Advertisement {
        frame: f,
        ssid: ssid?,
        bssid,
        channel,
    })
}

#[cfg(test)]
pub fn beacon(data: &[u8], (channel, dbm): (u16, i16)) -> Option<Beacon> {
    let mut ap = advertisement(data, channel)?.eligible(dbm)?;
    ap.authorize(&ChannelPlan::fixture()).ok()?;
    Some(ap)
}

impl Advertisement<'_> {
    pub fn hidden(&self) -> bool {
        self.ssid.iter().all(|&b| b == 0)
    }

    pub fn private(&self) -> bool {
        self.frame[34] & 16 != 0
    }

    pub fn eligible(self, dbm: i16) -> Option<Beacon> {
        if self.hidden() {
            return None;
        }
        let Self {
            frame: f,
            bssid,
            channel,
            ssid,
        } = self;
        let caps = half(f, 34)?;
        if caps & 3 != 1 {
            return None;
        }
        let mut ht = false;
        let mut rsne = Vec::new();
        let mut dtim = None;
        let (supported, basic) = parse_rates(&f[36..], |id, bytes| {
            match id {
                5 if bytes.len() >= 4 && bytes[0] < bytes[1] => dtim = Some((bytes[0], bytes[1])),
                48 => {
                    // Duplicate IEs cannot match a single valid RSNE.
                    rsne.extend([48, bytes.len() as u8]);
                    rsne.extend(bytes);
                }
                45 if bytes.len() == 26 => ht = bytes[3] & 1 != 0,
                _ => {}
            }
            Some(())
        })?;
        // Legacy 5 GHz management traffic uses OFDM only. Never
        // discard an unsupported *mandatory* rate to make an AP fit.
        let band = Band::for_channel(channel)?;
        let supported = if band == Band::High {
            if basic & 15 != 0 {
                return None;
            }
            // Advertise all eight local OFDM rates, retaining the AP basic
            // flags. Management frames use the lowest advertised basic rate.
            0xff0
        } else {
            supported
        };
        let rate_index = (0..RATES.len())
            .filter(|i| basic & (1 << i) != 0)
            .min_by_key(|&i| RATES[i])?;
        let mut rates = Vec::new();
        for (i, &rate) in RATES.iter().enumerate() {
            if supported & (1 << i) != 0 {
                rates.push(rate | if basic & (1 << i) != 0 { 128 } else { 0 });
            }
        }
        Some(Beacon {
            bssid,
            channel,
            band,
            tx_mask: 0,
            rx_mask: 0,
            dbm,
            ssid: ssid.to_vec(),
            rates,
            ht,
            caps,
            basic,
            rate_index,
            rsne,
            gp2: 0,
            interval: half(f, 32)?,
            tsf: u64::from_le_bytes(f[24..32].try_into().ok()?),
            dtim,
            secured: false,
        })
    }
}

impl Beacon {
    // A decoded beacon is evidence of reception only. Revalidate against
    // the current scan plan before adding a PHY or preparing any TX.
    pub fn authorize(&mut self, plan: &ChannelPlan) -> Result<()> {
        self.tx_mask = 0;
        self.rx_mask = 0;
        let ch = plan.get(self.channel).ok_or("channel outside scan plan")?;
        if !ch.may_join || ch.band != self.band || u16::from(ch.number) != self.channel {
            return Err("channel not permitted for association");
        }
        if plan.tx == 0 || plan.rx == 0 || (plan.tx | plan.rx) & !7 != 0 {
            return Err("invalid station antenna mask");
        }
        self.ht &= ch.ht20;
        self.tx_mask = plan.tx;
        self.rx_mask = plan.rx;
        Ok(())
    }

    pub fn rate(&self) -> u8 {
        RATES[self.rate_index]
    }

    // OpenBSD iwm_phy_ctxt_cmd_data, iwm_mac_ctxt_cmd_common and
    // iwm_add_sta_cmd. PHY/MAC/binding/station ID 0, HT20, one stream.
    pub fn phy(&self) -> [u8; 36] {
        let mut b = [0; 36];
        b[4] = 1;
        // OpenBSD if_iwmreg.h IWM_PHY_BAND_24=1 and IWM_PHY_BAND_5=0.
        b[16] = u8::from(self.band == Band::Low);
        b[17] = self.channel as u8; // width and control position stay zero (20 MHz)
        put(&mut b, 20, u32::from(self.tx_mask));
        put(
            &mut b,
            24,
            (u32::from(self.rx_mask) << 1) | (1 << 10) | (1 << 12),
        );
        b
    }
    pub fn mac(&self, local: [u8; 6]) -> [u8; 148] {
        let mut b = [0; 148];
        b[4] = 1;
        b[8] = 5; // managed station
        b[16..22].copy_from_slice(&local);
        b[24..30].copy_from_slice(&self.bssid);
        let ofdm = (self.basic >> 4) as u8;
        if self.band == Band::Low {
            b[32] = ack_mask((self.basic & 15) as u8, 0x0f); // CCK
            b[36] = ack_mask(ofdm, 0x15);
            b[44] = (self.caps & 0x20) as u8;
        } else {
            b[36] = ofdm | 0x15; // OFDM ACK fallbacks 6, 12, 24 Mb/s
        }
        b[48] = if self.caps & 0x400 != 0 { 16 } else { 0 };
        b[52] = 0x44; // group traffic and beacons while unassociated
        for (fifo, aifs) in [7, 3, 2, 2].into_iter().enumerate() {
            let off = 60 + 8 * fifo;
            b[off..off + 6].copy_from_slice(&[15, 0, 255, 3, aifs, 1 << fifo]);
        }
        b
    }
    pub fn name(&self) -> &[u8] {
        &self.ssid
    }

    pub fn enable_wpa(&mut self, ssid: &[u8]) -> Result<()> {
        if self.ssid != ssid {
            return Err("access point name mismatch");
        }
        if self.caps & 16 == 0 || !wpa::compatible(&self.rsne) {
            return Err("need WPA2-PSK/CCMP");
        }
        if self.interval == 0 || self.dtim.is_none() {
            return Err("missing beacon timing");
        }
        self.secured = true;
        Ok(())
    }

    // if_iwmreg.h iwm_mac_data_sta, if_iwm.c iwm_mac_ctxt_cmd_fill_sta.
    // Anchor the next DTIM to the same received beacon in both clock domains.
    pub fn associated_mac(&self, local: [u8; 6], aid: u16) -> Result<[u8; 148]> {
        let (count, period) = self.dtim.ok_or("missing TIM")?;
        let bi = u32::from(self.interval);
        let dtim = bi * u32::from(period);
        if !self.secured || dtim == 0 || !(1..=2007).contains(&aid) {
            return Err("invalid associated MAC");
        }
        let delay = u64::from(bi) * u64::from(count) * 1024;
        let mut b = self.mac(local);
        b[4] = 2; // MODIFY
        b[52] = 4;
        put(&mut b, 100, 1);
        put(&mut b, 104, self.gp2.wrapping_add(delay as u32));
        b[108..116].copy_from_slice(&self.tsf.wrapping_add(delay).to_le_bytes());
        for (i, value) in [
            bi,
            u32::MAX / bi,
            dtim,
            u32::MAX / dtim,
            10,
            u32::from(aid),
            self.gp2,
        ]
        .into_iter()
        .enumerate()
        {
            put(&mut b, 116 + i * 4, value);
        }
        Ok(b)
    }

    pub fn station(&self) -> [u8; 48] {
        let mut b = [0; 48];
        b[2..4].fill(255);
        b[8..14].copy_from_slice(&self.bssid);
        put(&mut b, 24, 0x3c000000); // mask width/MIMO, use 20 MHz SISO
        put(&mut b, 40, 1 << QUEUE);
        b
    }

    pub fn request(&self, local: [u8; 6], step: Step) -> Vec<u8> {
        let mut f = Vec::with_capacity(128);
        f.extend([if step == Step::Auth { 0xb0 } else { 0 }, 0, 0, 0]);
        f.extend(self.bssid);
        f.extend(local);
        f.extend(self.bssid);
        f.extend([0, 0]); // firmware supplies sequence control
        if step == Step::Auth {
            f.extend([0, 0, 1, 0, 0, 0]); // Open System, transaction 1, status 0
            return f;
        }
        let mask = if self.band == Band::Low { 0x420 } else { 0x400 };
        f.extend((1 | (self.caps & mask) | if self.secured { 16 } else { 0 }).to_le_bytes());
        f.extend(10u16.to_le_bytes()); // listen interval in beacons
        f.extend([0, self.ssid.len() as u8]);
        f.extend(&self.ssid);
        for (i, rates) in self.rates.chunks(8).enumerate() {
            f.extend([if i == 0 { 1 } else { 50 }, rates.len() as u8]);
            f.extend(rates);
        }
        if self.secured {
            f.extend(wpa::RSNE);
        }
        if self.ht {
            // HT20, static SM power save, MCS 0..7, no SGI or aggregation requests.
            let mut ht = [0; 26];
            ht[3] = 0xff;
            ht[15] = 1; // TX MCS set defined, same as RX
            f.extend([45, 26]);
            f.extend(ht);
            // WMM information element, station, no U-APSD.
            f.extend([221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0]);
        }
        f
    }

    // OpenBSD iwm_tx, iwm_update_sched, iwm_tx_cmd v6. Split TB0 at
    // 16 bytes so the firmware can write back the scratch word. API 36
    // advertises DW_BC_TABLE. The scheduler includes CRC and delimiter.
    pub fn tx(&self, local: [u8; 6], step: Step, addr: u32) -> Result<Tx> {
        let frame = self.request(local, step);
        self.descriptor(
            &frame,
            step.slot(),
            if step == Step::Auth { 2 } else { 3 },
            addr,
        )
    }

    pub fn key_tx(&self, local: [u8; 6], slot: u8, body: &[u8], addr: u32) -> Result<Tx> {
        if !self.secured || !matches!(slot, 2 | 3) || body.len() > 164 {
            return Err("EAPOL TX bounds");
        }
        let mut frame = Zeroizing::new(Vec::with_capacity(32 + body.len()));
        frame.extend([8, 1, 0, 0]); // plain non-QoS ToDS
        frame.extend(self.bssid);
        frame.extend(local);
        frame.extend(self.bssid);
        frame.extend([0, 0]);
        frame.extend(wpa::LLC);
        frame.extend(body);
        self.descriptor(&frame, slot, 0, addr)
    }

    pub(super) fn descriptor(&self, frame: &[u8], slot: u8, timeout: u8, addr: u32) -> Result<Tx> {
        if self.tx_mask == 0 {
            return Err("station TX not authorized");
        }
        addr.checked_add(59 + frame.len() as u32)
            .ok_or("TX beyond DMA32")?;
        let mut cmd = vec![0; SLOT_BYTES].into_boxed_slice();
        cmd[..4].copy_from_slice(&[0x1c, 0, slot, QUEUE]);
        cmd[4..6].copy_from_slice(&(frame.len() as u16).to_le_bytes());
        put(&mut cmd, 8, 0x3008); // ACK, BT disable, firmware sequence

        // IWM_RATE_MCS_ANT_POS selects a single chain for legacy SISO.
        let antenna = self.tx_mask & self.tx_mask.wrapping_neg();
        let flags = (u32::from(antenna) << 14) | if self.rate_index < 4 { 1 << 9 } else { 0 };
        put(&mut cmd, 16, flags | u32::from(PLCP[self.rate_index]));
        put(&mut cmd, 44, u32::MAX);
        put(&mut cmd, 48, addr + 12);
        cmd[53..57].copy_from_slice(&[3, 3, 8, timeout]);
        cmd.get_mut(60..60 + frame.len())
            .ok_or("management frame length")?
            .copy_from_slice(frame);
        let mut tfd = [0; 128];
        tfd[3] = 3;
        for (i, (off, len)) in [(0, 16), (16, 68), (84, frame.len() - 24)]
            .into_iter()
            .enumerate()
        {
            let pos = 4 + 6 * i;
            put(&mut tfd, pos, addr + off);
            tfd[pos + 4..pos + 6].copy_from_slice(&((len as u16) << 4).to_le_bytes());
        }
        Ok(Tx {
            cmd,
            tfd,
            count: ((frame.len() + 8).div_ceil(4) as u16).to_le_bytes(),
        })
    }
}

impl Drop for Tx {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.cmd[..]);
    }
}
pub const SLOT_BYTES: usize = 2048;
pub struct Tx {
    pub cmd: Box<[u8]>,
    pub tfd: [u8; 128],
    pub count: [u8; 2],
}

// iwm_binding_cmd_v1 (no CDB capability) and iwm_protect_session.
pub fn binding() -> [u8; 24] {
    let mut b = [0; 24];
    b[4] = 1;
    b[12..20].fill(255);
    b
}
// Linux mvm/time-event.c iwl_mvm_protect_session: immediate GP2 start,
// host START and END notifications. No TSF dependency or absolute end.
pub fn session() -> [u8; 36] {
    let mut b = [0; 36];
    b[4] = 1;
    b[16] = 50;
    b[24] = 1;
    put(&mut b, 28, 2000); // bounded aggressive association event, TU
    b[32] = 1;
    b[34..36].copy_from_slice(&0x803u16.to_le_bytes());
    b
}

// Decode the actual submitted bytes. Only association setup commands are
// eligible for diagnostics. Never dump station addresses or frame bodies.
pub fn log_setup(id: u16, slot: u8, data: &[u8], log: &mut dyn FnMut(&str)) {
    log(&format!(
        "wifi: setup group={:#04x} id={:#04x} Q0 slot={slot} payload={} B",
        id >> 8,
        id & 255,
        data.len()
    ));
    if id == 0x29 && data.len() == 36 {
        let field = |off| word(data, off).unwrap();
        log(&format!(
            "wifi: TE ADD mac_ctx={} action={} type={} apply_gp2={} max_delay={} TU depends_on={}",
            field(0),
            field(4),
            field(8),
            field(12),
            field(16),
            field(20)
        ));
        log(&format!(
            "wifi: TE interval={} TU duration={} TU repeat={} max_frags={} policy={:#06x}",
            field(24),
            field(28),
            data[32],
            data[33],
            u16::from_le_bytes([data[34], data[35]])
        ));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Auth,
    Assoc,
}
impl Step {
    pub fn slot(self) -> u8 {
        if self == Self::Auth {
            0
        } else {
            1
        }
    }
    pub fn label(self) -> &'static str {
        if self == Self::Auth {
            "auth"
        } else {
            "assoc"
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub aid: u16,
}

impl Response {
    pub fn validate(self, step: Step) -> Result<()> {
        if self.status != 0 {
            return Err("nonzero management response status");
        }
        if step == Step::Assoc && !(1..=2007).contains(&self.aid) {
            return Err("invalid AID");
        }
        Ok(())
    }
}

pub struct Exchange {
    step: Step,
    local: [u8; 6],
    peer: [u8; 6],
    pub(super) channel: u16,
    band: Band,
    pub tx: Option<u8>,
    pub response: Option<Response>,
}
impl Exchange {
    pub fn new(step: Step, local: [u8; 6], ap: &Beacon) -> Self {
        Self {
            step,
            local,
            peer: ap.bssid,
            channel: ap.channel,
            band: ap.band,
            tx: None,
            response: None,
        }
    }
    pub fn completion(&mut self, slot: u8, data: &[u8]) -> Result<()> {
        if slot != self.step.slot() || self.tx.is_some() {
            return Ok(());
        }
        // iwm_tx_resp v3, one status entry, then the scheduler SSN.
        if data.len() < 44 || data[0] != 1 {
            return Err("invalid TX response");
        }
        self.tx = Some(data[36]);
        Ok(())
    }
    pub fn reply(&mut self, data: &[u8], channel: u16) {
        if channel != self.channel || self.response.is_some() {
            return;
        }
        let Some(f) = mpdu(data) else { return };
        if f.len() < 30
            || f[4..10] != self.local
            || f[10..16] != self.peer
            || f[16..22] != self.peer
        {
            return;
        }
        self.response = match self.step {
            Step::Auth if f[0] == 0xb0 && f[24..28] == [0, 0, 2, 0] => Some(Response {
                status: half(f, 28).unwrap(),
                aid: 0,
            }),
            Step::Assoc if f[0] == 0x10 => {
                let status = half(f, 26).unwrap();
                if status == 0 {
                    let Some((supported, basic)) = parse_rates(&f[30..], |_, _| Some(())) else {
                        return;
                    };
                    if self.band == Band::High && (basic & 15 != 0 || supported & !15 == 0) {
                        return;
                    }
                }
                Some(Response {
                    status,
                    aid: half(f, 28).unwrap() & 0x3fff,
                })
            }
            _ => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap40() -> Beacon {
        let mut frame = alloc::vec![0; 36];
        frame[34] = 0x21; // ESS, short preamble (must be ignored on 5 GHz)
        frame.extend([1, 2, 0x8c, 18]);
        Advertisement {
            frame: &frame,
            bssid: [2; 6],
            ssid: b"x",
            channel: 40,
        }
        .eligible(-50)
        .unwrap()
    }

    #[test]
    fn channel_40_siso_uses_authorized_chains_and_legacy_ofdm() {
        let mut ap = ap40();
        let mut plan = ChannelPlan::fixture();
        plan.tx = 2;
        plan.rx = 1;
        ap.authorize(&plan).unwrap();
        assert_eq!(ap.band, Band::High);
        let phy = ap.phy();
        assert_eq!(&phy[16..20], &[0, 40, 0, 0]);
        assert_eq!(word(&phy, 20), Ok(2));
        assert_eq!(word(&phy, 24), Ok(0x1402));
        let mac = ap.mac([4; 6]);
        assert_eq!((mac[32], mac[36], mac[44]), (0, 0x15, 0));
        let tx = ap.tx([4; 6], Step::Assoc, 0x10000).unwrap();
        assert_eq!(word(&tx.cmd, 16), Ok(0x800d));
        let frame = ap.request([4; 6], Step::Assoc);
        assert_eq!(frame[24] & 0x20, 0);
        assert_eq!(&frame[31..], &[1, 8, 0x8c, 18, 24, 36, 48, 72, 96, 108]);
    }

    #[test]
    fn high_band_assoc_rejects_basic_cck_even_after_an_ofdm_beacon() {
        let ap = ap40();
        let local = [4; 6];
        let mut exchange = Exchange::new(Step::Assoc, local, &ap);
        let mut data = alloc::vec![0; 4 + 30];
        data[0] = 34;
        data[4] = 0x10;
        data[8..14].copy_from_slice(&local);
        data[14..20].copy_from_slice(&ap.bssid);
        data[20..26].copy_from_slice(&ap.bssid);
        data[32] = 1;
        data.extend([1, 2, 0x82, 0x8c, 3, 0, 0, 0]);
        exchange.reply(&data, 40);
        assert!(exchange.response.is_none());
        data[36] = 18;
        exchange.reply(&data, 40);
        assert_eq!(exchange.response, Some(Response { status: 0, aid: 1 }));
    }

    #[test]
    fn beacon_alone_and_failed_reauthorization_cannot_transmit() {
        let mut ap = ap40();
        let mut plan = ChannelPlan::fixture();
        assert!(ap.tx([4; 6], Step::Auth, 0x10000).is_err());
        ap.authorize(&plan).unwrap();
        assert!(ap.tx([4; 6], Step::Auth, 0x10000).is_ok());
        plan.rx = 0;
        assert!(ap.authorize(&plan).is_err());
        assert!(ap.tx([4; 6], Step::Auth, 0x10000).is_err());
    }
}
