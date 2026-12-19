// SPDX-License-Identifier: MIT
//! One associated station, bounded protected frames and desktop Ethernet handoff.
//! CCMP runs in the 8260. The host owns PN allocation and RX replay checks.
use super::{
    association::{checked_frame, Beacon, Tx},
    firmware::{word, Result},
    ipv4::{self, DhcpMessage, DHCP_ACK, DHCP_NAK, DHCP_OFFER, IP_PROTO_UDP},
    wpa::DataKeys,
};
use alloc::{collections::VecDeque, vec::Vec};
use zeroize::Zeroizing;

const LLC_IP: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 8, 0];
const BROADCAST: [u8; 4] = [255; 4];

// Linux v6.12 fw/api/sta.h iwl_mvm_add_sta_key_cmd_v1 and mvm/sta.c
// iwl_mvm_send_sta_key. Station 0, independent firmware key slots 0 and 1.
// The v1 sequence field has a two-byte hole after the first two PN bytes.
pub fn install(keys: &DataKeys, group: bool) -> Zeroizing<[u8; 64]> {
    let mut b = Zeroizing::new([0u8; 64]);
    b[1] = u8::from(group);
    b[2] = 2 | 8; // CCM, key mapping
    if group {
        b[3] = 0x40 | keys.id;
        b[4..20].copy_from_slice(&*keys.group);
        let pn = keys.rsc.to_le_bytes();
        b[36..38].copy_from_slice(&pn[..2]);
        b[40..44].copy_from_slice(&pn[2..6]);
    } else {
        b[4..20].copy_from_slice(&*keys.pair);
    }
    b
}

// OpenBSD if_iwmreg.h iwm_mcast_filter_cmd. Allow broadcast replies on
// this BSS. Only the matching DHCP transaction can enter the receive slot.
pub fn multicast(ap: &Beacon) -> [u8; 12] {
    let mut cmd = [0; 12];
    cmd[0] = 1;
    cmd[3] = 1;
    cmd[4..10].copy_from_slice(&ap.bssid);
    cmd
}

const MAX_PN: u64 = (1 << 48) - 1;

fn next_pn(previous: u64) -> Result<u64> {
    if previous >= MAX_PN {
        return Err("CCMP PN exhausted");
    }
    Ok(previous + 1)
}

#[test]
fn reject_packet_number_wrap_before_encoding() {
    assert_eq!(next_pn(MAX_PN - 1), Ok(MAX_PN));
    assert_eq!(next_pn(MAX_PN), Err("CCMP PN exhausted"));
}

// RFC 2131 section 4.1. Randomize the first retransmission around four
// seconds with bits from the random XID. One retry per phase, and only
// after a confirmed TX with no reply. Never retry a NAK or transport error.
pub fn acquire(
    xid: u32,
    mut exchange: impl FnMut(u8, &'static str, u8, u64) -> Result<Option<u8>>,
) -> Result<()> {
    let mut slot = 4;
    for (stage, expected, timeout, noise) in [
        (
            "DHCP DISCOVER",
            DHCP_OFFER,
            "DHCP OFFER timeout",
            xid as u16,
        ),
        (
            "DHCP REQUEST",
            DHCP_ACK,
            "DHCP ACK timeout",
            (xid >> 16) as u16,
        ),
    ] {
        let wait = 3_000_000 + u64::from(noise) * 2_000_000 / 65535;
        for attempt in 1..=2 {
            let response = exchange(slot, stage, attempt, wait)?;
            slot += 1;
            match response {
                Some(kind) if kind == expected => break,
                Some(DHCP_NAK) => return Err("DHCP NAK"),
                Some(_) => return Err("unexpected DHCP message"),
                None if attempt == 2 => return Err(timeout),
                None => {}
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct DhcpRx {
    pub frames: u32,
    pub missing_phy: u32,
    pub decrypt: u32,
    pub integrity: u32,
    pub replay: u32,
    pub ip_drop: u32,
    pub udp_drop: u32,
    pub dhcp_drop: u32,
    pub eapol: u32,
    pub verified: u32,
    pub pairwise: u32,
    pub qos: u32,
    pub amsdu: u32,
    pub bad_iv: u32,
    pub replay_pairwise: u32,
    pub arp: u32,
    pub ipv6: u32,
    pub other_udp: u32,
    pub other_ip: u32,
    pub last_fc: u16,
    pub last_key_id: Option<u8>,
    pub ipv4: u32,
    pub replies: u32,
}

pub struct Probe {
    ap: [u8; 6],
    local: [u8; 6],
    channel: u16,
    xid: u32,
    group_id: u8,
    // Non-QoS and QoS priority zero share counter zero.
    pn: [[u64; 16]; 2],
    slot: u8,
    tx_pn: u64,
    tx_limit: u64,
    online: bool,
    pub incoming: VecDeque<Vec<u8>>,
    offer: Option<DhcpMessage>,
    pub rx: DhcpRx,
    pub discover_secs: u16,
    pub request_unicast: bool,
    pub status: Option<u8>,
    pub reply: Option<DhcpMessage>,
}

impl Probe {
    pub fn new(ap: &Beacon, local: [u8; 6], xid: u32, keys: &DataKeys) -> Self {
        Self {
            ap: ap.bssid,
            local,
            channel: ap.channel,
            xid,
            group_id: keys.id,
            pn: [[0; 16], [keys.rsc; 16]],
            slot: 3,
            tx_pn: 0,
            tx_limit: 251,
            online: false,
            incoming: VecDeque::new(),
            offer: None,
            rx: DhcpRx::default(),
            discover_secs: 0,
            request_unicast: false,
            status: None,
            reply: None,
        }
    }

    // OpenBSD if_iwm.c iwm_tx and Linux fw/api/tx.h iwl_tx_cmd. Q5 TID 8
    // (non-QoS) to the AP. Even broadcast IP uses the pairwise key to the AP.
    // Each transmission, including retries, consumes a fresh slot and PN.
    pub fn transmit(&mut self, ap: &Beacon, keys: &DataKeys, slot: u8, addr: u32) -> Result<Tx> {
        if !(4..=7).contains(&slot)
            || self.online
            || Some(slot) != self.slot.checked_add(1)
            || ap.bssid != self.ap
            || (slot != 4 && !matches!(self.status, Some(1 | 2)))
        {
            return Err("invalid CCMP TX order");
        }
        if let Some(reply) = self.reply {
            if reply.msg_type != DHCP_OFFER || self.offer.is_some() {
                return Err("CCMP probe finished");
            }
            self.offer = Some(reply);
        }
        let mut dhcp = match self.offer {
            None => ipv4::build_dhcp_discover(self.local, self.xid),
            Some(offer) => {
                ipv4::build_dhcp_request(self.local, self.xid, offer.yiaddr, offer.server_id)
            }
        };
        // REQUEST uses the same secs as the DISCOVER that elicited the offer.
        dhcp[8..10].copy_from_slice(&self.discover_secs.to_be_bytes());
        // RFC 2131 §4.1. We can receive unicast before installing an IP.
        // Keep the proven broadcast first attempt. If it goes unanswered,
        // request a pairwise reply on the existing retry, then retain the
        // winning flags for REQUEST. The requests still go to broadcast.
        if self.offer.is_none() {
            self.request_unicast = self.tx_pn != 0;
        }
        if self.request_unicast {
            dhcp[10..12].fill(0);
        }
        self.rx = DhcpRx::default();
        let udp = ipv4::build_udp([0; 4], BROADCAST, 68, 67, &dhcp);
        let ip = ipv4::build_ipv4([0; 4], BROADCAST, IP_PROTO_UDP, slot.into(), &udp);
        self.protect(ap, keys, slot, addr, &[255; 6], &[8, 0], &ip)
    }

    #[cfg(test)]
    pub fn online(&self) -> bool {
        self.online
    }

    pub fn start_link(&mut self, pairing: bool) -> Result<DhcpMessage> {
        let lease = self
            .reply
            .filter(|r| r.msg_type == DHCP_ACK)
            .ok_or("missing DHCP ACK")?;
        if self.offer.is_none() || !matches!(self.status, Some(1 | 2)) || self.online {
            return Err("invalid link transition");
        }
        // Keep the one-shot HEAD and log modes on their original slot budget.
        if pairing {
            self.tx_limit = 4096;
        }
        self.online = true;
        Ok(lease)
    }

    pub fn start_desktop(&mut self) -> Result<DhcpMessage> {
        let lease = self.reply.ok_or("missing DHCP ACK")?;
        if !lease.subnet_supplied {
            return Err("DHCP ACK missing explicit subnet mask (option 1)");
        }
        let mask = u32::from_be_bytes(lease.subnet_mask);
        if mask == 0
            || mask.leading_ones() != mask.count_ones()
            || !unicast(lease.router)
            || !unicast(lease.dns)
            || lease.lease_seconds.unwrap_or(0) == 0
        {
            return Err("DHCP ACK missing lease duration, subnet, gateway or DNS");
        }
        self.start_link(false)?;
        self.tx_limit = MAX_PN;
        Ok(lease)
    }

    pub fn next_slot(&self) -> Result<u8> {
        if !self.online || !matches!(self.status, Some(1 | 2)) || self.tx_pn >= self.tx_limit {
            return Err("CCMP packet budget or incomplete TX");
        }
        Ok(self.slot.wrapping_add(1))
    }

    pub fn ethernet(
        &mut self,
        ap: &Beacon,
        keys: &DataKeys,
        addr: u32,
        bytes: &[u8],
    ) -> Result<Tx> {
        let slot = self.next_slot()?;
        if ap.bssid != self.ap
            || !(14..=1514).contains(&bytes.len())
            || bytes[6..12] != self.local
            || !matches!(&bytes[12..14], [8, 0] | [8, 6])
        {
            return Err("invalid Ethernet frame");
        }
        self.protect(
            ap,
            keys,
            slot,
            addr,
            &bytes[..6],
            &bytes[12..14],
            &bytes[14..],
        )
    }

    fn protect(
        &mut self,
        ap: &Beacon,
        keys: &DataKeys,
        slot: u8,
        addr: u32,
        dst: &[u8],
        kind: &[u8],
        ip: &[u8],
    ) -> Result<Tx> {
        let mut frame = Vec::with_capacity(40 + ip.len());
        frame.extend([8, 0x41, 0, 0]); // protected ToDS data
        frame.extend(self.ap);
        frame.extend(self.local);
        frame.extend(dst);
        frame.extend([0, 0]);
        // A synchronous TX completion releases one ring slot. Its index
        // wraps every 256 frames, but the CCMP PN must never repeat under
        // this TK. Desktop mode uses all 48 bits and stops before wrap.
        let pn = next_pn(self.tx_pn)?;
        let [lo, hi, b2, b3, b4, b5, _, _] = pn.to_le_bytes();
        frame.extend([lo, hi, 0, 0x20, b2, b3, b4, b5]);
        frame.extend(&LLC_IP[..6]);
        frame.extend(kind);
        frame.extend(ip);
        let mut tx = ap.descriptor(&frame, slot, 0, addr)?;
        tx.cmd[21] = 2;
        tx.cmd[24..40].copy_from_slice(&*keys.pair);
        // SCD includes the eight-byte MIC supplied by the device.
        tx.count = (u16::from_le_bytes(tx.count) + 2).to_le_bytes();
        self.tx_pn = pn;
        self.slot = slot;
        self.status = None;
        self.reply = None;
        Ok(tx)
    }

    pub fn completion(&mut self, slot: u8, data: &[u8]) -> Result<()> {
        if slot == self.slot && self.status.is_none() {
            if data.len() < 44 || data[0] != 1 {
                return Err("invalid CCMP TX status");
            }
            self.status = Some(data[36]);
        }
        Ok(())
    }

    // Management frames have no CCMP payload on this WPA2 path. Only a
    // disassociation or deauthentication from this BSS ends the link.
    pub fn disconnect_reason(&self, data: &[u8], channel: u16) -> Option<(&'static str, u16)> {
        let f = checked_frame(data)?;
        if self.channel == channel
            && f.len() >= 26
            && matches!(f[0], 0xa0 | 0xc0)
            && f[1] & 0xc7 == 0
            && f[22] & 15 == 0
            && (f[4..10] == self.local || f[4..10] == [255; 6])
            && f[10..16] == self.ap
            && f[16..22] == self.ap
        {
            Some((
                if f[0] == 0xc0 { "deauth" } else { "disassoc" },
                u16::from_le_bytes([f[24], f[25]]),
            ))
        } else {
            None
        }
    }

    pub fn receive(&mut self, data: &[u8], channel: u16) {
        if self.online {
            if self.channel != channel || self.incoming.len() >= 16 {
                return;
            }
            if let Some((mac, llc)) = self.open(data) {
                if !(8..=1508 + 8).contains(&llc.len())
                    || llc[..6] != LLC_IP[..6]
                    || !matches!(&llc[6..8], [8, 0] | [8, 6])
                {
                    return;
                }
                // The receiver may retain an 8-byte MIC. Strip only trailing
                // padding beyond the IPv4 or Ethernet/IPv4 ARP packet.
                let size = if llc[7] == 6 {
                    28
                } else if llc.len() >= 28 {
                    usize::from(u16::from_be_bytes([llc[10], llc[11]]))
                } else {
                    return;
                };
                if size > 1500 || size + 8 > llc.len() {
                    return;
                }
                let mut frame = Vec::with_capacity(size + 14);
                frame.extend(mac);
                frame.extend(&llc[6..8 + size]);
                self.incoming.push_back(frame);
            }
            return;
        }
        if self.channel != channel || self.slot < 4 || self.reply.is_some() {
            return;
        }
        self.rx.frames = self.rx.frames.saturating_add(1);
        if checked_frame(data)
            .and_then(|f| super::wpa::key_body(f, &self.ap, &self.local))
            .is_some()
        {
            self.rx.eapol = self.rx.eapol.saturating_add(1);
        }
        if let Some((mac, llc)) = self.open(data) {
            if mac[..6] == self.local {
                self.rx.pairwise = self.rx.pairwise.saturating_add(1);
            }
            self.rx.verified = self.rx.verified.saturating_add(1);
            if let Some(payload) = llc.strip_prefix(&LLC_IP) {
                self.rx.ipv4 = self.rx.ipv4.saturating_add(1);
                self.reply = self.parse_reply(payload);
            } else if llc.starts_with(&LLC_IP[..6]) {
                match llc.get(6..8) {
                    Some([8, 6]) => self.rx.arp = self.rx.arp.saturating_add(1),
                    Some([0x86, 0xdd]) => self.rx.ipv6 = self.rx.ipv6.saturating_add(1),
                    _ => {}
                }
            }
        }
    }

    // OpenBSD if_iwmreg.h IWM_RX_MPDU_RES_STATUS_* and iwm_ccmp_decap.
    // Require hardware decryption and integrity verification. IV stays in
    // the RX frame. IPv4 total length excludes any trailing MIC or padding.
    fn open<'a>(&mut self, data: &'a [u8]) -> Option<([u8; 12], &'a [u8])> {
        let f = checked_frame(data)?;
        let status = word(data, 4 + f.len()).ok()?;
        if f.len() < 32 || f[1] & !0x38 != 0x42 || f[10..16] != self.ap || f[22] & 15 != 0 {
            return None;
        }
        let group = f[4..10] == [255; 6];
        if !group && f[4..10] != self.local {
            return None;
        }
        // Count only protected frames from this BSS addressed to us or broadcast.
        // Never inspect the MSDU of a failed MIC or replay for diagnostics.
        self.rx.last_fc = u16::from_le_bytes([f[0], f[1]]);
        self.rx.last_key_id = None;
        let (off, tid) = match f[0] {
            8 => (24, 0),
            0x88 => {
                self.rx.qos = self.rx.qos.saturating_add(1);
                if f[24] & 0x80 != 0 {
                    self.rx.amsdu = self.rx.amsdu.saturating_add(1);
                    return None;
                }
                (26, usize::from(f[24] & 15))
            }
            _ => return None,
        };
        if status & 0xf00 != 0xa00 {
            self.rx.decrypt = self.rx.decrypt.saturating_add(1);
            return None;
        }
        if status & 0x40 == 0 {
            self.rx.integrity = self.rx.integrity.saturating_add(1);
            return None;
        }
        let iv = f.get(off..off + 8)?;
        self.rx.last_key_id = Some(iv[3] >> 6);
        let id = if group { self.group_id } else { 0 };
        if iv[2] != 0 || iv[3] != (0x20 | id << 6) {
            self.rx.bad_iv = self.rx.bad_iv.saturating_add(1);
            return None;
        }
        let pn = u64::from_le_bytes([iv[0], iv[1], iv[4], iv[5], iv[6], iv[7], 0, 0]);
        let last = &mut self.pn[usize::from(group)][tid];
        if pn <= *last {
            self.rx.replay = self.rx.replay.saturating_add(1);
            if !group {
                self.rx.replay_pairwise = self.rx.replay_pairwise.saturating_add(1);
            }
            return None;
        }
        *last = pn;
        let mut mac = [0; 12];
        mac[..6].copy_from_slice(&f[4..10]);
        mac[6..].copy_from_slice(&f[16..22]);
        Some((mac, &f[off + 8..]))
    }

    fn parse_reply(&mut self, ip: &[u8]) -> Option<DhcpMessage> {
        let Some((h, udp)) = ipv4::parse_ipv4(ip) else {
            self.rx.ip_drop = self.rx.ip_drop.saturating_add(1);
            return None;
        };
        if h.protocol != IP_PROTO_UDP {
            self.rx.other_ip = self.rx.other_ip.saturating_add(1);
            return None;
        }
        if ip[6] & 0xbf != 0 || ip[7] != 0 || ipv4::checksum(&ip[..usize::from(h.ihl) * 4]) != 0 {
            self.rx.ip_drop = self.rx.ip_drop.saturating_add(1);
            return None;
        }
        let Some((u, b)) = ipv4::parse_udp(udp) else {
            self.rx.udp_drop = self.rx.udp_drop.saturating_add(1);
            return None;
        };
        if (u.src_port, u.dst_port) != (67, 68) {
            self.rx.other_udp = self.rx.other_udp.saturating_add(1);
            return None;
        }
        self.rx.replies = self.rx.replies.saturating_add(1);
        let sum = ipv4::pseudo_header_sum(h.src, h.dst, h.protocol, u.length);
        if usize::from(u.length) != udp.len()
            || (u.checksum != 0 && ipv4::checksum_finish(ipv4::checksum_partial(sum, udp)) != 0)
        {
            self.rx.udp_drop = self.rx.udp_drop.saturating_add(1);
            return None;
        }
        let parsed = self.match_dhcp(h.dst, b);
        if parsed.is_none() {
            self.rx.dhcp_drop = self.rx.dhcp_drop.saturating_add(1);
        }
        parsed
    }

    fn match_dhcp(&self, dst: [u8; 4], b: &[u8]) -> Option<DhcpMessage> {
        let msg = ipv4::parse_dhcp(b)?;
        if b[1..3] != [1, 6]
            || b[28..34] != self.local
            || msg.xid != self.xid
            || !valid_options(&b[240..])
            || !unicast(msg.server_id)
        {
            return None;
        }
        if msg.msg_type != DHCP_NAK
            && (!unicast(msg.yiaddr) || (dst != BROADCAST && dst != msg.yiaddr))
        {
            return None;
        }
        match self.offer {
            None if msg.msg_type == DHCP_OFFER => Some(msg),
            Some(o)
                if msg.server_id == o.server_id
                    && (msg.msg_type == DHCP_NAK
                        || (msg.msg_type == DHCP_ACK && msg.yiaddr == o.yiaddr)) =>
            {
                Some(msg)
            }
            _ => None,
        }
    }
}

pub const LEASE_EXPIRED: &str = "DHCP lease expired";
pub const NO_DURATION: &str = "DHCP ACK missing lease duration";

pub fn lease_remaining_us(lease: &DhcpMessage, elapsed_us: u64) -> Result<u64> {
    match lease.lease_seconds {
        None | Some(0) => Err(NO_DURATION),
        Some(u32::MAX) => Ok(u64::MAX),
        Some(seconds) => (u64::from(seconds) * 1_000_000)
            .checked_sub(elapsed_us)
            .filter(|&left| left != 0)
            .ok_or(LEASE_EXPIRED),
    }
}

fn unicast(ip: [u8; 4]) -> bool {
    matches!(ip[0],1..=126|128..=223)
}

// RFC 2131 §4.4.1. Require an explicit server identifier, never siaddr
// (the next boot server), and reject truncated or duplicate selectors.
fn valid_options(mut b: &[u8]) -> bool {
    let mut kind = false;
    let mut server = false;
    let mut duration = false;
    let mut subnet = false;
    while let Some((&code, rest)) = b.split_first() {
        b = rest;
        match code {
            0 => continue,
            255 => return kind && server,
            _ => {}
        }
        let Some((&len, rest)) = b.split_first() else {
            return false;
        };
        let Some(tail) = rest.get(usize::from(len)..) else {
            return false;
        };
        match code {
            53 if !kind && len == 1 => kind = true,
            54 if !server && len == 4 => server = true,
            51 if !duration && len == 4 => duration = true,
            1 if !subnet && len == 4 => subnet = true,
            1 | 51 | 53 | 54 => return false,
            _ => {}
        }
        b = tail;
    }
    false
}
