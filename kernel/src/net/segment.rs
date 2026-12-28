//! TCP packet codec shared by the PCI and Xenon network stacks.
//! Callers choose whether a SYN advertises an MSS.
use super::ipv4::{transport_checksum, IP_PROTO_TCP};
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpHeader {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub data_offset: u8,
    pub flags: u8,
    pub window: u16,
    pub checksum: u16,
}

/// Parses a TCP segment and returns `(header, payload)`.
pub fn parse_tcp(data: &[u8]) -> Option<(TcpHeader, &[u8])> {
    if data.len() < 20 {
        return None;
    }
    let src_port = u16::from_be_bytes([data[0], data[1]]);
    let dst_port = u16::from_be_bytes([data[2], data[3]]);
    let seq = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let ack = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
    let data_offset = data[12] >> 4;
    let header_len = (data_offset as usize) * 4;
    if header_len < 20 || header_len > data.len() {
        return None;
    }
    let flags = data[13];
    let window = u16::from_be_bytes([data[14], data[15]]);
    let checksum = u16::from_be_bytes([data[16], data[17]]);

    Some((
        TcpHeader {
            src_port,
            dst_port,
            seq,
            ack,
            data_offset,
            flags,
            window,
            checksum,
        },
        &data[header_len..],
    ))
}

/// Builds a TCP segment with a complete IPv4 pseudo-header checksum.
#[allow(clippy::too_many_arguments)]
pub fn build_segment(
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
    mss: Option<u16>,
    payload: &[u8],
) -> Vec<u8> {
    let header_len = if mss.is_some() { 24usize } else { 20usize };
    let data_offset_words = (header_len / 4) as u8;

    let mut seg = Vec::with_capacity(header_len + payload.len());
    seg.extend_from_slice(&src_port.to_be_bytes());
    seg.extend_from_slice(&dst_port.to_be_bytes());
    seg.extend_from_slice(&seq.to_be_bytes());
    seg.extend_from_slice(&ack.to_be_bytes());
    seg.push(data_offset_words << 4);
    seg.push(flags);
    seg.extend_from_slice(&window.to_be_bytes());
    seg.extend_from_slice(&0u16.to_be_bytes()); // checksum placeholder
    seg.extend_from_slice(&0u16.to_be_bytes()); // urgent pointer

    if let Some(mss) = mss {
        seg.extend_from_slice(&[2, 4]);
        seg.extend_from_slice(&mss.to_be_bytes());
    }

    seg.extend_from_slice(payload);

    let csum = transport_checksum(src_ip, dst_ip, IP_PROTO_TCP, &seg);
    let csum_bytes = csum.to_be_bytes();
    seg[16] = csum_bytes[0];
    seg[17] = csum_bytes[1];
    seg
}
