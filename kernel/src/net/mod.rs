//! Native bare-metal TCP/IP networking stack over a PCI network adapter.
//!
//! Provides Ethernet II, ARP, IPv4, ICMP Echo (ping), UDP, DHCPv4 auto-configuration,
//! DNS A-record lookup, and RFC-793 TCP / HTTP client APIs for the kernel and OpenUI.

pub mod eth;
pub mod ipv4;
pub mod tcp;
pub mod socket;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use spin::Mutex;

use crate::arch::gdt_idt::{interrupts_enabled, without_interrupts};
use crate::arch::pic_pit::uptime_ms;
mod nic;
pub use nic::adapter_name;

// An I219 that failed negotiation never becomes the primary NIC. Keep
// that distinction visible to Gateway as well as the hardware inspector.
pub fn gateway_interface() -> &'static str {
    match adapter_name() {
        "Unavailable" if crate::drivers::i219::probe_failure().is_some() => "Intel I219-LM",
        name => name,
    }
}
use crate::drivers::pci::PciDevice;

use self::eth::{
    build_arp_reply, build_arp_request, build_eth, parse_arp, parse_eth, ArpTable, ARP_OP_REQUEST,
    BROADCAST_MAC, ETHERTYPE_ARP, ETHERTYPE_IPV4,
};
use self::ipv4::{
    build_dhcp_discover, build_dhcp_request, build_dns_query, build_icmp_echo, build_ipv4,
    build_udp, parse_dhcp, parse_dns_response, parse_icmp, parse_ipv4 as parse_ipv4_pkt, parse_udp,
    DhcpMessage, DHCP_ACK, DHCP_CLIENT_PORT, DHCP_OFFER, DHCP_SERVER_PORT, DNS_PORT,
    ICMP_ECHO_REPLY, ICMP_ECHO_REQUEST, IP_PROTO_ICMP, IP_PROTO_TCP, IP_PROTO_UDP,
};
use self::tcp::{parse_tcp, TcpHeader};

const FALLBACK_IP: [u8; 4] = [10, 0, 2, 15];
const FALLBACK_MASK: [u8; 4] = [255, 255, 255, 0];
const FALLBACK_GW: [u8; 4] = [10, 0, 2, 2];
const FALLBACK_DNS: [u8; 4] = [10, 0, 2, 3];

const MAX_POLL_FRAMES: usize = 64;
const MAX_ICMP_QUEUE: usize = 16;
const MAX_DHCP_QUEUE: usize = 8;
const MAX_UDP_QUEUE: usize = 32;
const MAX_TCP_QUEUE: usize = 64;

static IP_ID_SEQ: AtomicU16 = AtomicU16::new(1);
static ICMP_SEQ: AtomicU16 = AtomicU16::new(1);
static EPHEMERAL_PORT: AtomicU16 = AtomicU16::new(49152);
static DNS_TX_ID: AtomicU16 = AtomicU16::new(0x4B01);

#[derive(Debug, Clone)]
pub struct NetStats {
    pub present: bool,
    pub link_up: bool,
    pub mac: [u8; 6],
    pub ip: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    pub dhcp_bound: bool,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub arp_entries: usize,
    pub last_ping_ms: Option<u32>,
    pub last_ping_ip: [u8; 4],
}

struct IcmpReplyEntry {
    src_ip: [u8; 4],
    id: u16,
    seq: u16,
    rx_ms: u64,
}

struct UdpInboxEntry {
    src_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    payload: Vec<u8>,
}

struct TcpInboxEntry {
    src_ip: [u8; 4],
    hdr: TcpHeader,
    payload: Vec<u8>,
}

struct NetState {
    present: bool,
    mac: [u8; 6],
    ip: [u8; 4],
    subnet_mask: [u8; 4],
    gateway: [u8; 4],
    dns: [u8; 4],
    dhcp_bound: bool,
    rx_packets: u64,
    tx_packets: u64,
    arp_table: ArpTable,
    last_ping_ms: Option<u32>,
    last_ping_ip: [u8; 4],
    icmp_replies: VecDeque<IcmpReplyEntry>,
    dhcp_inbox: VecDeque<DhcpMessage>,
    udp_inbox: VecDeque<UdpInboxEntry>,
    tcp_inbox: VecDeque<TcpInboxEntry>,
}

impl NetState {
    const fn new() -> Self {
        Self {
            present: false,
            mac: [0; 6],
            ip: [0; 4],
            subnet_mask: FALLBACK_MASK,
            gateway: [0; 4],
            dns: [0; 4],
            dhcp_bound: false,
            rx_packets: 0,
            tx_packets: 0,
            arp_table: ArpTable::new(),
            last_ping_ms: None,
            last_ping_ip: [0; 4],
            icmp_replies: VecDeque::new(),
            dhcp_inbox: VecDeque::new(),
            udp_inbox: VecDeque::new(),
            tcp_inbox: VecDeque::new(),
        }
    }
}

static NET: Mutex<NetState> = Mutex::new(NetState::new());

pub(crate) struct Deadline {
    start_ms: u64,
    timeout_ms: u64,
    spins: u64,
    max_spins: u64,
}

impl Deadline {
    pub(crate) fn new(timeout_ms: u32) -> Self {
        Self {
            start_ms: uptime_ms(),
            timeout_ms: timeout_ms as u64,
            spins: 0,
            max_spins: (timeout_ms as u64).saturating_mul(20_000).max(50_000),
        }
    }

    pub(crate) fn expired(&mut self) -> bool {
        self.spins = self.spins.saturating_add(1);
        if interrupts_enabled() {
            uptime_ms().saturating_sub(self.start_ms) >= self.timeout_ms
        } else {
            self.spins >= self.max_spins
        }
    }

    pub(crate) fn elapsed_ms(&self) -> u32 {
        if interrupts_enabled() {
            uptime_ms().saturating_sub(self.start_ms) as u32
        } else {
            (self.spins / 20_000) as u32
        }
    }
}

pub(crate) fn wait_step(idle_iters: &mut u32) {
    *idle_iters = idle_iters.wrapping_add(1);
    if (*idle_iters & 0x0F) == 0 && interrupts_enabled() {
        unsafe {
            core::arch::asm!("hlt", options(nomem, nostack));
        }
    } else {
        for _ in 0..128 {
            core::hint::spin_loop();
        }
    }
}

fn is_same_subnet(a: [u8; 4], b: [u8; 4], mask: [u8; 4]) -> bool {
    for i in 0..4 {
        if (a[i] & mask[i]) != (b[i] & mask[i]) {
            return false;
        }
    }
    true
}

fn next_ip_id() -> u16 {
    IP_ID_SEQ.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn next_ephemeral_port() -> u16 {
    let raw = EPHEMERAL_PORT.fetch_add(1, Ordering::Relaxed);
    49152 + (raw.wrapping_sub(49152) % 11848)
}

pub(crate) fn local_ip() -> [u8; 4] {
    without_interrupts(|| NET.lock().ip)
}

fn transmit_raw_frame(frame: &[u8]) -> bool {
    let ok = nic::send_frame(frame);
    if ok {
        without_interrupts(|| {
            let mut st = NET.lock();
            st.tx_packets = st.tx_packets.saturating_add(1);
        });
    }
    ok
}

pub(crate) fn send_ipv4_packet(
    dst_mac: [u8; 6],
    dst_ip: [u8; 4],
    protocol: u8,
    payload: &[u8],
) -> bool {
    let (present, src_mac, src_ip) = without_interrupts(|| {
        let st = NET.lock();
        (st.present, st.mac, st.ip)
    });
    if !present {
        return false;
    }
    let ip_pkt = build_ipv4(src_ip, dst_ip, protocol, next_ip_id(), payload);
    let eth_frame = build_eth(dst_mac, src_mac, ETHERTYPE_IPV4, &ip_pkt);
    transmit_raw_frame(&eth_frame)
}

fn send_dhcp_broadcast(src_mac: [u8; 6], dhcp_payload: &[u8]) -> bool {
    let udp = build_udp(
        [0, 0, 0, 0],
        [255, 255, 255, 255],
        DHCP_CLIENT_PORT,
        DHCP_SERVER_PORT,
        dhcp_payload,
    );
    let ip_pkt = build_ipv4(
        [0, 0, 0, 0],
        [255, 255, 255, 255],
        IP_PROTO_UDP,
        next_ip_id(),
        &udp,
    );
    let frame = build_eth(BROADCAST_MAC, src_mac, ETHERTYPE_IPV4, &ip_pkt);
    transmit_raw_frame(&frame)
}

fn pop_dhcp_message(xid: u32, expected_type: u8) -> Option<DhcpMessage> {
    without_interrupts(|| {
        let mut st = NET.lock();
        let pos = st
            .dhcp_inbox
            .iter()
            .position(|m| m.xid == xid && m.msg_type == expected_type)?;
        st.dhcp_inbox.remove(pos)
    })
}

fn run_dhcp_discovery(mac: [u8; 6], timeout_ms: u32) -> Option<DhcpMessage> {
    let xid: u32 = 0x4B55_4901 ^ ((mac[4] as u32) << 8) ^ (mac[5] as u32);
    let discover = build_dhcp_discover(mac, xid);

    without_interrupts(|| {
        NET.lock().dhcp_inbox.clear();
    });

    if !send_dhcp_broadcast(mac, &discover) {
        return None;
    }

    let mut deadline = Deadline::new(timeout_ms);
    let mut offer: Option<DhcpMessage> = None;
    let mut retried_discover = false;
    let mut idle = 0u32;

    while !deadline.expired() {
        poll();
        if let Some(msg) = pop_dhcp_message(xid, DHCP_OFFER) {
            if msg.yiaddr != [0, 0, 0, 0] {
                offer = Some(msg);
                break;
            }
        }
        if !retried_discover && deadline.elapsed_ms() >= 450 {
            retried_discover = true;
            let _ = send_dhcp_broadcast(mac, &discover);
        }
        wait_step(&mut idle);
    }

    let offer = offer?;
    let request = build_dhcp_request(mac, xid, offer.yiaddr, offer.server_id);
    if !send_dhcp_broadcast(mac, &request) {
        return None;
    }

    let mut retried_req = false;
    let req_start_ms = deadline.elapsed_ms();
    idle = 0;

    while !deadline.expired() {
        poll();
        if let Some(mut ack) = pop_dhcp_message(xid, DHCP_ACK) {
            if ack.yiaddr == [0, 0, 0, 0] {
                ack.yiaddr = offer.yiaddr;
            }
            if ack.router == [0, 0, 0, 0] {
                ack.router = offer.router;
            }
            if ack.dns == [0, 0, 0, 0] {
                ack.dns = offer.dns;
            }
            if ack.subnet_mask == [0, 0, 0, 0] {
                ack.subnet_mask = offer.subnet_mask;
            }
            return Some(ack);
        }
        if !retried_req && deadline.elapsed_ms().saturating_sub(req_start_ms) >= 400 {
            retried_req = true;
            let _ = send_dhcp_broadcast(mac, &request);
        }
        wait_step(&mut idle);
    }

    None
}

#[cfg(feature = "lab-https")]
pub(crate) fn forget_wifi_lease() {
    // The desktop tick runs outside the radio, socket and NET locks.
    // Invalidate the old route and queued traffic before another join.
    without_interrupts(|| {
        *NET.lock() = NetState::new();
        socket::retire_wifi_sockets();
    });
    crate::home::clear_resolver();
}

/// Initializes the primary NIC and runs DHCPv4 auto-configuration (with QEMU SLIRP fallback).
pub fn init(pci_devices: &[PciDevice], report: &mut dyn FnMut(&str)) -> bool {
    #[cfg(feature = "lab-https")]
    if crate::wifi_desktop() {
        // Never switch a requested radio session to a different device.
        // Adopt the verified ACK instead of probing again with a new xid.
        let Some((mac, lease)) = nic::init_wifi() else {
            if crate::iwl8260::desktop::panel_boot() {
                report("[net] Intel 8260 offline. Connect from the Wi-Fi window.");
            } else {
                report("[net] Intel 8260 offline. See F1 for the last Wi-Fi stage.");
            }
            return false;
        };
        without_interrupts(|| {
            let mut st = NET.lock();
            st.present = true;
            st.mac = mac;
            st.ip = lease.yiaddr;
            st.subnet_mask = lease.subnet_mask;
            st.gateway = lease.router;
            st.dns = lease.dns;
            st.dhcp_bound = true;
        });
        report("[net] Intel 8260 online, DHCP bound. Open Start > Gateway setup.");
        return true;
    }
    let Some(mac) = nic::init(pci_devices, report) else {
        crate::serial_println!("[net] no supported network adapter detected");
        return false;
    };

    without_interrupts(|| {
        let mut st = NET.lock();
        st.present = true;
        st.mac = mac;
        st.ip = [0, 0, 0, 0];
        st.subnet_mask = FALLBACK_MASK;
        st.gateway = [0, 0, 0, 0];
        st.dns = [0, 0, 0, 0];
        st.dhcp_bound = false;
    });

    let slirp = nic::slirp_fallback();
    if let Some(lease) = run_dhcp_discovery(mac, if slirp { 1500 } else { 5000 }) {
        let gw = if !slirp || lease.router != [0, 0, 0, 0] {
            lease.router
        } else {
            FALLBACK_GW
        };
        let dns = if !slirp || lease.dns != [0, 0, 0, 0] {
            lease.dns
        } else {
            FALLBACK_DNS
        };
        let mask = if !slirp || lease.subnet_mask != [0, 0, 0, 0] {
            lease.subnet_mask
        } else {
            FALLBACK_MASK
        };

        without_interrupts(|| {
            let mut st = NET.lock();
            st.ip = lease.yiaddr;
            st.subnet_mask = mask;
            st.gateway = gw;
            st.dns = dns;
            st.dhcp_bound = true;
        });

        report(&format!(
            "[net] {} online mac={} link={} ip={} gw={} dns={} (DHCP bound)",
            adapter_name(), format_mac(mac),
            if nic::link_up() { "UP" } else { "DOWN" },
            format_ipv4(lease.yiaddr),
            format_ipv4(gw),
            format_ipv4(dns),
        ));
    } else if !slirp {
        report("[net] I219-LM DHCP timeout, no IPv4 lease");
    } else {
        without_interrupts(|| {
            let mut st = NET.lock();
            st.ip = FALLBACK_IP;
            st.subnet_mask = FALLBACK_MASK;
            st.gateway = FALLBACK_GW;
            st.dns = FALLBACK_DNS;
            st.dhcp_bound = false;
        });

        crate::serial_println!(
            "[net] {} online mac={} link={} ip={} gw={} dns={} (SLIRP static fallback)",
            adapter_name(), format_mac(mac),
            if nic::link_up() { "UP" } else { "DOWN" },
            format_ipv4(FALLBACK_IP),
            format_ipv4(FALLBACK_GW),
            format_ipv4(FALLBACK_DNS),
        );
    }

    true
}

/// Drains received Ethernet frames from the adapter, updates ARP table, answers ARP & ICMP
/// echo requests, and queues DHCP, UDP, ICMP reply, and TCP packets.
pub fn poll() {
    let mut outbound_replies: Vec<Vec<u8>> = Vec::new();

    let mut frame = [0u8; 2048];
    for _ in 0..MAX_POLL_FRAMES {
        let Some(len) = nic::recv_frame(&mut frame) else {
            break;
        };
        let now_ms = uptime_ms();

        without_interrupts(|| {
            let mut st = NET.lock();
            if !st.present {
                return;
            }
            st.rx_packets = st.rx_packets.saturating_add(1);

            let Some((eth_hdr, eth_payload)) = parse_eth(&frame[..len]) else {
                return;
            };

            match eth_hdr.ethertype {
                ETHERTYPE_ARP => {
                    let Some(arp) = parse_arp(eth_payload) else {
                        return;
                    };
                    st.arp_table.insert(arp.spa, arp.sha);

                    if arp.oper == ARP_OP_REQUEST && st.ip != [0, 0, 0, 0] && arp.tpa == st.ip {
                        let reply = build_arp_reply(st.mac, st.ip, arp.sha, arp.spa);
                        outbound_replies.push(reply);
                    }
                }
                ETHERTYPE_IPV4 => {
                    let Some((ip_hdr, ip_payload)) = parse_ipv4_pkt(eth_payload) else {
                        return;
                    };

                    if st.ip != [0, 0, 0, 0] && is_same_subnet(ip_hdr.src, st.ip, st.subnet_mask) {
                        st.arp_table.insert(ip_hdr.src, eth_hdr.src);
                    }

                    let for_us = st.ip == [0, 0, 0, 0]
                        || ip_hdr.dst == st.ip
                        || ip_hdr.dst == [255, 255, 255, 255];
                    if !for_us {
                        return;
                    }

                    match ip_hdr.protocol {
                        IP_PROTO_ICMP => {
                            let Some(icmp) = parse_icmp(ip_payload) else {
                                return;
                            };
                            if icmp.icmp_type == ICMP_ECHO_REQUEST && st.ip != [0, 0, 0, 0] {
                                let reply_icmp = build_icmp_echo(
                                    ICMP_ECHO_REPLY,
                                    icmp.id,
                                    icmp.seq,
                                    icmp.payload,
                                );
                                let reply_ip = build_ipv4(
                                    st.ip,
                                    ip_hdr.src,
                                    IP_PROTO_ICMP,
                                    next_ip_id(),
                                    &reply_icmp,
                                );
                                let reply_eth =
                                    build_eth(eth_hdr.src, st.mac, ETHERTYPE_IPV4, &reply_ip);
                                outbound_replies.push(reply_eth);
                            } else if icmp.icmp_type == ICMP_ECHO_REPLY {
                                if st.icmp_replies.len() >= MAX_ICMP_QUEUE {
                                    st.icmp_replies.pop_front();
                                }
                                st.icmp_replies.push_back(IcmpReplyEntry {
                                    src_ip: ip_hdr.src,
                                    id: icmp.id,
                                    seq: icmp.seq,
                                    rx_ms: now_ms,
                                });
                            }
                        }
                        IP_PROTO_UDP => {
                            let Some((udp_hdr, udp_payload)) = parse_udp(ip_payload) else {
                                return;
                            };
                            if udp_hdr.dst_port == DHCP_CLIENT_PORT {
                                if let Some(msg) = parse_dhcp(udp_payload) {
                                    if st.dhcp_inbox.len() >= MAX_DHCP_QUEUE {
                                        st.dhcp_inbox.pop_front();
                                    }
                                    st.dhcp_inbox.push_back(msg);
                                }
                            } else {
                                if st.udp_inbox.len() >= MAX_UDP_QUEUE {
                                    st.udp_inbox.pop_front();
                                }
                                st.udp_inbox.push_back(UdpInboxEntry {
                                    src_ip: ip_hdr.src,
                                    src_port: udp_hdr.src_port,
                                    dst_port: udp_hdr.dst_port,
                                    payload: udp_payload.to_vec(),
                                });
                            }
                        }
                        IP_PROTO_TCP => {
                            let Some((tcp_hdr, tcp_payload)) = parse_tcp(ip_payload) else {
                                return;
                            };
                            if st.tcp_inbox.len() >= MAX_TCP_QUEUE {
                                st.tcp_inbox.pop_front();
                            }
                            st.tcp_inbox.push_back(TcpInboxEntry {
                                src_ip: ip_hdr.src,
                                hdr: tcp_hdr,
                                payload: tcp_payload.to_vec(),
                            });
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        });
    }

    for reply in outbound_replies {
        let _ = transmit_raw_frame(&reply);
    }
}

pub(crate) fn resolve_next_hop_mac(dst_ip: [u8; 4], timeout_ms: u32) -> Option<[u8; 6]> {
    let (present, src_mac, src_ip, next_hop, cached) = without_interrupts(|| {
        let st = NET.lock();
        if !st.present {
            return (false, [0; 6], [0; 4], [0; 4], None);
        }
        let nh = if is_same_subnet(dst_ip, st.ip, st.subnet_mask) {
            dst_ip
        } else {
            st.gateway
        };
        let cached = st.arp_table.lookup(nh);
        (true, st.mac, st.ip, nh, cached)
    });

    if !present || next_hop == [0, 0, 0, 0] {
        return None;
    }
    if let Some(mac) = cached {
        return Some(mac);
    }

    let req = build_arp_request(src_mac, src_ip, next_hop);
    if !transmit_raw_frame(&req) {
        return None;
    }

    let mut deadline = Deadline::new(timeout_ms);
    let mut retried = false;
    let mut idle = 0u32;

    while !deadline.expired() {
        poll();
        let found = without_interrupts(|| NET.lock().arp_table.lookup(next_hop));
        if let Some(mac) = found {
            return Some(mac);
        }
        if !retried && deadline.elapsed_ms() >= timeout_ms / 2 {
            retried = true;
            let _ = transmit_raw_frame(&req);
        }
        wait_step(&mut idle);
    }

    None
}

pub(crate) fn clear_tcp_segments(src_ip: [u8; 4], src_port: u16, dst_port: u16) {
    without_interrupts(|| {
        let mut st = NET.lock();
        st.tcp_inbox
            .retain(|e| !(e.src_ip == src_ip && e.hdr.src_port == src_port && e.hdr.dst_port == dst_port));
    });
}

pub(crate) fn pop_tcp_segment(
    src_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
) -> Option<(TcpHeader, Vec<u8>)> {
    without_interrupts(|| {
        let mut st = NET.lock();
        let pos = st.tcp_inbox.iter().position(|e| {
            e.src_ip == src_ip && e.hdr.src_port == src_port && e.hdr.dst_port == dst_port
        })?;
        let entry = st.tcp_inbox.remove(pos)?;
        Some((entry.hdr, entry.payload))
    })
}

/// Resolves ARP and sends a real ICMP Echo Request to `ip`, returning RTT in ms on reply.
pub fn ping(ip: [u8; 4]) -> Option<u32> {
    let present = without_interrupts(|| NET.lock().present);
    if !present {
        return None;
    }

    let dst_mac = resolve_next_hop_mac(ip, 300)?;
    let id: u16 = 0x4B55;
    let seq = ICMP_SEQ.fetch_add(1, Ordering::Relaxed);

    without_interrupts(|| {
        NET.lock()
            .icmp_replies
            .retain(|r| !(r.src_ip == ip && r.id == id && r.seq == seq));
    });

    let icmp = build_icmp_echo(ICMP_ECHO_REQUEST, id, seq, b"kui-baremetal-icmp-echo!");
    let send_ms = uptime_ms();
    if !send_ipv4_packet(dst_mac, ip, IP_PROTO_ICMP, &icmp) {
        return None;
    }

    let mut deadline = Deadline::new(400);
    let mut idle = 0u32;

    while !deadline.expired() {
        poll();
        let matched = without_interrupts(|| {
            let mut st = NET.lock();
            let pos = st
                .icmp_replies
                .iter()
                .position(|r| r.src_ip == ip && r.id == id && r.seq == seq)?;
            st.icmp_replies.remove(pos)
        });
        if let Some(reply) = matched {
            let rtt = reply.rx_ms.saturating_sub(send_ms) as u32;
            without_interrupts(|| {
                let mut st = NET.lock();
                st.last_ping_ms = Some(rtt);
                st.last_ping_ip = ip;
            });
            return Some(rtt);
        }
        wait_step(&mut idle);
    }

    None
}

/// Resolves a hostname to an IPv4 address using a real UDP port-53 DNS A-record query.
pub fn dns_lookup(host: &str) -> Option<[u8; 4]> {
    if let Some(ip) = parse_ipv4(host) {
        return Some(ip);
    }

    let (present, src_ip, dns_ip) = without_interrupts(|| {
        let st = NET.lock();
        let dns = if st.dns != [0, 0, 0, 0] {
            st.dns
        } else {
            FALLBACK_DNS
        };
        (st.present, st.ip, dns)
    });
    if !present || src_ip == [0, 0, 0, 0] {
        return None;
    }

    let dst_mac = resolve_next_hop_mac(dns_ip, 300)?;
    let tx_id = DNS_TX_ID.fetch_add(1, Ordering::Relaxed);
    let src_port = next_ephemeral_port();
    let query = build_dns_query(tx_id, host)?;
    let udp = build_udp(src_ip, dns_ip, src_port, DNS_PORT, &query);

    without_interrupts(|| {
        NET.lock()
            .udp_inbox
            .retain(|u| u.dst_port != src_port);
    });

    if !send_ipv4_packet(dst_mac, dns_ip, IP_PROTO_UDP, &udp) {
        return None;
    }

    let mut deadline = Deadline::new(1200);
    let mut retried = false;
    let mut idle = 0u32;

    while !deadline.expired() {
        poll();
        let pkt = without_interrupts(|| {
            let mut st = NET.lock();
            let pos = st.udp_inbox.iter().position(|u| {
                u.src_ip == dns_ip && u.dst_port == src_port && u.src_port == DNS_PORT
            })?;
            st.udp_inbox.remove(pos)
        });
        if let Some(entry) = pkt {
            if let Some(addr) = parse_dns_response(&entry.payload, tx_id) {
                return Some(addr);
            }
        }
        if !retried && deadline.elapsed_ms() >= 550 {
            retried = true;
            let _ = send_ipv4_packet(dst_mac, dns_ip, IP_PROTO_UDP, &udp);
        }
        wait_step(&mut idle);
    }

    None
}

/// Performs an HTTP GET over native TCP to `ip:port`.
pub fn tcp_http_get(ip: [u8; 4], port: u16, host: &str, path: &str) -> Option<String> {
    let present = without_interrupts(|| NET.lock().present);
    if !present {
        return None;
    }
    tcp::http_get(ip, port, host, path)
}

/// Returns a snapshot of current NIC and network stack statistics.
pub fn stats() -> NetStats {
    let link = nic::link_up();
    without_interrupts(|| {
        let st = NET.lock();
        NetStats {
            present: st.present,
            link_up: link,
            mac: st.mac,
            ip: st.ip,
            gateway: st.gateway,
            dns: st.dns,
            // The panel clears the lease on its next tick after link loss.
            dhcp_bound: st.dhcp_bound && (link || adapter_name() != "Intel 8260"),
            rx_packets: st.rx_packets,
            tx_packets: st.tx_packets,
            arp_entries: st.arp_table.len(),
            last_ping_ms: st.last_ping_ms,
            last_ping_ip: st.last_ping_ip,
        }
    })
}

/// Parses a dotted-quad IPv4 string (e.g., `"10.0.2.2"`).
pub fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let trimmed = s.trim();
    let mut out = [0u8; 4];
    let mut count = 0usize;
    for part in trimmed.split('.') {
        if count >= 4 || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out[count] = part.parse::<u8>().ok()?;
        count += 1;
    }
    if count == 4 {
        Some(out)
    } else {
        None
    }
}

/// Formats an IPv4 address as `"a.b.c.d"`.
pub fn format_ipv4(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

/// Formats a 6-byte MAC address as `"aa:bb:cc:dd:ee:ff"`.
pub fn format_mac(mac: [u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}
