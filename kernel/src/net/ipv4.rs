//! IPv4 stack with the PCI client's DHCP lease options and DNS reply parser.
use alloc::vec::Vec;

#[path = "ipv4_wire.rs"]
mod wire;
pub use wire::*;

pub const DHCP_DISCOVER: u8 = 1;
pub const DHCP_OFFER: u8 = 2;
pub const DHCP_REQUEST: u8 = 3;
pub const DHCP_ACK: u8 = 5;
pub const DHCP_NAK: u8 = 6;

pub const DNS_PORT: u16 = 53;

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
