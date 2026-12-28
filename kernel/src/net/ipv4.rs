//! IPv4, Internet Checksum (RFC 1071), ICMP Echo, UDP, DHCPv4, and DNS client codecs.

use alloc::vec::Vec;

pub const IP_PROTO_ICMP: u8 = 1;
pub const IP_PROTO_TCP: u8 = 6;
pub const IP_PROTO_UDP: u8 = 17;

pub const ICMP_ECHO_REPLY: u8 = 0;
pub const ICMP_ECHO_REQUEST: u8 = 8;

pub const DHCP_SERVER_PORT: u16 = 67;
pub const DHCP_CLIENT_PORT: u16 = 68;
pub const DHCP_MAGIC_COOKIE: [u8; 4] = [0x63, 0x82, 0x53, 0x63];

pub const DHCP_DISCOVER: u8 = 1;
pub const DHCP_OFFER: u8 = 2;
pub const DHCP_REQUEST: u8 = 3;
pub const DHCP_ACK: u8 = 5;
pub const DHCP_NAK: u8 = 6;

pub const DNS_PORT: u16 = 53;

/// Accumulates big-endian 16-bit one's complement words into a running sum.
pub fn checksum_partial(mut sum: u32, data: &[u8]) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for chunk in &mut chunks {
        sum = sum.wrapping_add(u16::from_be_bytes([chunk[0], chunk[1]]) as u32);
    }
    if let Some(&rem) = chunks.remainder().first() {
        sum = sum.wrapping_add((rem as u32) << 8);
    }
    sum
}

/// Folds carries and returns the one's complement Internet checksum.
pub fn checksum_finish(mut sum: u32) -> u16 {
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Computes the standard RFC 1071 Internet checksum over `data`.
pub fn checksum(data: &[u8]) -> u16 {
    checksum_finish(checksum_partial(0, data))
}

/// Computes the IPv4 pseudo-header checksum accumulator for UDP or TCP.
pub fn pseudo_header_sum(src_ip: [u8; 4], dst_ip: [u8; 4], protocol: u8, length: u16) -> u32 {
    let mut sum = 0u32;
    sum = sum.wrapping_add(u16::from_be_bytes([src_ip[0], src_ip[1]]) as u32);
    sum = sum.wrapping_add(u16::from_be_bytes([src_ip[2], src_ip[3]]) as u32);
    sum = sum.wrapping_add(u16::from_be_bytes([dst_ip[0], dst_ip[1]]) as u32);
    sum = sum.wrapping_add(u16::from_be_bytes([dst_ip[2], dst_ip[3]]) as u32);
    sum = sum.wrapping_add(protocol as u32);
    sum = sum.wrapping_add(length as u32);
    sum
}

/// A complete transport checksum, including the IPv4 pseudo-header.
/// When the segment already contains its checksum, zero means valid.
pub fn transport_checksum(src: [u8; 4], dst: [u8; 4], protocol: u8, segment: &[u8]) -> u16 {
    let sum = pseudo_header_sum(src, dst, protocol, segment.len() as u16);
    checksum_finish(checksum_partial(sum, segment))
}

pub fn is_same_subnet(a: [u8; 4], b: [u8; 4], mask: [u8; 4]) -> bool {
    (u32::from_be_bytes(a) ^ u32::from_be_bytes(b)) & u32::from_be_bytes(mask) == 0
}

// ---------------------------------------------------------------------------
// IPv4
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Header {
    pub ihl: u8,
    pub total_len: u16,
    pub id: u16,
    pub ttl: u8,
    pub protocol: u8,
    pub src: [u8; 4],
    pub dst: [u8; 4],
}

/// Parses an IPv4 packet and returns `(header, payload)` with any trailing Ethernet padding stripped.
pub fn parse_ipv4(data: &[u8]) -> Option<(Ipv4Header, &[u8])> {
    if data.len() < 20 {
        return None;
    }
    let version = data[0] >> 4;
    let ihl = data[0] & 0x0F;
    let header_len = (ihl as usize) * 4;
    if version != 4 || header_len < 20 || data.len() < header_len {
        return None;
    }
    let total_len = u16::from_be_bytes([data[2], data[3]]) as usize;
    if total_len < header_len || total_len > data.len() {
        return None;
    }
    let id = u16::from_be_bytes([data[4], data[5]]);
    let ttl = data[8];
    let protocol = data[9];
    let src = [data[12], data[13], data[14], data[15]];
    let dst = [data[16], data[17], data[18], data[19]];
    Some((
        Ipv4Header {
            ihl,
            total_len: total_len as u16,
            id,
            ttl,
            protocol,
            src,
            dst,
        },
        &data[header_len..total_len],
    ))
}

/// Builds an IPv4 packet with a valid 20-byte header and computed header checksum.
pub fn build_ipv4(
    src: [u8; 4],
    dst: [u8; 4],
    protocol: u8,
    id: u16,
    payload: &[u8],
) -> Vec<u8> {
    build_ipv4_packet(src, dst, protocol, id, true, payload)
}

/// DHCP broadcasts on Xenon clear DF, regular traffic sets it.
pub fn build_ipv4_packet(
    src: [u8; 4],
    dst: [u8; 4],
    protocol: u8,
    id: u16,
    dont_fragment: bool,
    payload: &[u8],
) -> Vec<u8> {
    let total_len = (20 + payload.len()) as u16;
    let mut pkt = Vec::with_capacity(total_len as usize);
    pkt.push(0x45); // Version 4, IHL 5 (20 bytes)
    pkt.push(0x00); // DSCP / ECN
    pkt.extend_from_slice(&total_len.to_be_bytes());
    pkt.extend_from_slice(&id.to_be_bytes());
    pkt.extend_from_slice(&(if dont_fragment { 0x4000u16 } else { 0 }).to_be_bytes());
    pkt.push(64); // TTL
    pkt.push(protocol);
    pkt.extend_from_slice(&0u16.to_be_bytes()); // Checksum placeholder
    pkt.extend_from_slice(&src);
    pkt.extend_from_slice(&dst);

    let csum = checksum(&pkt[0..20]);
    let csum_bytes = csum.to_be_bytes();
    pkt[10] = csum_bytes[0];
    pkt[11] = csum_bytes[1];

    pkt.extend_from_slice(payload);
    pkt
}

// ---------------------------------------------------------------------------
// ICMP Echo
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct IcmpEcho<'a> {
    pub icmp_type: u8,
    pub code: u8,
    pub id: u16,
    pub seq: u16,
    pub payload: &'a [u8],
}

/// Parses an ICMP Echo Request or Echo Reply packet.
pub fn parse_icmp(data: &[u8]) -> Option<IcmpEcho<'_>> {
    if data.len() < 8 {
        return None;
    }
    let icmp_type = data[0];
    let code = data[1];
    let id = u16::from_be_bytes([data[4], data[5]]);
    let seq = u16::from_be_bytes([data[6], data[7]]);
    Some(IcmpEcho {
        icmp_type,
        code,
        id,
        seq,
        payload: &data[8..],
    })
}

/// Builds an ICMP Echo Request (`ICMP_ECHO_REQUEST`) or Reply (`ICMP_ECHO_REPLY`) with checksum.
pub fn build_icmp_echo(icmp_type: u8, id: u16, seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(8 + payload.len());
    pkt.push(icmp_type);
    pkt.push(0); // code
    pkt.extend_from_slice(&0u16.to_be_bytes()); // checksum placeholder
    pkt.extend_from_slice(&id.to_be_bytes());
    pkt.extend_from_slice(&seq.to_be_bytes());
    pkt.extend_from_slice(payload);

    let csum = checksum(&pkt);
    let csum_bytes = csum.to_be_bytes();
    pkt[2] = csum_bytes[0];
    pkt[3] = csum_bytes[1];
    pkt
}

// ---------------------------------------------------------------------------
// UDP
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UdpHeader {
    pub src_port: u16,
    pub dst_port: u16,
    pub length: u16,
    pub checksum: u16,
}

/// Parses a UDP datagram and returns `(header, payload)`.
pub fn parse_udp(data: &[u8]) -> Option<(UdpHeader, &[u8])> {
    if data.len() < 8 {
        return None;
    }
    let src_port = u16::from_be_bytes([data[0], data[1]]);
    let dst_port = u16::from_be_bytes([data[2], data[3]]);
    let length = u16::from_be_bytes([data[4], data[5]]);
    let csum = u16::from_be_bytes([data[6], data[7]]);
    if (length as usize) < 8 || (length as usize) > data.len() {
        return None;
    }
    Some((
        UdpHeader {
            src_port,
            dst_port,
            length,
            checksum: csum,
        },
        &data[8..length as usize],
    ))
}

/// Builds a UDP datagram with full IPv4 pseudo-header checksum.
pub fn build_udp(
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> Vec<u8> {
    let length = (8 + payload.len()) as u16;
    let mut pkt = Vec::with_capacity(length as usize);
    pkt.extend_from_slice(&src_port.to_be_bytes());
    pkt.extend_from_slice(&dst_port.to_be_bytes());
    pkt.extend_from_slice(&length.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes()); // checksum placeholder
    pkt.extend_from_slice(payload);

    let mut csum = transport_checksum(src_ip, dst_ip, IP_PROTO_UDP, &pkt);
    if csum == 0 {
        csum = 0xFFFF;
    }
    let csum_bytes = csum.to_be_bytes();
    pkt[6] = csum_bytes[0];
    pkt[7] = csum_bytes[1];
    pkt
}

// ---------------------------------------------------------------------------
// DHCPv4 Client (RFC 2131)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct DhcpMessage {
    pub xid: u32,
    pub msg_type: u8,
    pub yiaddr: [u8; 4],
    pub server_id: [u8; 4],
    pub lease_seconds: Option<u32>,
    // Distinguish DHCP option 1 from the legacy wired /24 fallback.
    pub subnet_supplied: bool,
    pub subnet_mask: [u8; 4],
    pub router: [u8; 4],
    pub dns: [u8; 4],
}

/// BOOTREQUEST through the magic cookie. The client supplies its lease
/// address and flags, then appends its own option list.
pub fn build_dhcp_base(mac: [u8; 6], xid: u32, ciaddr: [u8; 4], broadcast: bool) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(300);
    pkt.push(1); // op = BOOTREQUEST
    pkt.push(1); // htype = Ethernet
    pkt.push(6); // hlen = 6
    pkt.push(0); // hops
    pkt.extend_from_slice(&xid.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes()); // secs
    pkt.extend_from_slice(&(if broadcast { 0x8000u16 } else { 0 }).to_be_bytes());
    pkt.extend_from_slice(&ciaddr);
    pkt.extend_from_slice(&[0u8; 12]); // yiaddr, siaddr, giaddr
    pkt.extend_from_slice(&mac);
    pkt.extend_from_slice(&[0u8; 10]); // chaddr padding
    pkt.extend_from_slice(&[0u8; 192]); // sname + file
    pkt.extend_from_slice(&DHCP_MAGIC_COOKIE);
    pkt
}

/// Builds a DHCPv4 DISCOVER payload (UDP 68 -> 67).
pub fn build_dhcp_discover(mac: [u8; 6], xid: u32) -> Vec<u8> {
    let mut pkt = build_dhcp_base(mac, xid, [0; 4], true);
    // Option 53: DHCP Message Type = DISCOVER
    pkt.extend_from_slice(&[53, 1, DHCP_DISCOVER]);
    // Option 55: Parameter Request List = Subnet(1), Router(3), DNS(6)
    pkt.extend_from_slice(&[55, 3, 1, 3, 6]);
    // Option 255: End
    pkt.push(255);
    while pkt.len() < 300 {
        pkt.push(0);
    }
    pkt
}

/// Builds a DHCPv4 REQUEST payload accepting `requested_ip` from `server_id`.
pub fn build_dhcp_request(
    mac: [u8; 6],
    xid: u32,
    requested_ip: [u8; 4],
    server_id: [u8; 4],
) -> Vec<u8> {
    let mut pkt = build_dhcp_base(mac, xid, [0; 4], true);
    // Option 53: DHCP Message Type = REQUEST
    pkt.extend_from_slice(&[53, 1, DHCP_REQUEST]);
    // Option 50: Requested IP Address
    pkt.extend_from_slice(&[50, 4]);
    pkt.extend_from_slice(&requested_ip);
    // Option 54: Server Identifier
    if server_id != [0, 0, 0, 0] {
        pkt.extend_from_slice(&[54, 4]);
        pkt.extend_from_slice(&server_id);
    }
    // Option 55: Parameter Request List = Subnet(1), Router(3), DNS(6)
    pkt.extend_from_slice(&[55, 3, 1, 3, 6]);
    // Option 255: End
    pkt.push(255);
    while pkt.len() < 300 {
        pkt.push(0);
    }
    pkt
}

/// Iterate over complete BOOTP options. Both clients consume the valid
/// prefix on truncation but enforce their own option lengths and defaults.
pub fn dhcp_options(mut bytes: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    core::iter::from_fn(move || loop {
        let (&code, rest) = bytes.split_first()?;
        match code {
            0 => bytes = rest,
            255 => return None,
            _ => {
                let (&len, data) = rest.split_first()?;
                let value = data.get(..usize::from(len))?;
                bytes = &data[value.len()..];
                return Some((code, value));
            }
        }
    })
}

/// Parses a DHCPv4 BOOTREPLY message and extracts options 53, 1, 3, 6, 51 and 54.
pub fn parse_dhcp(data: &[u8]) -> Option<DhcpMessage> {
    if data.len() < 240 || data[0] != 2 {
        return None;
    }
    if data[236..240] != DHCP_MAGIC_COOKIE {
        return None;
    }
    let xid = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let yiaddr = [data[16], data[17], data[18], data[19]];
    let mut server_id = [data[20], data[21], data[22], data[23]];
    let mut lease_seconds = None;
    let mut msg_type = 0u8;
    let mut subnet_mask = [255, 255, 255, 0];
    let mut subnet_supplied = false;
    let mut router = [0, 0, 0, 0];
    let mut dns = [0, 0, 0, 0];

    for (opt, val) in dhcp_options(&data[240..]) {
        let len = val.len();
        match opt {
            51 if len == 4 => lease_seconds = Some(u32::from_be_bytes(val.try_into().ok()?)),
            53 if len >= 1 => msg_type = val[0],
            1 if len == 4 => {
                subnet_mask.copy_from_slice(val);
                subnet_supplied = true;
            }
            3 if len >= 4 => router.copy_from_slice(&val[0..4]),
            6 if len >= 4 => dns.copy_from_slice(&val[0..4]),
            54 if len >= 4 => server_id.copy_from_slice(&val[0..4]),
            _ => {}
        }
    }

    if msg_type == 0 {
        return None;
    }

    Some(DhcpMessage {
        xid,
        msg_type,
        yiaddr,
        server_id,
        lease_seconds,
        subnet_supplied,
        subnet_mask,
        router,
        dns,
    })
}

// ---------------------------------------------------------------------------
// Minimal DNS Client (RFC 1035, A-record query + compression-aware parser)
// ---------------------------------------------------------------------------

/// Builds a standard recursive DNS A-record query packet.
pub fn build_dns_query(tx_id: u16, host: &str) -> Option<Vec<u8>> {
    let trimmed = host.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }

    let mut pkt = Vec::with_capacity(18 + trimmed.len());
    pkt.extend_from_slice(&tx_id.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // Standard query, RD=1
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT = 0
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT = 0
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT = 0

    for label in trimmed.split('.') {
        let bytes = label.as_bytes();
        if bytes.is_empty() || bytes.len() > 63 {
            return None;
        }
        pkt.push(bytes.len() as u8);
        pkt.extend_from_slice(bytes);
    }
    pkt.push(0); // Root label terminator

    pkt.extend_from_slice(&1u16.to_be_bytes()); // QTYPE = A (1)
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS = IN (1)
    Some(pkt)
}

fn skip_dns_name(data: &[u8], mut offset: usize) -> Option<usize> {
    let mut steps = 0usize;
    while offset < data.len() {
        steps += 1;
        if steps > 128 {
            return None;
        }
        let len = data[offset];
        if len == 0 {
            return Some(offset + 1);
        }
        if (len & 0xC0) == 0xC0 {
            // Compression pointer occupies 2 bytes and terminates the name in-place
            if offset + 2 > data.len() {
                return None;
            }
            return Some(offset + 2);
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        offset = offset.checked_add(1 + len as usize)?;
    }
    None
}

/// Parses a DNS response and returns the first IPv4 A-record address matching `expected_tx_id`.
pub fn parse_dns_response(data: &[u8], expected_tx_id: u16) -> Option<[u8; 4]> {
    if data.len() < 12 {
        return None;
    }
    let tx_id = u16::from_be_bytes([data[0], data[1]]);
    if tx_id != expected_tx_id {
        return None;
    }
    let flags = u16::from_be_bytes([data[2], data[3]]);
    let is_response = (flags & 0x8000) != 0;
    let rcode = flags & 0x000F;
    if !is_response || rcode != 0 {
        return None;
    }

    let qdcount = u16::from_be_bytes([data[4], data[5]]) as usize;
    let ancount = u16::from_be_bytes([data[6], data[7]]) as usize;

    let mut offset = 12usize;
    for _ in 0..qdcount {
        offset = skip_dns_name(data, offset)?;
        if offset + 4 > data.len() {
            return None;
        }
        offset += 4; // QTYPE + QCLASS
    }

    for _ in 0..ancount {
        offset = skip_dns_name(data, offset)?;
        if offset + 10 > data.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([data[offset], data[offset + 1]]);
        let rclass = u16::from_be_bytes([data[offset + 2], data[offset + 3]]);
        let rdlength = u16::from_be_bytes([data[offset + 8], data[offset + 9]]) as usize;
        offset += 10;
        if offset + rdlength > data.len() {
            return None;
        }
        if rtype == 1 && rclass == 1 && rdlength == 4 {
            return Some([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]);
        }
        offset += rdlength;
    }

    None
}
