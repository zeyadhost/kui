//! Ethernet II frame codec, ARP (RFC 826) codec, and ARP cache table.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const ETHERTYPE_ARP: u16 = 0x0806;

pub const BROADCAST_MAC: [u8; 6] = [0xFF; 6];
pub const ETH_HEADER_LEN: usize = 14;

pub const ARP_HTYPE_ETHERNET: u16 = 1;
pub const ARP_PTYPE_IPV4: u16 = 0x0800;
pub const ARP_OP_REQUEST: u16 = 1;
pub const ARP_OP_REPLY: u16 = 2;
pub const ARP_PACKET_LEN: usize = 28;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EthHeader {
    pub dst: [u8; 6],
    pub src: [u8; 6],
    pub ethertype: u16,
}

/// Parses an Ethernet II header and returns `(header, payload)`.
pub fn parse_eth(frame: &[u8]) -> Option<(EthHeader, &[u8])> {
    if frame.len() < ETH_HEADER_LEN {
        return None;
    }
    let mut dst = [0u8; 6];
    let mut src = [0u8; 6];
    dst.copy_from_slice(&frame[0..6]);
    src.copy_from_slice(&frame[6..12]);
    let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
    Some((
        EthHeader {
            dst,
            src,
            ethertype,
        },
        &frame[ETH_HEADER_LEN..],
    ))
}

/// Builds a complete Ethernet II frame with the given destination MAC, source MAC,
/// EtherType, and payload.
pub fn build_eth(dst: [u8; 6], src: [u8; 6], ethertype: u16, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(ETH_HEADER_LEN + payload.len());
    frame.extend_from_slice(&dst);
    frame.extend_from_slice(&src);
    frame.extend_from_slice(&ethertype.to_be_bytes());
    frame.extend_from_slice(payload);
    frame
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArpPacket {
    pub oper: u16,
    pub sha: [u8; 6],
    pub spa: [u8; 4],
    pub tha: [u8; 6],
    pub tpa: [u8; 4],
}

/// Parses an Ethernet/IPv4 ARP packet.
pub fn parse_arp(data: &[u8]) -> Option<ArpPacket> {
    if data.len() < ARP_PACKET_LEN {
        return None;
    }
    let htype = u16::from_be_bytes([data[0], data[1]]);
    let ptype = u16::from_be_bytes([data[2], data[3]]);
    let hlen = data[4];
    let plen = data[5];
    if htype != ARP_HTYPE_ETHERNET || ptype != ARP_PTYPE_IPV4 || hlen != 6 || plen != 4 {
        return None;
    }
    let oper = u16::from_be_bytes([data[6], data[7]]);
    let mut sha = [0u8; 6];
    let mut spa = [0u8; 4];
    let mut tha = [0u8; 6];
    let mut tpa = [0u8; 4];
    sha.copy_from_slice(&data[8..14]);
    spa.copy_from_slice(&data[14..18]);
    tha.copy_from_slice(&data[18..24]);
    tpa.copy_from_slice(&data[24..28]);
    Some(ArpPacket {
        oper,
        sha,
        spa,
        tha,
        tpa,
    })
}

/// Serializes an Ethernet/IPv4 ARP payload (28 bytes).
pub fn build_arp(pkt: &ArpPacket) -> Vec<u8> {
    let mut out = Vec::with_capacity(ARP_PACKET_LEN);
    out.extend_from_slice(&ARP_HTYPE_ETHERNET.to_be_bytes());
    out.extend_from_slice(&ARP_PTYPE_IPV4.to_be_bytes());
    out.push(6);
    out.push(4);
    out.extend_from_slice(&pkt.oper.to_be_bytes());
    out.extend_from_slice(&pkt.sha);
    out.extend_from_slice(&pkt.spa);
    out.extend_from_slice(&pkt.tha);
    out.extend_from_slice(&pkt.tpa);
    out
}

/// Builds a broadcast Ethernet II frame carrying an ARP Request for `target_ip`.
pub fn build_arp_request(src_mac: [u8; 6], src_ip: [u8; 4], target_ip: [u8; 4]) -> Vec<u8> {
    let arp = build_arp(&ArpPacket {
        oper: ARP_OP_REQUEST,
        sha: src_mac,
        spa: src_ip,
        tha: [0u8; 6],
        tpa: target_ip,
    });
    build_eth(BROADCAST_MAC, src_mac, ETHERTYPE_ARP, &arp)
}

/// Builds a unicast Ethernet II frame carrying an ARP Reply.
pub fn build_arp_reply(
    src_mac: [u8; 6],
    src_ip: [u8; 4],
    dst_mac: [u8; 6],
    dst_ip: [u8; 4],
) -> Vec<u8> {
    let arp = build_arp(&ArpPacket {
        oper: ARP_OP_REPLY,
        sha: src_mac,
        spa: src_ip,
        tha: dst_mac,
        tpa: dst_ip,
    });
    build_eth(dst_mac, src_mac, ETHERTYPE_ARP, &arp)
}

/// In-memory IPv4 -> MAC ARP table cache.
pub struct ArpTable {
    entries: BTreeMap<[u8; 4], [u8; 6]>,
}

impl ArpTable {
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, ip: [u8; 4], mac: [u8; 6]) {
        if ip == [0, 0, 0, 0] || mac == [0u8; 6] || (mac[0] & 1) != 0 {
            return;
        }
        self.entries.insert(ip, mac);
    }

    pub fn lookup(&self, ip: [u8; 4]) -> Option<[u8; 6]> {
        self.entries.get(&ip).copied()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}
