//! Original clean-room IPv4 network stack for freestanding targets (MIT).
//! Pure, deterministic and non-blocking: callers pass received Ethernet II
//! frames into `on_ethernet`, call `tick(now_ms)` and transmit frames returned
//! in `tx` buffers. Time is supplied explicitly so host tests run without clocks.
use alloc::{collections::VecDeque, string::String, vec::Vec};

// These freestanding codecs also serve the PCI stack. The platform owns
// polling, timers and queue policy, never the byte layout of a packet.
#[path = "../../net/eth.rs"]
mod eth;
#[path = "../../net/ipv4_wire.rs"]
mod ipv4;
#[path = "../../net/segment.rs"]
mod segment;

pub use eth::{
    BROADCAST_MAC as MAC_BROADCAST, ETHERTYPE_ARP as ETHER_ARP, ETHERTYPE_IPV4 as ETHER_IPV4,
};
use ipv4::{IP_PROTO_ICMP as IP_ICMP, IP_PROTO_TCP as IP_TCP, IP_PROTO_UDP as IP_UDP};

pub type Ipv4 = [u8; 4];
pub type Mac = [u8; 6];

pub const IPV4_BROADCAST: Ipv4 = [255, 255, 255, 255];
pub const ETHER_EAPOL: u16 = 0x888e;

const MAX_ARP_ENTRIES: usize = 16;
const MAX_ARP_WAITERS: usize = 32;
const MAX_UDP_SOCKS: usize = 8;
const MAX_DNS_QUERIES: usize = 4;
const TCP_SLOTS: usize = 4;
const TCP_MSS: usize = 1400;
const MAX_IN_FLIGHT: u32 = 16 * 1024;
const MAX_TCP_RX: usize = 64 * 1024;

pub fn ipv4_str(a: Ipv4) -> String {
    alloc::format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3])
}

pub fn parse_ipv4(s: &str) -> Option<Ipv4> {
    let mut out = [0u8; 4];
    let mut parts = s.trim().split('.');
    for b in out.iter_mut() {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let v: u32 = p.parse().ok()?;
        if v > 255 {
            return None;
        }
        *b = v as u8;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn seq_lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

fn seq_gt(a: u32, b: u32) -> bool {
    seq_lt(b, a)
}

fn seq_le(a: u32, b: u32) -> bool {
    !seq_gt(a, b)
}

fn be32_ip(a: Ipv4) -> u32 {
    u32::from_be_bytes(a)
}

fn is_broadcast_ip(ip: Ipv4, ours: Ipv4, mask: Ipv4) -> bool {
    if ip == IPV4_BROADCAST || ip == [0, 0, 0, 0] {
        return true;
    }
    if mask != [0; 4] {
        let bcast = be32_ip(ours) | !be32_ip(mask);
        if be32_ip(ip) == bcast {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy)]
struct ArpEntry {
    ip: Ipv4,
    mac: Mac,
    updated_ms: u64,
    resolved: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DhcpState {
    Off,
    Selecting,
    Requesting,
    Bound,
}

#[derive(Clone, Copy)]
struct UdpSock {
    used: bool,
    local_port: u16,
}

impl Default for UdpSock {
    fn default() -> Self {
        Self { used: false, local_port: 0 }
    }
}

struct DnsQuery {
    token: u32,
    id: u16,
    name: String,
    attempts: u8,
    next_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcpState {
    Closed,
    SynSent,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    LastAck,
}

struct TcpOutSeg {
    seq: u32,
    syn: bool,
    fin: bool,
    data: Vec<u8>,
    last_sent_ms: u64,
    retries: u8,
}

impl TcpOutSeg {
    fn seq_len(&self) -> u32 {
        self.data.len() as u32 + u32::from(self.syn) + u32::from(self.fin)
    }
}

struct TcpConn {
    state: TcpState,
    local_port: u16,
    remote_ip: Ipv4,
    remote_port: u16,
    snd_una: u32,
    snd_nxt: u32,
    rcv_nxt: u32,
    snd_wnd: u32,
    rtt_est_ms: u64,
    rto_ms: u64,
    unacked: VecDeque<TcpOutSeg>,
    app_tx: VecDeque<u8>,
    app_rx: VecDeque<u8>,
    fin_queued: bool,
    fin_sent: bool,
    peer_fin: bool,
    close_wait_since: u64,
    failure_notified: bool,
    dup_acks: u8,
}

impl Default for TcpConn {
    fn default() -> Self {
        Self {
            state: TcpState::Closed,
            local_port: 0,
            remote_ip: [0; 4],
            remote_port: 0,
            snd_una: 0,
            snd_nxt: 0,
            rcv_nxt: 0,
            snd_wnd: 4096,
            rtt_est_ms: 300,
            rto_ms: 800,
            unacked: VecDeque::new(),
            app_tx: VecDeque::new(),
            app_rx: VecDeque::new(),
            fin_queued: false,
            fin_sent: false,
            peer_fin: false,
            close_wait_since: 0,
            failure_notified: false,
            dup_acks: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetEvent {
    DhcpBound,
    DhcpFailed(&'static str),
    PingReply { from: Ipv4, rtt_ms: u64 },
    PingFailed,
    DnsResolved { token: u32, result: Result<Ipv4, &'static str> },
    TcpConnected(usize),
    TcpEof(usize),
    TcpClosed(usize),
    TcpFailed(usize, &'static str),
}

pub struct NetworkStack {
    pub mac: Mac,
    pub ip: Ipv4,
    pub netmask: Ipv4,
    pub gateway: Ipv4,
    pub dns: Ipv4,
    ip_id: u16,
    tcp_port_next: u16,
    arp: [Option<ArpEntry>; MAX_ARP_ENTRIES],
    arp_waiters: Vec<(Ipv4, Vec<u8>, u64)>,
    dhcp_state: DhcpState,
    dhcp_xid: u32,
    offer_ip: Ipv4,
    offer_mask: Ipv4,
    offer_router: Ipv4,
    offer_dns: Ipv4,
    offer_server: Ipv4,
    lease_ms: u64,
    t1_ms: u64,
    t2_ms: u64,
    dhcp_next_ms: u64,
    dhcp_attempts: u8,
    dhcp_bound_once: bool,
    ping_active: bool,
    ping_target: Ipv4,
    ping_seq: u16,
    ping_ident: u16,
    ping_sent_ms: u64,
    ping_deadline_ms: u64,
    udp_socks: [UdpSock; MAX_UDP_SOCKS],
    udp_rx: Vec<VecDeque<(Ipv4, u16, Vec<u8>)>>,
    dns_port: u16,
    dns_sock: Option<usize>,
    dns_queries: Vec<DnsQuery>,
    tcp: Vec<TcpConn>,
    tcp_isn_counter: u32,
    events: Vec<NetEvent>,
}

impl NetworkStack {
    pub fn new(mac: Mac, seed: u32) -> Self {
        Self {
            mac,
            ip: [0; 4],
            netmask: [0; 4],
            gateway: [0; 4],
            dns: [0; 4],
            ip_id: (seed as u16).max(1),
            tcp_port_next: 49152u16.wrapping_add((seed & 0x1fff) as u16),
            arp: [None; MAX_ARP_ENTRIES],
            arp_waiters: Vec::new(),
            dhcp_state: DhcpState::Off,
            dhcp_xid: seed ^ 0xa5a5_5a5a,
            offer_ip: [0; 4],
            offer_mask: [0; 4],
            offer_router: [0; 4],
            offer_dns: [0; 4],
            offer_server: [0; 4],
            lease_ms: 0,
            t1_ms: 0,
            t2_ms: 0,
            dhcp_next_ms: 0,
            dhcp_attempts: 0,
            dhcp_bound_once: false,
            ping_active: false,
            ping_target: [0; 4],
            ping_seq: 0,
            ping_ident: (seed >> 16) as u16 | 1,
            ping_sent_ms: 0,
            ping_deadline_ms: 0,
            udp_socks: [UdpSock::default(); MAX_UDP_SOCKS],
            udp_rx: (0..MAX_UDP_SOCKS).map(|_| VecDeque::new()).collect(),
            dns_port: 0,
            dns_sock: None,
            dns_queries: Vec::new(),
            tcp: (0..TCP_SLOTS).map(|_| TcpConn::default()).collect(),
            tcp_isn_counter: seed | 0x1000_0001,
            events: Vec::new(),
        }
    }

    pub fn drain_events(&mut self) -> Vec<NetEvent> {
        core::mem::take(&mut self.events)
    }

    pub fn has_outstanding_net_work(&self) -> bool {
        if !matches!(self.dhcp_state, DhcpState::Off) && !self.lease_bound() {
            return true;
        }
        if self.ping_active || !self.arp_waiters.is_empty() {
            return true;
        }
        self.tcp.iter().any(|c| {
            matches!(
                c.state,
                TcpState::SynSent
                    | TcpState::Established
                    | TcpState::FinWait1
                    | TcpState::FinWait2
                    | TcpState::CloseWait
                    | TcpState::LastAck
            )
        })
    }

    pub fn lease_bound(&self) -> bool {
        self.ip != [0; 4] && matches!(self.dhcp_state, DhcpState::Bound)
    }

    // ------------------------------------------------------------------ ARP

    fn arp_lookup(&self, ip: Ipv4, now_ms: u64) -> Option<Mac> {
        for e in self.arp.iter().flatten() {
            if e.ip == ip && e.resolved && now_ms.saturating_sub(e.updated_ms) < 120_000 {
                return Some(e.mac);
            }
        }
        None
    }

    fn arp_learn(&mut self, ip: Ipv4, mac: Mac, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        if ip == [0; 4] || mac == [0; 6] || mac == MAC_BROADCAST {
            return;
        }
        let mut slot = None;
        for (i, e) in self.arp.iter().enumerate() {
            if e.map(|x| x.ip == ip).unwrap_or(false) {
                slot = Some(i);
                break;
            }
        }
        let idx = match slot {
            Some(i) => i,
            None => {
                if self.arp.iter().all(|e| e.is_some()) {
                    // Replace oldest entry.
                    let mut oldest = 0;
                    for i in 1..MAX_ARP_ENTRIES {
                        if self.arp[i].map(|e| e.updated_ms).unwrap_or(0) < self.arp[oldest].map(|e| e.updated_ms).unwrap_or(0) {
                            oldest = i;
                        }
                    }
                    oldest
                } else {
                    self.arp.iter().position(|e| e.is_none()).unwrap_or(0)
                }
            }
        };
        self.arp[idx] = Some(ArpEntry {
            ip,
            mac,
            updated_ms: now_ms,
            resolved: true,
        });
        // Flush packets queued waiting on ARP for this IP.
        let mut i = 0;
        while i < self.arp_waiters.len() {
            if self.arp_waiters[i].0 == ip {
                let (_, pkt, _) = self.arp_waiters.remove(i);
                tx.push(eth::build_eth(mac, self.mac, ETHER_IPV4, &pkt));
            } else {
                i += 1;
            }
        }
    }

    fn send_arp_request(&mut self, target_ip: Ipv4, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        // Throttle requests for the same unresolved target to one per second.
        let mut throttle_slot = None;
        for (i, e) in self.arp.iter().enumerate() {
            if e.map(|x| x.ip == target_ip && !x.resolved).unwrap_or(false) {
                throttle_slot = Some(i);
                break;
            }
        }
        if let Some(i) = throttle_slot {
            if let Some(e) = &mut self.arp[i] {
                if now_ms.saturating_sub(e.updated_ms) < 1000 {
                    return;
                }
                e.updated_ms = now_ms;
            }
        } else {
            let free = self.arp.iter().position(|e| e.is_none()).unwrap_or(0);
            self.arp[free] = Some(ArpEntry {
                ip: target_ip,
                mac: [0; 6],
                updated_ms: now_ms,
                resolved: false,
            });
        }

        tx.push(eth::build_arp_request(self.mac, self.ip, target_ip));
    }

    fn on_arp(&mut self, bytes: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let Some(arp) = eth::parse_arp(bytes) else { return };
        self.arp_learn(arp.spa, arp.sha, now_ms, tx);
        if arp.oper == eth::ARP_OP_REQUEST && self.ip != [0; 4] && arp.tpa == self.ip {
            tx.push(eth::build_arp_reply(self.mac, self.ip, arp.sha, arp.spa));
        }
    }

    // -------------------------------------------------------------- Framing

    fn send_ipv4(&mut self, dst_ip: Ipv4, proto: u8, payload: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) -> bool {
        if self.ip == [0; 4] {
            return false;
        }
        let pkt = ipv4::build_ipv4(self.ip, dst_ip, proto, self.ip_id, payload);
        self.ip_id = self.ip_id.wrapping_add(1);
        if is_broadcast_ip(dst_ip, self.ip, self.netmask) {
            tx.push(eth::build_eth(MAC_BROADCAST, self.mac, ETHER_IPV4, &pkt));
            return true;
        }
        let next_hop = if ipv4::is_same_subnet(dst_ip, self.ip, self.netmask) || self.gateway == [0; 4] {
            dst_ip
        } else {
            self.gateway
        };
        if let Some(mac) = self.arp_lookup(next_hop, now_ms) {
            tx.push(eth::build_eth(mac, self.mac, ETHER_IPV4, &pkt));
            true
        } else {
            if self.arp_waiters.len() >= MAX_ARP_WAITERS {
                self.arp_waiters.remove(0);
            }
            self.arp_waiters.push((next_hop, pkt, now_ms));
            self.send_arp_request(next_hop, now_ms, tx);
            true
        }
    }

    fn on_ipv4(&mut self, ip: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let Some((hdr, seg)) = ipv4::parse_ipv4(ip) else { return };
        if ipv4::checksum(&ip[..usize::from(hdr.ihl) * 4]) != 0 {
            return;
        }
        let (src_ip, dst_ip) = (hdr.src, hdr.dst);
        // Accept only packets addressed to our IP (or DHCP broadcast offers).
        let for_us = dst_ip == self.ip
            || dst_ip == IPV4_BROADCAST
            || matches!(self.dhcp_state, DhcpState::Selecting | DhcpState::Requesting);
        if !for_us {
            return;
        }
        match hdr.protocol {
            IP_ICMP => self.on_icmp(src_ip, dst_ip, seg, now_ms, tx),
            IP_UDP => self.on_udp(src_ip, dst_ip, seg, now_ms, tx),
            IP_TCP => self.on_tcp(src_ip, dst_ip, seg, now_ms, tx),
            _ => {}
        }
    }

    // ----------------------------------------------------------------- ICMP

    fn start_ping_inner(&mut self, target: Ipv4, now_ms: u64, tx: &mut Vec<Vec<u8>>) -> bool {
        if self.ip == [0; 4] {
            return false;
        }
        self.ping_seq = self.ping_seq.wrapping_add(1);
        let mut body = [0; 24];
        for (i, byte) in body.iter_mut().enumerate() {
            *byte = (i as u8).wrapping_add(self.ping_seq as u8);
        }
        let icmp = ipv4::build_icmp_echo(ipv4::ICMP_ECHO_REQUEST, self.ping_ident, self.ping_seq, &body);

        self.ping_active = true;
        self.ping_target = target;
        self.ping_sent_ms = now_ms;
        self.ping_deadline_ms = now_ms + 3000;
        self.send_ipv4(target, IP_ICMP, &icmp, now_ms, tx)
    }

    pub fn start_ping(&mut self, target: Ipv4, now_ms: u64, tx: &mut Vec<Vec<u8>>) -> bool {
        self.start_ping_inner(target, now_ms, tx)
    }

    fn on_icmp(&mut self, src_ip: Ipv4, dst_ip: Ipv4, seg: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let Some(echo) = ipv4::parse_icmp(seg) else { return };
        if echo.code != 0 {
            return;
        }
        if echo.icmp_type == ipv4::ICMP_ECHO_REQUEST && dst_ip == self.ip {
            let reply = ipv4::build_icmp_echo(ipv4::ICMP_ECHO_REPLY, echo.id, echo.seq, echo.payload);
            self.send_ipv4(src_ip, IP_ICMP, &reply, now_ms, tx);
        }
        if echo.icmp_type == ipv4::ICMP_ECHO_REPLY && self.ping_active
            && echo.id == self.ping_ident && echo.seq == self.ping_seq
        {
            self.ping_active = false;
            let rtt = now_ms.saturating_sub(self.ping_sent_ms);
            self.events.push(NetEvent::PingReply { from: src_ip, rtt_ms: rtt });
        }
    }

    // ------------------------------------------------------------------ UDP

    pub fn udp_open(&mut self, local_port: u16) -> Option<usize> {
        if local_port == 0 {
            return None;
        }
        if self.udp_socks.iter().any(|s| s.used && s.local_port == local_port) {
            return None;
        }
        let idx = self.udp_socks.iter().position(|s| !s.used)?;
        self.udp_socks[idx] = UdpSock { used: true, local_port };
        self.udp_rx[idx].clear();
        Some(idx)
    }

    // Diagnostic/symmetric API also exercised directly by host tests.
    #[allow(dead_code)]
    pub fn udp_close(&mut self, slot: usize) {
        if slot < MAX_UDP_SOCKS {
            self.udp_socks[slot].used = false;
            self.udp_rx[slot].clear();
        }
    }

    pub fn udp_send(&mut self, slot: usize, dst: Ipv4, dst_port: u16, data: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) -> bool {
        if slot >= MAX_UDP_SOCKS || !self.udp_socks[slot].used {
            return false;
        }
        let sport = self.udp_socks[slot].local_port;
        self.send_udp_from(sport, dst, dst_port, data, now_ms, tx)
    }

    fn send_udp_from(&mut self, sport: u16, dst: Ipv4, dport: u16, data: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) -> bool {
        let len = 8 + data.len();
        if len > 8000 {
            return false;
        }
        let u = ipv4::build_udp(self.ip, dst, sport, dport, data);
        self.send_ipv4(dst, IP_UDP, &u, now_ms, tx)
    }

    pub fn udp_recv(&mut self, slot: usize) -> Option<(Ipv4, u16, Vec<u8>)> {
        if slot >= MAX_UDP_SOCKS {
            return None;
        }
        self.udp_rx[slot].pop_front()
    }

    fn on_udp(&mut self, src_ip: Ipv4, dst_ip: Ipv4, seg: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let Some((hdr, payload)) = ipv4::parse_udp(seg) else { return };
        let udp = &seg[..usize::from(hdr.length)];
        if hdr.checksum != 0 && ipv4::transport_checksum(src_ip, dst_ip, IP_UDP, udp) != 0 {
            return;
        }
        let (sport, dport) = (hdr.src_port, hdr.dst_port);
        if dport == ipv4::DHCP_CLIENT_PORT {
            self.on_dhcp_payload(payload, now_ms, tx);
            return;
        }
        for i in 0..MAX_UDP_SOCKS {
            if self.udp_socks[i].used && self.udp_socks[i].local_port == dport {
                if self.udp_rx[i].len() >= 32 {
                    self.udp_rx[i].pop_front();
                }
                self.udp_rx[i].push_back((src_ip, sport, payload.to_vec()));
                return;
            }
        }
    }

    // ----------------------------------------------------------------- DHCP

    pub fn dhcp_start(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        self.ip = [0; 4];
        self.netmask = [0; 4];
        self.gateway = [0; 4];
        self.dns = [0; 4];
        self.dhcp_state = DhcpState::Selecting;
        self.dhcp_attempts = 0;
        self.dhcp_xid = self.dhcp_xid.wrapping_add(0x9e37_79b9).max(1);
        self.dhcp_next_ms = now_ms;
        self.send_dhcp_discover(now_ms, tx);
    }

    fn build_dhcp_packet(&self, msg_type: u8, req_ip: Ipv4, ciaddr: Ipv4) -> Vec<u8> {
        let mut out = ipv4::build_dhcp_base(self.mac, self.dhcp_xid, ciaddr, true);
        out.push(53);
        out.push(1);
        out.push(msg_type);
        if msg_type == 3 {
            // DHCPREQUEST includes requested IP and server identifier.
            out.extend_from_slice(&[50, 4]);
            out.extend_from_slice(&req_ip);
            out.push(54);
            out.push(4);
            out.extend_from_slice(&self.offer_server);
        }
        // Hostname option 12.
        let host = b"kui-xbox";
        out.push(12);
        out.push(host.len() as u8);
        out.extend_from_slice(host);
        // Parameter request list.
        out.extend_from_slice(&[55, 6, 1, 3, 6, 15, 51, 54]);
        out.push(255);
        // Pad to at least 300 bytes per DHCP minimum MTU tradition.
        while out.len() < 300 {
            out.push(0);
        }
        out
    }

    fn send_dhcp_broadcast(&self, payload: &[u8], tx: &mut Vec<Vec<u8>>) {
        let src_ip = payload[12..16].try_into().unwrap(); // ciaddr
        let udp = ipv4::build_udp(
            src_ip, IPV4_BROADCAST, ipv4::DHCP_CLIENT_PORT, ipv4::DHCP_SERVER_PORT, payload,
        );
        let pkt = ipv4::build_ipv4_packet(src_ip, IPV4_BROADCAST, IP_UDP, 0, false, &udp);
        tx.push(eth::build_eth(MAC_BROADCAST, self.mac, ETHER_IPV4, &pkt));
    }

    fn send_dhcp_discover(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let pkt = self.build_dhcp_packet(1, [0; 4], [0; 4]);
        self.send_dhcp_broadcast(&pkt, tx);
        self.dhcp_state = DhcpState::Selecting;
        self.dhcp_next_ms = now_ms + 2000;
    }

    fn send_dhcp_request(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let ciaddr = [0; 4];
        let pkt = self.build_dhcp_packet(3, self.offer_ip, ciaddr);
        self.send_dhcp_broadcast(&pkt, tx);
        self.dhcp_state = DhcpState::Requesting;
        self.dhcp_next_ms = now_ms + 2000;
    }

    fn on_dhcp_payload(&mut self, data: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        if data.len() < 240 || data[0] != 2 {
            return; // BOOTREPLY
        }
        let xid = be32(&data[4..8]);
        if xid != self.dhcp_xid {
            return;
        }
        if data[236..240] != ipv4::DHCP_MAGIC_COOKIE {
            return;
        }
        // Parse options.
        let mut msg_type = 0u8;
        let mut mask = [0u8; 4];
        let mut router = [0u8; 4];
        let mut dns = [0u8; 4];
        let mut server_id = [0u8; 4];
        let mut lease_s: u32 = 3600;
        for (code, val) in ipv4::dhcp_options(&data[240..]) {
            let l = val.len();
            match code {
                1 if l == 4 => mask.copy_from_slice(val),
                3 if l >= 4 => router[..4].copy_from_slice(&val[..4]),
                6 if l >= 4 => dns[..4].copy_from_slice(&val[..4]),
                53 if l == 1 => msg_type = val[0],
                54 if l == 4 => server_id.copy_from_slice(val),
                51 if l == 4 => lease_s = u32::from_be_bytes(val.try_into().unwrap()).max(60),
                _ => {}
            }
        }

        let yiaddr: Ipv4 = data[16..20].try_into().unwrap();
        match (self.dhcp_state, msg_type) {
            (DhcpState::Selecting, 2) => {
                self.offer_ip = yiaddr;
                self.offer_mask = if mask == [0; 4] { [255, 255, 255, 0] } else { mask };
                self.offer_router = if router == [0; 4] { server_id } else { router };
                self.offer_dns = if dns == [0; 4] { self.offer_router } else { dns };
                self.offer_server = server_id;
                self.lease_ms = u64::from(lease_s).saturating_mul(1000);
                self.send_dhcp_request(now_ms, tx);
            }
            (DhcpState::Requesting, 5) => {
                self.ip = yiaddr;
                self.netmask = if mask == [0; 4] { self.offer_mask } else { mask };
                self.gateway = if router == [0; 4] { self.offer_router } else { router };
                self.dns = if dns == [0; 4] { self.offer_dns } else { dns };
                self.dhcp_state = DhcpState::Bound;
                self.dhcp_attempts = 0;
                self.dhcp_bound_once = true;
                // T1 = 0.5 lease, T2 = 0.875 lease.
                self.t1_ms = now_ms + self.lease_ms / 2;
                self.t2_ms = now_ms + (self.lease_ms * 7) / 8;
                self.dhcp_next_ms = self.t1_ms;
                self.arp_waiters.clear();
                self.events.push(NetEvent::DhcpBound);
            }
            (DhcpState::Bound, 5) => {
                self.lease_ms = u64::from(lease_s).saturating_mul(1000).max(60_000);
                self.t1_ms = now_ms + self.lease_ms / 2;
                self.t2_ms = now_ms + (self.lease_ms * 7) / 8;
                self.dhcp_next_ms = self.t1_ms;
                self.dhcp_attempts = 0;
                self.events.push(NetEvent::DhcpBound);
            }
            (DhcpState::Bound, 6) => {
                self.dhcp_start(now_ms, tx);
            }
            (DhcpState::Selecting | DhcpState::Requesting, 6) => {
                self.dhcp_state = DhcpState::Off;
                self.ip = [0; 4];
                self.events.push(NetEvent::DhcpFailed("DHCP NAK received"));
            }
            _ => {}
        }
    }

    fn tick_dhcp(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        match self.dhcp_state {
            DhcpState::Selecting | DhcpState::Requesting => {
                if now_ms >= self.dhcp_next_ms {
                    self.dhcp_attempts += 1;
                    if self.dhcp_attempts > 6 {
                        self.dhcp_state = DhcpState::Off;
                        self.events.push(NetEvent::DhcpFailed("no DHCP offer or acknowledgement"));
                    } else {
                        // Backoff capped at 8 s.
                        let delay = (2000u64 << (self.dhcp_attempts - 1).min(2)).min(8000);
                        if self.dhcp_state == DhcpState::Selecting {
                            let pkt = self.build_dhcp_packet(1, [0; 4], [0; 4]);
                            self.send_dhcp_broadcast(&pkt, tx);
                        } else {
                            let pkt = self.build_dhcp_packet(3, self.offer_ip, [0; 4]);
                            self.send_dhcp_broadcast(&pkt, tx);
                        }
                        self.dhcp_next_ms = now_ms + delay;
                    }
                }
            }
            DhcpState::Bound => {
                if now_ms >= self.dhcp_next_ms {
                    // Renewal uses ciaddr and clears the BOOTP broadcast flag.
                    self.dhcp_xid = self.dhcp_xid.wrapping_add(1);
                    let mut req = ipv4::build_dhcp_base(self.mac, self.dhcp_xid, self.ip, false);
                    req.extend_from_slice(&[53, 1, 3, 50, 4]);
                    req.extend_from_slice(&self.ip);
                    req.push(255);
                    while req.len() < 300 {
                        req.push(0);
                    }
                    self.send_dhcp_broadcast(&req, tx);
                    self.dhcp_next_ms = if now_ms < self.t2_ms { (now_ms + 10_000).min(self.t2_ms) } else { now_ms + 20_000 };
                    if now_ms >= self.t1_ms.saturating_add(self.lease_ms) {
                        // Full lease expired without renewal: rebind fresh.
                        self.dhcp_start(now_ms, tx);
                    }
                }
            }
            DhcpState::Off => {}
        }
    }

    // ------------------------------------------------------------------ DNS

    pub fn dns_query(&mut self, name: &str, now_ms: u64, tx: &mut Vec<Vec<u8>>) -> u32 {
        let token = self.ip_id as u32 ^ (self.tcp_isn_counter.wrapping_add(now_ms as u32)) ^ (self.dns_queries.len() as u32).wrapping_mul(7919);
        self.dns_query_token(name, token, now_ms, tx)
    }

    pub fn dns_query_with_token(&mut self, name: &str, token: u32, now_ms: u64, tx: &mut Vec<Vec<u8>>) -> Option<u32> {
        if name.is_empty() || name.len() > 240 || !dns_name_valid(name) {
            return None;
        }
        if self.dns_queries.iter().any(|q| q.token == token) || self.dns_queries.len() >= MAX_DNS_QUERIES {
            return None;
        }
        self.ensure_dns_socket();
        let id = ((token >> 3) as u16).max(1) ^ ((self.dns_queries.len() as u16) << 8);
        let q = DnsQuery {
            token,
            id,
            name: name.trim().to_ascii_lowercase(),
            attempts: 0,
            next_ms: now_ms,
        };
        self.send_dns_query_packet(&q, now_ms, tx);
        self.dns_queries.push(DnsQuery {
            token: q.token,
            id: q.id,
            name: q.name.clone(),
            attempts: 1,
            next_ms: now_ms + 1500,
        });
        Some(token)
    }

    fn dns_query_token(&mut self, name: &str, token: u32, now_ms: u64, tx: &mut Vec<Vec<u8>>) -> u32 {
        let mut t = token;
        while self.dns_queries.iter().any(|q| q.token == t) {
            t = t.wrapping_add(1);
        }
        self.dns_query_with_token(name, t, now_ms, tx).unwrap_or(t)
    }

    fn ensure_dns_socket(&mut self) {
        if let Some(slot) = self.dns_sock {
            if self.udp_socks[slot].used {
                return;
            }
        }
        let port = if self.dns_port != 0 && !self.udp_socks.iter().any(|s| s.used && s.local_port == self.dns_port) {
            self.dns_port
        } else {
            let mut p = 53200u16;
            while self.udp_socks.iter().any(|s| s.used && s.local_port == p) {
                p = p.wrapping_add(1);
            }
            self.dns_port = p;
            p
        };
        if let Some(slot) = self.udp_open(port) {
            self.dns_sock = Some(slot);
        }
    }

    fn send_dns_query_packet(&mut self, q: &DnsQuery, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let server = if self.dns != [0; 4] { self.dns } else { self.gateway };
        if server == [0; 4] {
            return;
        }
        let Some(buf) = ipv4::build_dns_query(q.id, &q.name) else { return };
        if let Some(slot) = self.dns_sock {
            self.udp_send(slot, server, 53, &buf, now_ms, tx);
        }
    }

    fn poll_dns(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let Some(slot) = self.dns_sock else { return };
        while let Some((src_ip, sport, data)) = self.udp_recv(slot) {
            if sport != 53 && src_ip != self.dns && src_ip != self.gateway {
                continue;
            }
            if data.len() < 12 {
                continue;
            }
            let id = be16(&data[0..2]);
            let Some(pos) = self.dns_queries.iter().position(|q| q.id == id) else { continue };
            let token = self.dns_queries[pos].token;
            match parse_dns_a_answer(&data, id) {
                Some(Ok(ip)) => {
                    self.dns_queries.remove(pos);
                    self.events.push(NetEvent::DnsResolved { token, result: Ok(ip) });
                }
                Some(Err(e)) => {
                    self.dns_queries.remove(pos);
                    self.events.push(NetEvent::DnsResolved { token, result: Err(e) });
                }
                None => {
                    // Truncated or unrelated: ignore until timer retries.
                }
            }
        }
        let mut i = 0;
        while i < self.dns_queries.len() {
            if now_ms >= self.dns_queries[i].next_ms {
                if self.dns_queries[i].attempts >= 4 {
                    let token = self.dns_queries[i].token;
                    self.dns_queries.remove(i);
                    self.events.push(NetEvent::DnsResolved { token, result: Err("DNS server timeout") });
                    continue;
                }
                let q_name = self.dns_queries[i].name.clone();
                let q_id = self.dns_queries[i].id;
                self.dns_queries[i].attempts += 1;
                self.dns_queries[i].next_ms = now_ms + 1500u64 * u64::from(self.dns_queries[i].attempts);
                self.send_dns_query_packet(&DnsQuery { token: 0, id: q_id, name: q_name, attempts: 0, next_ms: now_ms }, now_ms, tx);
            }
            i += 1;
        }
    }

    // ------------------------------------------------------------------ TCP

    pub fn tcp_connect(&mut self, remote_ip: Ipv4, remote_port: u16, now_ms: u64, tx: &mut Vec<Vec<u8>>) -> Option<usize> {
        if self.ip == [0; 4] || remote_port == 0 {
            return None;
        }
        // Reuse a slot that is Closed and has no unread app data.
        let mut slot = self.tcp.iter().position(|c| c.state == TcpState::Closed && c.app_rx.is_empty());
        if slot.is_none() {
            slot = self.tcp.iter().position(|c| c.state == TcpState::Closed);
        }
        let i = slot?;
        let sport = self.next_ephemeral_port();
        let isn = self.tcp_isn_counter.wrapping_add(now_ms as u32).wrapping_mul(1664525).wrapping_add(1013904223);
        self.tcp_isn_counter = isn;
        let mut c = TcpConn::default();
        c.state = TcpState::SynSent;
        c.local_port = sport;
        c.remote_ip = remote_ip;
        c.remote_port = remote_port;
        c.snd_una = isn;
        c.snd_nxt = isn.wrapping_add(1);
        c.snd_wnd = 8192;
        c.unacked.push_back(TcpOutSeg {
            seq: isn,
            syn: true,
            fin: false,
            data: Vec::new(),
            last_sent_ms: now_ms,
            retries: 0,
        });
        self.tcp[i] = c;
        self.send_tcp_flags(i, isn, 0, 0x02, now_ms, tx);
        Some(i)
    }

    fn next_ephemeral_port(&mut self) -> u16 {
        loop {
            let p = self.tcp_port_next;
            self.tcp_port_next = if self.tcp_port_next >= 65500 { 49152 } else { self.tcp_port_next + 1 };
            let in_use = self.tcp.iter().any(|c| c.state != TcpState::Closed && c.local_port == p);
            if !in_use {
                return p;
            }
        }
    }

    pub fn tcp_send(&mut self, id: usize, data: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) -> bool {
        if id >= self.tcp.len() {
            return false;
        }
        match self.tcp[id].state {
            TcpState::SynSent | TcpState::Established => {}
            _ => return false,
        }
        if data.len() > 262_144 {
            return false;
        }
        self.tcp[id].app_tx.extend(data.iter().copied());
        self.pump_tx(id, now_ms, tx);
        true
    }

    // Diagnostic/symmetric API also exercised directly by host tests.
    #[allow(dead_code)]
    pub fn tcp_read(&mut self, id: usize) -> Vec<u8> {
        if id >= self.tcp.len() {
            return Vec::new();
        }
        self.tcp[id].app_rx.drain(..).collect()
    }

    // Diagnostic/symmetric API also exercised directly by host tests.
    #[allow(dead_code)]
    pub fn tcp_buffered_rx(&self, id: usize) -> usize {
        self.tcp.get(id).map(|c| c.app_rx.len()).unwrap_or(0)
    }

    // Diagnostic/symmetric API also exercised directly by host tests.
    #[allow(dead_code)]
    pub fn tcp_state(&self, id: usize) -> TcpState {
        self.tcp.get(id).map(|c| c.state).unwrap_or(TcpState::Closed)
    }

    pub fn tcp_close(&mut self, id: usize, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        if id >= self.tcp.len() {
            return;
        }
        match self.tcp[id].state {
            TcpState::Established => {
                self.tcp[id].state = TcpState::FinWait1;
                self.tcp[id].fin_queued = true;
                self.pump_tx(id, now_ms, tx);
            }
            TcpState::CloseWait => {
                self.tcp[id].state = TcpState::LastAck;
                self.tcp[id].fin_queued = true;
                self.pump_tx(id, now_ms, tx);
            }
            TcpState::SynSent => {
                self.fail_tcp(id, "connect cancelled", tx, now_ms);
            }
            _ => {}
        }
    }

    fn release_tcp_if_done(&mut self, id: usize) {
        // Once fully closed, keep app_rx readable via tcp_read; slot reused by tcp_connect.
        self.tcp[id].unacked.clear();
        self.tcp[id].app_tx.clear();
    }

    fn fail_tcp(&mut self, id: usize, reason: &'static str, tx: &mut Vec<Vec<u8>>, now_ms: u64) {
        if id >= self.tcp.len() || self.tcp[id].state == TcpState::Closed {
            return;
        }
        if !self.tcp[id].failure_notified {
            self.tcp[id].failure_notified = true;
            self.events.push(NetEvent::TcpFailed(id, reason));
        }
        let _ = (tx, now_ms);
        self.tcp[id].state = TcpState::Closed;
        self.release_tcp_if_done(id);
    }

    fn send_tcp_flags(&mut self, id: usize, seq: u32, ack: u32, flags: u8, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        self.send_tcp_raw(id, seq, ack, flags, &[], now_ms, tx);
    }

    fn send_tcp_raw(&mut self, id: usize, seq: u32, ack: u32, flags: u8, payload: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        if id >= self.tcp.len() || self.ip == [0; 4] {
            return;
        }
        let sport = self.tcp[id].local_port;
        let dport = self.tcp[id].remote_port;
        let rip = self.tcp[id].remote_ip;
        let wnd = (MAX_TCP_RX.saturating_sub(self.tcp[id].app_rx.len())).min(u16::MAX as usize) as u16;
        // The Xenon client sends a plain SYN without the PCI client's MSS option.
        let seg = segment::build_segment(self.ip, rip, sport, dport, seq, ack, flags, wnd, None, payload);
        self.send_ipv4(rip, IP_TCP, &seg, now_ms, tx);
    }

    fn send_out_seg(&mut self, id: usize, idx: usize, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let seg = &self.tcp[id].unacked[idx];
        let flags = 0x10 | u8::from(seg.syn) * 0x02 | u8::from(seg.fin) * 0x01 | if !seg.data.is_empty() { 0x08 } else { 0 };
        let seq = seg.seq;
        let data = seg.data.clone();
        let ack = self.tcp[id].rcv_nxt;
        self.send_tcp_raw(id, seq, ack, flags, &data, now_ms, tx);
    }

    fn pump_tx(&mut self, id: usize, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        if id >= self.tcp.len() {
            return;
        }
        if !matches!(self.tcp[id].state, TcpState::Established | TcpState::FinWait1 | TcpState::CloseWait | TcpState::LastAck) {
            return;
        }
        loop {
            let in_flight = self.tcp[id].snd_nxt.wrapping_sub(self.tcp[id].snd_una);
            let max_w = self.tcp[id].snd_wnd.min(MAX_IN_FLIGHT).max(1024);
            if self.tcp[id].app_tx.is_empty() || in_flight >= max_w {
                break;
            }
            let take = (self.tcp[id].app_tx.len()).min(TCP_MSS).min((max_w - in_flight) as usize).max(1);
            if self.tcp[id].app_tx.len() < take {
                break;
            }
            let mut buf = Vec::with_capacity(take);
            for _ in 0..take {
                if let Some(b) = self.tcp[id].app_tx.pop_front() {
                    buf.push(b);
                }
            }
            if buf.is_empty() {
                break;
            }
            let seq = self.tcp[id].snd_nxt;
            let seg_len = buf.len() as u32;
            self.tcp[id].snd_nxt = self.tcp[id].snd_nxt.wrapping_add(seg_len);
            self.tcp[id].unacked.push_back(TcpOutSeg {
                seq,
                syn: false,
                fin: false,
                data: buf,
                last_sent_ms: now_ms,
                retries: 0,
            });
            let last_idx = self.tcp[id].unacked.len() - 1;
            self.send_out_seg(id, last_idx, now_ms, tx);
        }

        // Send FIN once all queued data segments are emitted.
        if self.tcp[id].fin_queued && !self.tcp[id].fin_sent && self.tcp[id].app_tx.is_empty() {
            let seq = self.tcp[id].snd_nxt;
            self.tcp[id].snd_nxt = self.tcp[id].snd_nxt.wrapping_add(1);
            self.tcp[id].fin_sent = true;
            self.tcp[id].unacked.push_back(TcpOutSeg {
                seq,
                syn: false,
                fin: true,
                data: Vec::new(),
                last_sent_ms: now_ms,
                retries: 0,
            });
            let last_idx = self.tcp[id].unacked.len() - 1;
            self.send_out_seg(id, last_idx, now_ms, tx);
        }
    }

    fn on_tcp(&mut self, src_ip: Ipv4, dst_ip: Ipv4, seg: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let Some((hdr, payload)) = segment::parse_tcp(seg) else { return };
        if dst_ip != self.ip || ipv4::transport_checksum(src_ip, dst_ip, IP_TCP, seg) != 0 {
            return;
        }
        let (sport, dport) = (hdr.src_port, hdr.dst_port);
        let (seq, ack, flags, wnd) = (hdr.seq, hdr.ack, hdr.flags, u32::from(hdr.window));

        let Some(id) = self.tcp.iter().position(|c| {
            c.state != TcpState::Closed && c.local_port == dport && c.remote_port == sport && c.remote_ip == src_ip
        }) else {
            // Send RST for stray non-RST segments (never RST to RST).
            if flags & 0x04 == 0 {
                self.send_stray_rst(src_ip, dport, sport, seq, ack, flags, payload.len(), now_ms, tx);
            }
            return;
        };

        if flags & 0x04 != 0 {
            // RST
            if self.tcp[id].state == TcpState::SynSent {
                self.fail_tcp(id, "connection refused", tx, now_ms);
            } else {
                self.fail_tcp(id, "TCP reset by peer", tx, now_ms);
            }
            return;
        }

        if self.tcp[id].state == TcpState::SynSent {
            if flags & 0x12 == 0x12 {
                // SYN|ACK
                if ack != self.tcp[id].snd_nxt {
                    self.send_tcp_flags(id, seq, self.tcp[id].rcv_nxt, 0x04, now_ms, tx);
                    return;
                }
                self.tcp[id].snd_una = ack;
                self.tcp[id].unacked.clear(); // SYN acked
                self.tcp[id].rcv_nxt = seq.wrapping_add(1);
                self.tcp[id].snd_wnd = wnd.max(1024);
                self.tcp[id].state = TcpState::Established;
                self.send_tcp_flags(id, self.tcp[id].snd_nxt, self.tcp[id].rcv_nxt, 0x10, now_ms, tx);
                self.events.push(NetEvent::TcpConnected(id));
                self.pump_tx(id, now_ms, tx);
            }
            return;
        }

        // ACK processing for established/closing states.
        if flags & 0x10 != 0 {
            let snd_una = self.tcp[id].snd_una;
            let snd_nxt = self.tcp[id].snd_nxt;
            if seq_gt(ack, snd_una) && seq_le(ack, snd_nxt) {
                // Pop fully covered segments and measure RTT on non-retransmitted ones.
                let mut rtt_sample = None;
                loop {
                    let Some(front) = self.tcp[id].unacked.front() else { break };
                    let end_seq = front.seq.wrapping_add(front.seq_len());
                    if seq_le(end_seq, ack) {
                        let f = self.tcp[id].unacked.pop_front().unwrap();
                        if f.retries == 0 && rtt_sample.is_none() {
                            rtt_sample = Some(now_ms.saturating_sub(f.last_sent_ms).max(1));
                        }
                    } else {
                        // Partial ACK trimming: consume sequence space from front.
                        let consumed = ack.wrapping_sub(front.seq) as i32;
                        if consumed > 0 {
                            let mut f = self.tcp[id].unacked.pop_front().unwrap();
                            let mut c = consumed as usize;
                            if f.syn && c > 0 {
                                f.syn = false;
                                c -= 1;
                            }
                            if c > 0 && !f.data.is_empty() {
                                let n = c.min(f.data.len());
                                f.data.drain(..n);
                            }
                            f.seq = ack;
                            f.retries = 0;
                            self.tcp[id].unacked.push_front(f);
                        }
                        break;
                    }
                }
                if let Some(r) = rtt_sample {
                    let est = self.tcp[id].rtt_est_ms;
                    self.tcp[id].rtt_est_ms = (est * 7 + r) / 8;
                    self.tcp[id].rto_ms = (self.tcp[id].rtt_est_ms * 3).clamp(400, 6000);
                }
                self.tcp[id].snd_una = ack;
                self.tcp[id].snd_wnd = wnd;
                self.tcp[id].dup_acks = 0;
                self.pump_tx(id, now_ms, tx);

                if self.tcp[id].fin_sent && self.tcp[id].unacked.is_empty() {
                    match self.tcp[id].state {
                        TcpState::FinWait1 => {
                            self.tcp[id].state = TcpState::FinWait2;
                        }
                        TcpState::LastAck => {
                            self.tcp[id].state = TcpState::Closed;
                            self.release_tcp_if_done(id);
                            self.events.push(NetEvent::TcpClosed(id));
                        }
                        _ => {}
                    }
                }
            } else if seq_gt(ack, snd_nxt) {
                // ACK for unsent data: ignore.
            } else {
                self.tcp[id].snd_wnd = wnd;
                // Pure duplicate ACK triggers fast retransmit on third duplicate.
                if ack == snd_una && !self.tcp[id].unacked.is_empty() && payload.is_empty() && flags & 0x01 == 0 {
                    self.tcp[id].dup_acks = self.tcp[id].dup_acks.saturating_add(1);
                    if self.tcp[id].dup_acks >= 3 {
                        self.tcp[id].dup_acks = 0;
                        self.tcp[id].unacked[0].retries = self.tcp[id].unacked[0].retries.saturating_add(1);
                        self.tcp[id].unacked[0].last_sent_ms = now_ms;
                        self.send_out_seg(id, 0, now_ms, tx);
                    }
                }
            }
        }

        // Payload & FIN processing.
        let mut need_ack = false;
        if !payload.is_empty() {
            let s_nxt = self.tcp[id].rcv_nxt;
            let diff = seq.wrapping_sub(s_nxt) as i32;
            if diff == 0 {
                let room = MAX_TCP_RX.saturating_sub(self.tcp[id].app_rx.len());
                let take = room.min(payload.len());
                self.tcp[id].app_rx.extend(payload[..take].iter().copied());
                self.tcp[id].rcv_nxt = s_nxt.wrapping_add(take as u32);
                need_ack = true;
            } else {
                // Out-of-order or overlapping: send duplicate ACK immediately.
                need_ack = true;
            }
        }
        if flags & 0x01 != 0 {
            let fin_pos = seq.wrapping_add(payload.len() as u32);
            if fin_pos == self.tcp[id].rcv_nxt {
                self.tcp[id].rcv_nxt = self.tcp[id].rcv_nxt.wrapping_add(1);
                self.tcp[id].peer_fin = true;
                need_ack = true;
                match self.tcp[id].state {
                    TcpState::Established => {
                        self.tcp[id].state = TcpState::CloseWait;
                        self.tcp[id].close_wait_since = now_ms;
                        self.events.push(NetEvent::TcpEof(id));
                    }
                    TcpState::FinWait1 => {
                        self.tcp[id].state = TcpState::Closed;
                        need_ack = true;
                        self.events.push(NetEvent::TcpEof(id));
                        self.events.push(NetEvent::TcpClosed(id));
                    }
                    TcpState::FinWait2 => {
                        self.tcp[id].state = TcpState::Closed;
                        self.events.push(NetEvent::TcpEof(id));
                        self.events.push(NetEvent::TcpClosed(id));
                    }
                    _ => {}
                }
            } else {
                need_ack = true;
            }
        }
        if need_ack {
            self.send_tcp_flags(id, self.tcp[id].snd_nxt, self.tcp[id].rcv_nxt, 0x10, now_ms, tx);
        }
    }

    fn send_stray_rst(&mut self, rip: Ipv4, sport: u16, dport: u16, seq: u32, ack: u32, flags: u8, plen: usize, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        // Minimal RST per RFC 793 (not sent in response to RST).
        let (seq, ack, flags) = if flags & 0x10 != 0 {
            (ack, 0, 0x04)
        } else {
            (0, seq.wrapping_add(plen as u32), 0x14)
        };
        let seg = segment::build_segment(self.ip, rip, sport, dport, seq, ack, flags, 0, None, &[]);
        self.send_ipv4(rip, IP_TCP, &seg, now_ms, tx);
    }

    fn tick_tcp(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        for id in 0..self.tcp.len() {
            if self.tcp[id].state == TcpState::Closed {
                continue;
            }
            // Auto-close passive close after grace period so EOF resources recycle.
            if self.tcp[id].state == TcpState::CloseWait && now_ms.saturating_sub(self.tcp[id].close_wait_since) >= 500 {
                self.tcp[id].state = TcpState::LastAck;
                self.tcp[id].fin_queued = true;
                self.pump_tx(id, now_ms, tx);
            }
            // Retransmit oldest unacked segment on RTO timeout.
            let mut do_retx = false;
            let mut fail = false;
            if let Some(front) = self.tcp[id].unacked.front() {
                if now_ms.saturating_sub(front.last_sent_ms) >= self.tcp[id].rto_ms {
                    if front.retries >= 7 {
                        fail = true;
                    } else {
                        do_retx = true;
                    }
                }
            }
            if fail {
                self.fail_tcp(id, "TCP retransmission timeout", tx, now_ms);
                continue;
            }
            if do_retx {
                self.tcp[id].rto_ms = (self.tcp[id].rto_ms * 2).min(8000);
                let limit = self.tcp[id].unacked.len().min(4);
                for idx in 0..limit {
                    if now_ms.saturating_sub(self.tcp[id].unacked[idx].last_sent_ms) >= 200 {
                        self.tcp[id].unacked[idx].retries = self.tcp[id].unacked[idx].retries.saturating_add(1);
                        self.tcp[id].unacked[idx].last_sent_ms = now_ms;
                        self.send_out_seg(id, idx, now_ms, tx);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ Main tick

    pub fn tick(&mut self, now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        self.tick_dhcp(now_ms, tx);
        self.poll_dns(now_ms, tx);
        self.tick_tcp(now_ms, tx);
        // Expire old ARP pending packets.
        self.arp_waiters.retain(|(_, _, t)| now_ms.saturating_sub(*t) < 4000);
        if self.ping_active && now_ms >= self.ping_deadline_ms {
            self.ping_active = false;
            self.events.push(NetEvent::PingFailed);
        }
    }

    pub fn on_ethernet(&mut self, frame: &[u8], now_ms: u64, tx: &mut Vec<Vec<u8>>) {
        let Some((hdr, mut payload)) = eth::parse_eth(frame) else { return };
        if hdr.dst != self.mac && hdr.dst != MAC_BROADCAST {
            return;
        }
        let mut et = hdr.ethertype;
        if et == 0x8100 && payload.len() >= 4 {
            // 802.1Q VLAN tag: skip TCI, read inner EtherType.
            et = be16(&payload[2..4]);
            payload = &payload[4..];
        }
        match et {
            ETHER_ARP => self.on_arp(payload, now_ms, tx),
            ETHER_IPV4 => self.on_ipv4(payload, now_ms, tx),
            _ => {}
        }
    }
}

// ------------------------------------------------------------- DNS codec

fn dns_name_valid(name: &str) -> bool {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if !label.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return false;
        }
    }
    true
}

fn skip_dns_name(pkt: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    let mut jumps = 0;
    loop {
        let b = *pkt.get(pos)?;
        if b == 0 {
            return Some(pos + 1);
        }
        if b & 0xc0 == 0xc0 {
            if jumps >= 8 {
                return None;
            }
            // Follow pointer to validate chain ends cleanly, but return original next position.
            let next = pos + 2;
            if next > pkt.len() {
                return None;
            }
            let ptr = (usize::from(b & 0x3f) << 8) | usize::from(*pkt.get(pos + 1)?);
            if ptr >= pkt.len() || ptr >= pos {
                return None;
            }
            // Validate pointed-to name terminates (bounded hops).
            let mut p2 = ptr;
            let mut hops = 0;
            loop {
                let v = *pkt.get(p2)?;
                if v == 0 {
                    break;
                }
                if v & 0xc0 == 0xc0 {
                    hops += 1;
                    if hops > 8 {
                        return None;
                    }
                    let p3 = (usize::from(v & 0x3f) << 8) | usize::from(*pkt.get(p2 + 1)?);
                    if p3 >= pkt.len() {
                        return None;
                    }
                    p2 = p3;
                    continue;
                }
                if v & 0xc0 != 0 {
                    return None;
                }
                p2 += usize::from(v) + 1;
            }
            return Some(next);
        }
        if b & 0xc0 != 0 {
            return None;
        }
        pos += usize::from(b) + 1;
        jumps += 1;
        if jumps > 128 {
            return None;
        }
    }
}

fn parse_dns_a_answer(pkt: &[u8], expected_id: u16) -> Option<Result<Ipv4, &'static str>> {
    if pkt.len() < 12 || be16(&pkt[0..2]) != expected_id {
        return None;
    }
    let flags = be16(&pkt[2..4]);
    if flags & 0x8000 == 0 {
        return None; // Not a response.
    }
    if flags & 0x0200 != 0 {
        return Some(Err("DNS truncated response"));
    }
    let rcode = flags & 0x000f;
    if rcode != 0 {
        return Some(Err(match rcode {
            3 => "DNS name not found (NXDOMAIN)",
            _ => "DNS server error",
        }));
    }
    let qd = usize::from(be16(&pkt[4..6]));
    let an = usize::from(be16(&pkt[6..8]));
    let mut pos = 12usize;
    for _ in 0..qd {
        pos = skip_dns_name(pkt, pos)?;
        pos += 4;
        if pos > pkt.len() {
            return None;
        }
    }
    for _ in 0..an {
        pos = skip_dns_name(pkt, pos)?;
        if pos + 10 > pkt.len() {
            return None;
        }
        let rtype = be16(&pkt[pos..pos + 2]);
        let rclass = be16(&pkt[pos + 2..pos + 4]);
        let rdlen = usize::from(be16(&pkt[pos + 8..pos + 10]));
        pos += 10;
        if pos + rdlen > pkt.len() {
            return None;
        }
        if rtype == 1 && rclass == 1 && rdlen == 4 {
            return Some(Ok([pkt[pos], pkt[pos + 1], pkt[pos + 2], pkt[pos + 3]]));
        }
        pos += rdlen;
    }
    // NOERROR but no A record: treat as not found (no retry needed).
    Some(Err("DNS response had no A record"))
}
