//! IPv4 network stack and HTTP client tests against an independent simulated peer.
#![allow(dead_code)]
extern crate alloc;

#[path = "../../kernel/src/arch/xenon/net.rs"]
mod net;
#[path = "../../kernel/src/arch/xenon/http.rs"]
mod http;

use net::{Ipv4, Mac, NetEvent, NetworkStack, TcpState};

const OUR_MAC: Mac = [0x88, 0x9f, 0xfa, 0x12, 0x34, 0x56];
const GW_MAC: Mac = [0x02, 0x00, 0x00, 0x00, 0x00, 0x01];
const GW_IP: Ipv4 = [192, 168, 1, 1];
const CLIENT_IP: Ipv4 = [192, 168, 1, 77];

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn put_be16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_be_bytes());
}
fn put_be32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

fn sum_words(b: &[u8]) -> u32 {
    let mut s = 0u32;
    for (i, &v) in b.iter().enumerate() {
        if i % 2 == 0 {
            s += u32::from(v) << 8;
        } else {
            s += u32::from(v);
        }
    }
    while s >> 16 != 0 {
        s = (s & 0xffff) + (s >> 16);
    }
    s
}

fn ip_checksum(h: &[u8]) -> u16 {
    !(sum_words(h) as u16)
}

fn tcp_csum(src: Ipv4, dst: Ipv4, seg: &[u8]) -> u16 {
    let mut pseudo = Vec::new();
    pseudo.extend_from_slice(&src);
    pseudo.extend_from_slice(&dst);
    pseudo.push(0);
    pseudo.push(6);
    pseudo.extend_from_slice(&(seg.len() as u16).to_be_bytes());
    pseudo.extend_from_slice(seg);
    !(sum_words(&pseudo) as u16)
}

fn wrap_ip(src_mac: Mac, dst_mac: Mac, src_ip: Ipv4, dst_ip: Ipv4, proto: u8, payload: &[u8]) -> Vec<u8> {
    let mut ip = vec![0u8; 20 + payload.len()];
    ip[0] = 0x45;
    put_be16(&mut ip, 2, (20 + payload.len()) as u16);
    ip[8] = 64;
    ip[9] = proto;
    ip[12..16].copy_from_slice(&src_ip);
    ip[16..20].copy_from_slice(&dst_ip);
    let cs = ip_checksum(&ip[..20]);
    put_be16(&mut ip, 10, cs);
    ip[20..].copy_from_slice(payload);
    let mut f = Vec::with_capacity(14 + ip.len());
    f.extend_from_slice(&dst_mac);
    f.extend_from_slice(&src_mac);
    f.extend_from_slice(&0x0800u16.to_be_bytes());
    f.extend_from_slice(&ip);
    f
}

fn make_arp(dst_mac: Mac, src_mac: Mac, oper: u16, sha: Mac, spa: Ipv4, tha: Mac, tpa: Ipv4) -> Vec<u8> {
    let mut f = vec![0u8; 42];
    f[..6].copy_from_slice(&dst_mac);
    f[6..12].copy_from_slice(&src_mac);
    put_be16(&mut f, 12, 0x0806);
    put_be16(&mut f, 14, 1);
    put_be16(&mut f, 16, 0x0800);
    f[18] = 6;
    f[19] = 4;
    put_be16(&mut f, 20, oper);
    f[22..28].copy_from_slice(&sha);
    f[28..32].copy_from_slice(&spa);
    f[32..38].copy_from_slice(&tha);
    f[38..42].copy_from_slice(&tpa);
    f
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn extract_test_qname(mut p: &[u8]) -> String {
    let mut parts = Vec::new();
    while !p.is_empty() && p[0] != 0 {
        let n = p[0] as usize;
        if 1 + n > p.len() {
            break;
        }
        parts.push(String::from_utf8_lossy(&p[1..1 + n]).into_owned());
        p = &p[1 + n..];
    }
    parts.join(".")
}

fn sample_openui_doc() -> String {
    let mut refs = Vec::new();
    let mut body = String::new();
    for i in 0..30 {
        refs.push(format!("r{i}"));
        body.push_str(&format!("r{i} = Row([Text(\"Row {i}: measured temperature {}.{} C across Wi-Fi sensor nominal reading {i}\", \"muted\")])\n", i % 35, i % 10));
    }
    format!("root = Window(\"Wi-Fi OpenUI Panel\", 640, 480, [{}])\n{body}", refs.join(", "))
}

fn sample_http_response() -> Vec<u8> {
    let doc = sample_openui_doc();
    let body = doc.as_bytes();
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

struct SentChunk {
    offset: usize,
    data: Vec<u8>,
    sent_ms: u64,
    retries: u8,
}

struct SimPeer {
    out: Vec<Vec<u8>>,
    dhcp_mode: u8, // 0 normal, 1 silent, 2 nak, 3 other subnet offer
    cli_port: u16,
    srv_established: bool,
    srv_isn: u32,
    srv_rcv_nxt: u32,
    srv_request: Vec<u8>,
    srv_response: Vec<u8>,
    srv_acked_off: usize, // bytes of response acknowledged by client
    srv_sent: Vec<SentChunk>,
    srv_drop_once: std::collections::BTreeSet<usize>,
    srv_send_ordinal: usize,
    srv_retx_count: usize,
    srv_fin_sent: bool,
    now_ms: u64,
}

impl SimPeer {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            dhcp_mode: 0,
            cli_port: 0,
            srv_established: false,
            srv_isn: 0x1234_0000,
            srv_rcv_nxt: 0,
            srv_request: Vec::new(),
            srv_response: Vec::new(),
            srv_acked_off: 0,
            srv_sent: Vec::new(),
            srv_drop_once: [2usize, 5, 9].into_iter().collect(),
            srv_send_ordinal: 0,
            srv_retx_count: 0,
            srv_fin_sent: false,
            now_ms: 0,
        }
    }

    fn srv_next_seq(&self, offset: usize) -> u32 {
        self.srv_isn.wrapping_add(1).wrapping_add(offset as u32)
    }

    fn push_udp_ip(&mut self, src_ip: Ipv4, sport: u16, dst_ip: Ipv4, dport: u16, data: &[u8]) {
        let mut u = vec![0u8; 8 + data.len()];
        put_be16(&mut u, 0, sport);
        put_be16(&mut u, 2, dport);
        put_be16(&mut u, 4, (8 + data.len()) as u16);
        u[8..].copy_from_slice(data);
        self.out.push(wrap_ip(GW_MAC, OUR_MAC, src_ip, dst_ip, 17, &u));
    }

    fn send_tcp(&mut self, seq: u32, ack: u32, flags: u8, data: &[u8]) {
        let mut seg = vec![0u8; 20 + data.len()];
        put_be16(&mut seg, 0, 8080);
        put_be16(&mut seg, 2, self.cli_port);
        put_be32(&mut seg, 4, seq);
        put_be32(&mut seg, 8, ack);
        seg[12] = 5 << 4;
        seg[13] = flags;
        put_be16(&mut seg, 14, 65535);
        seg[20..].copy_from_slice(data);
        let cs = tcp_csum(GW_IP, CLIENT_IP, &seg);
        put_be16(&mut seg, 16, cs);
        self.out.push(wrap_ip(GW_MAC, OUR_MAC, GW_IP, CLIENT_IP, 6, &seg));
    }

    fn handle_frame(&mut self, f: &[u8]) {
        if f.len() < 14 {
            return;
        }
        let et = be16(&f[12..14]);
        if et == 0x0806 {
            if f.len() >= 42 && be16(&f[20..22]) == 1 {
                let tpa: Ipv4 = f[38..42].try_into().unwrap();
                if tpa == GW_IP {
                    let sha: Mac = f[22..28].try_into().unwrap();
                    let spa: Ipv4 = f[28..32].try_into().unwrap();
                    self.out.push(make_arp(sha, GW_MAC, 2, GW_MAC, GW_IP, sha, spa));
                }
            }
            return;
        }
        if et != 0x0800 || f.len() < 34 {
            return;
        }
        let ip = &f[14..];
        let ihl = ((ip[0] & 0xf) as usize) * 4;
        let total = be16(&ip[2..4]) as usize;
        if total < ihl || 14 + total > f.len() {
            return;
        }
        let src_ip: Ipv4 = ip[12..16].try_into().unwrap();
        let seg = &ip[ihl..total];
        match ip[9] {
            17 => {
                if seg.len() < 8 {
                    return;
                }
                let sport = be16(&seg[0..2]);
                let dport = be16(&seg[2..4]);
                let body = &seg[8..];
                if dport == 67 {
                    if body.len() < 240 || body[236..240] != [99, 130, 83, 99] || self.dhcp_mode == 1 {
                        return;
                    }
                    // Find option 53 properly (skip fixed 236+cookie).
                    let mut p = 240usize;
                    let mut mtype = 0u8;
                    while p < body.len() && body[p] != 255 {
                        let code = body[p];
                        if code == 0 { p += 1; continue; }
                        if p + 1 >= body.len() { break; }
                        let l = body[p + 1] as usize;
                        if code == 53 && l == 1 && p + 2 < body.len() { mtype = body[p + 2]; }
                        p += 2 + l;
                    }
                    if mtype == 3 && self.dhcp_mode == 2 {
                        let mut d = vec![0u8; 240];
                        d[0] = 2;
                        d[1] = 1;
                        d[2] = 6;
                        d[4..8].copy_from_slice(&body[4..8]);
                        d[236..240].copy_from_slice(&[99, 130, 83, 99]);
                        d.extend_from_slice(&[53, 1, 6, 255]);
                        self.push_udp_ip(GW_IP, 67, [255, 255, 255, 255], 68, &d);
                        return;
                    }
                    if mtype == 1 || mtype == 3 {
                        let offered: Ipv4 = if self.dhcp_mode == 3 { [10, 0, 0, 99] } else { CLIENT_IP };
                        let msg = if mtype == 1 { 2u8 } else { 5u8 };
                        let mut d = vec![0u8; 236];
                        d[0] = 2;
                        d[1] = 1;
                        d[2] = 6;
                        d[4..8].copy_from_slice(&body[4..8]);
                        d[16..20].copy_from_slice(&offered);
                        d[28..34].copy_from_slice(&OUR_MAC);
                        d.extend_from_slice(&[99, 130, 83, 99]);
                        d.extend_from_slice(&[53, 1, msg, 1, 4, 255, 255, 255, 0, 3, 4]);
                        d.extend_from_slice(&GW_IP);
                        d.extend_from_slice(&[6, 4]);
                        d.extend_from_slice(&GW_IP);
                        d.extend_from_slice(&[54, 4]);
                        d.extend_from_slice(&GW_IP);
                        d.extend_from_slice(&[51, 4, 0, 0, 0, 120]);
                        d.push(255);
                        self.push_udp_ip(GW_IP, 67, [255, 255, 255, 255], 68, &d);
                    }
                } else if dport == 53 {
                    let id = be16(body);
                    let mut q_end = 12;
                    while q_end < body.len() && body[q_end] != 0 {
                        q_end += 1 + body[q_end] as usize;
                    }
                    if q_end + 5 > body.len() {
                        return;
                    }
                    let name = extract_test_qname(&body[12..q_end]);
                    let is_ok = name == "openui.example";
                    let mut r = Vec::new();
                    r.extend_from_slice(&id.to_be_bytes());
                    r.extend_from_slice(&if is_ok { 0x8180u16 } else { 0x8183u16 }.to_be_bytes());
                    r.extend_from_slice(&1u16.to_be_bytes());
                    r.extend_from_slice(&(if is_ok { 1u16 } else { 0u16 }).to_be_bytes());
                    r.extend_from_slice(&[0u8; 4]);
                    r.extend_from_slice(&body[12..q_end + 5]);
                    if is_ok {
                        r.extend_from_slice(&[0xc0, 0x0c]);
                        r.extend_from_slice(&1u16.to_be_bytes());
                        r.extend_from_slice(&1u16.to_be_bytes());
                        r.extend_from_slice(&60u32.to_be_bytes());
                        r.extend_from_slice(&4u16.to_be_bytes());
                        r.extend_from_slice(&[192, 168, 1, 42]);
                    }
                    self.push_udp_ip(GW_IP, 53, src_ip, sport, &r);
                }
            }
            1 => {
                if seg.len() >= 8 && seg[0] == 8 && seg[1] == 0 {
                    let mut r = seg.to_vec();
                    r[0] = 0;
                    put_be16(&mut r, 2, 0);
                    let cs = ip_checksum(&r);
                    put_be16(&mut r, 2, cs);
                    self.out.push(wrap_ip(GW_MAC, OUR_MAC, GW_IP, src_ip, 1, &r));
                }
            }
            6 => {
                if seg.len() < 20 {
                    return;
                }
                let sport = be16(&seg[0..2]);
                let dport = be16(&seg[2..4]);
                let seq = be32(&seg[4..8]);
                let ack = be32(&seg[8..12]);
                let flags = seg[13];
                let doff = ((seg[12] >> 4) as usize) * 4;
                let data = &seg[doff.min(seg.len())..];

                if dport == 8081 {
                    // Refused port -> RST|ACK.
                    let mut rs = vec![0u8; 20];
                    put_be16(&mut rs, 0, dport);
                    put_be16(&mut rs, 2, sport);
                    put_be32(&mut rs, 4, seq.wrapping_add(1 + data.len() as u32));
                    put_be32(&mut rs, 8, ack);
                    rs[12] = 5 << 4;
                    rs[13] = 0x14;
                    let cs = tcp_csum(GW_IP, src_ip, &rs);
                    put_be16(&mut rs, 16, cs);
                    self.out.push(wrap_ip(GW_MAC, OUR_MAC, GW_IP, src_ip, 6, &rs));
                    return;
                }
                if dport != 8080 {
                    return;
                }
                self.cli_port = sport;

                if flags & 0x02 != 0 && !self.srv_established {
                    self.srv_established = true;
                    self.srv_isn = 0x1234_0000;
                    self.srv_rcv_nxt = seq.wrapping_add(1);
                    self.srv_request.clear();
                    self.srv_response.clear();
                    self.srv_acked_off = 0;
                    self.srv_sent.clear();
                    self.srv_send_ordinal = 0;
                    self.srv_fin_sent = false;
                    self.send_tcp(self.srv_isn, self.srv_rcv_nxt, 0x12, &[]);
                    return;
                }
                if !self.srv_established {
                    return;
                }

                if flags & 0x10 != 0 {
                    let base = self.srv_isn.wrapping_add(1);
                    let acked = (ack.wrapping_sub(base) as i32).max(0) as usize;
                    if acked <= self.srv_response.len() && acked >= self.srv_acked_off {
                        self.srv_acked_off = acked;
                    }
                    self.srv_sent.retain(|s| s.offset + s.data.len() > self.srv_acked_off);
                }

                if !data.is_empty() {
                    if seq == self.srv_rcv_nxt {
                        self.srv_request.extend_from_slice(data);
                        self.srv_rcv_nxt = self.srv_rcv_nxt.wrapping_add(data.len() as u32);
                    }
                    self.send_tcp(self.srv_next_seq(self.srv_acked_off), self.srv_rcv_nxt, 0x10, &[]);
                }
                if flags & 0x01 != 0 && seq.wrapping_add(data.len() as u32) == self.srv_rcv_nxt {
                    self.srv_rcv_nxt = self.srv_rcv_nxt.wrapping_add(1);
                    self.send_tcp(self.srv_next_seq(self.srv_acked_off), self.srv_rcv_nxt, 0x10, &[]);
                }
                if self.srv_response.is_empty() && find_subslice(&self.srv_request, b"\r\n\r\n").is_some() {
                    self.srv_response = sample_http_response();
                }
            }
            _ => {}
        }
    }

    fn pump(&mut self, advance_ms: u64, drop_data: bool) {
        self.now_ms += advance_ms;
        if self.srv_response.is_empty() {
            return;
        }
        // Retransmit timed-out unacked chunks.
        let mut to_retx: Vec<(u32, Vec<u8>)> = Vec::new();
        let base_seq = self.srv_isn.wrapping_add(1);
        for s in self.srv_sent.iter_mut() {
            if self.now_ms.saturating_sub(s.sent_ms) >= 500 {
                s.sent_ms = self.now_ms;
                s.retries += 1;
                self.srv_retx_count += 1;
                to_retx.push((base_seq.wrapping_add(s.offset as u32), s.data.clone()));
            }
        }
        for (seq, data) in to_retx {
            self.send_tcp(seq, self.srv_rcv_nxt, 0x18, &data);
        }

        // Compute contiguous bytes already sent beyond acked_off.
        let mut covered = self.srv_acked_off;
        loop {
            let next = self.srv_sent.iter().find(|s| s.offset == covered);
            match next {
                Some(s) => covered += s.data.len(),
                None => break,
            }
        }

        let mut sent_this_pump = 0;
        while covered < self.srv_response.len() && sent_this_pump < 3 {
            let outstanding: usize = self.srv_sent.iter().map(|s| s.data.len()).sum();
            if outstanding >= 8 * 1024 {
                break;
            }
            let take = (self.srv_response.len() - covered).min(1200);
            let offset = covered;
            let data = self.srv_response[offset..offset + take].to_vec();
            let seq = self.srv_next_seq(offset);
            self.srv_send_ordinal += 1;
            let drop_it = drop_data && self.srv_drop_once.remove(&self.srv_send_ordinal);
            self.srv_sent.push(SentChunk { offset, data: data.clone(), sent_ms: self.now_ms, retries: 0 });
            if !drop_it {
                self.send_tcp(seq, self.srv_rcv_nxt, 0x18, &data);
            }
            covered += take;
            sent_this_pump += 1;
        }

        // Server sends FIN once all response bytes acked.
        if self.srv_acked_off >= self.srv_response.len() && self.srv_sent.is_empty() && !self.srv_fin_sent {
            self.srv_fin_sent = true;
            self.send_tcp(self.srv_next_seq(self.srv_acked_off), self.srv_rcv_nxt, 0x11, &[]);
        }
    }
}

fn pump_all(stack: &mut NetworkStack, peer: &mut SimPeer, tx: &mut Vec<Vec<u8>>, steps: usize, step_ms: u64, now_ms: &mut u64, drop_data: bool) -> Vec<NetEvent> {
    let mut events = Vec::new();
    for _step_i in 0..steps {

        for f in peer.out.drain(..) {
            stack.on_ethernet(&f, *now_ms, tx);
        }
        stack.tick(*now_ms, tx);
        events.extend(stack.drain_events());
        let frames = std::mem::take(tx);
        for f in &frames {
            peer.handle_frame(f);
        }
        peer.pump(step_ms, drop_data);
        for f in peer.out.drain(..) {
            stack.on_ethernet(&f, *now_ms, tx);
        }
        stack.tick(*now_ms, tx);
        events.extend(stack.drain_events());
        let frames2 = std::mem::take(tx);
        for f in &frames2 {
            peer.handle_frame(f);
        }
        *now_ms += step_ms;
    }
    events
}

#[test]
fn ipv4_and_url_parsers_strict() {
    assert_eq!(net::parse_ipv4("192.168.1.77"), Some([192, 168, 1, 77]));
    assert_eq!(net::parse_ipv4("256.1.1.1"), None);
    assert_eq!(net::parse_ipv4("1.2.3"), None);
    assert_eq!(net::parse_ipv4("1.2.3.4.5"), None);

    let u = http::parse_http_url("http://192.168.1.42:8080/api/openui").unwrap();
    assert_eq!(u.ip_literal, Some([192, 168, 1, 42]));
    assert_eq!(u.port, 8080);
    assert_eq!(u.path, "/api/openui");
    assert_eq!(u.host_header, "192.168.1.42:8080");
    let request = String::from_utf8(http::build_http_get(&u)).unwrap();
    assert!(request.contains("Host: 192.168.1.42:8080\r\n"));
    assert!(request.contains(concat!("User-Agent: kui-xbox/", env!("CARGO_PKG_VERSION"), "\r\n")));

    let u2 = http::parse_http_url("http://openui.example/hello").unwrap();
    assert_eq!(u2.ip_literal, None);
    assert_eq!(u2.port, 80);
    assert_eq!(u2.path, "/hello");
    assert!(http::parse_http_url("https://openui.example/").is_err());
    assert!(http::parse_http_url("http://host:99999/").is_err());
}

#[test]
fn dhcp_arp_icmp_and_dns_work_together() {
    let mut stack = NetworkStack::new(OUR_MAC, 0x1234);
    let mut peer = SimPeer::new();
    let mut tx = Vec::new();
    let mut now = 1000u64;

    stack.dhcp_start(now, &mut tx);
    let evs = pump_all(&mut stack, &mut peer, &mut tx, 30, 20, &mut now, false);
    assert!(evs.iter().any(|e| matches!(e, NetEvent::DhcpBound)), "DHCP did not bind: {evs:?}");
    assert_eq!(stack.ip, CLIENT_IP);
    assert_eq!(stack.netmask, [255, 255, 255, 0]);
    assert_eq!(stack.gateway, GW_IP);
    assert_eq!(stack.dns, GW_IP);

    // ICMP ping to gateway.
    assert!(stack.start_ping(GW_IP, now, &mut tx));
    let evs = pump_all(&mut stack, &mut peer, &mut tx, 20, 10, &mut now, false);
    assert!(evs.iter().any(|e| matches!(e, NetEvent::PingReply { from, rtt_ms } if *from == GW_IP && *rtt_ms < 1000)), "ping failed: {evs:?}");

    // DNS query resolves via compressed pointer answer.
    let token = stack.dns_query("openui.example", now, &mut tx);
    let evs = pump_all(&mut stack, &mut peer, &mut tx, 30, 20, &mut now, false);
    assert!(evs.iter().any(|e| matches!(e, NetEvent::DnsResolved { token: t, result: Ok(ip) } if *t == token && *ip == [192, 168, 1, 42])), "DNS failed: {evs:?}");

    // NXDOMAIN reported cleanly.
    let t2 = stack.dns_query("nxdomain.example", now, &mut tx);
    let evs = pump_all(&mut stack, &mut peer, &mut tx, 20, 20, &mut now, false);
    assert!(evs.iter().any(|e| matches!(e, NetEvent::DnsResolved { token: t, result: Err(_) } if *t == t2)));

    // Lease renewal at T1 (lease = 120s -> T1 = 60s).
    peer.dhcp_mode = 0;
    now += 61_000;
    stack.tick(now, &mut tx);
    let evs = pump_all(&mut stack, &mut peer, &mut tx, 20, 20, &mut now, false);
    assert!(evs.iter().any(|e| matches!(e, NetEvent::DhcpBound)), "lease renewal failed: {evs:?}");
    assert_eq!(stack.ip, CLIENT_IP);
}

#[test]
fn dhcp_timeout_and_nak_are_reported() {
    let mut stack = NetworkStack::new(OUR_MAC, 7);
    let mut peer = SimPeer::new();
    peer.dhcp_mode = 1; // silent server
    let mut tx = Vec::new();
    let mut now = 0u64;
    stack.dhcp_start(now, &mut tx);
    let evs = pump_all(&mut stack, &mut peer, &mut tx, 600, 100, &mut now, false);
    assert!(evs.iter().any(|e| matches!(e, NetEvent::DhcpFailed(_))), "expected DHCP failure: {evs:?}");

    let mut stack2 = NetworkStack::new(OUR_MAC, 9);
    let mut peer2 = SimPeer::new();
    peer2.dhcp_mode = 2; // NAK to request
    let mut tx2 = Vec::new();
    stack2.dhcp_start(now, &mut tx2);
    let evs2 = pump_all(&mut stack2, &mut peer2, &mut tx2, 30, 20, &mut now, false);
    assert!(evs2.iter().any(|e| matches!(e, NetEvent::DhcpFailed(_))));
}

#[test]
fn tcp_http_download_with_packet_loss_and_parse_into_openui_ast() {
    let mut stack = NetworkStack::new(OUR_MAC, 0xbeef);
    let mut peer = SimPeer::new();
    let mut tx = Vec::new();
    let mut now = 10_000u64;

    stack.dhcp_start(now, &mut tx);
    pump_all(&mut stack, &mut peer, &mut tx, 30, 20, &mut now, false);
    assert_eq!(stack.ip, CLIENT_IP);

    // Refused port 8081 -> TcpFailed("connection refused").
    let rid = stack.tcp_connect(GW_IP, 8081, now, &mut tx).unwrap();
    let evs = pump_all(&mut stack, &mut peer, &mut tx, 20, 20, &mut now, false);
    assert!(evs.iter().any(|e| matches!(e, NetEvent::TcpFailed(id, _) if *id == rid)), "expected refused connection: {evs:?}");

    // Real OpenUI HTTP download on port 8080 with simulated dropped TCP segments.
    let id = stack.tcp_connect(GW_IP, 8080, now, &mut tx).unwrap();
    let url = http::parse_http_url("http://192.168.1.1:8080/api/openui").unwrap();
    assert!(stack.tcp_send(id, &http::build_http_get(&url), now, &mut tx));

    let mut resp = http::HttpResponse::new(256 * 1024);
    let mut finished = false;
    let mut closed = false;
    for _step in 0..4000 {
        let evs = pump_all(&mut stack, &mut peer, &mut tx, 1, 20, &mut now, _step < 2000);
        for e in evs {
            match e {
                NetEvent::TcpEof(i) if i == id => {
                    resp.finish_eof();
                    finished = true;
                }
                NetEvent::TcpClosed(i) if i == id => {
                    closed = true;
                }
                NetEvent::TcpFailed(i, why) if i == id => panic!("TCP failed unexpectedly: {why}"),
                _ => {}
            }
        }
        let more = stack.tcp_read(id);
        if !more.is_empty() {
            resp.feed(&more);
        }
        if resp.is_complete() {
            finished = true;
        }
        if finished && closed {
            break;
        }
    }

    assert!(finished, "HTTP response did not complete (status={} err={:?} state={:?})", resp.status(), resp.error(), stack.tcp_state(id));
    assert!(closed, "TCP did not close cleanly after FIN (state={:?})", stack.tcp_state(id));
    assert_eq!(stack.tcp_state(id), TcpState::Closed);
    assert!(peer.srv_retx_count > 0, "test was supposed to exercise retransmissions");
    assert!(resp.is_ok(), "HTTP status not 200: {} err {:?}", resp.status(), resp.error());
    let body = resp.into_body();
    assert_eq!(String::from_utf8(body.clone()).unwrap(), sample_openui_doc());

    // Prove the fetched bytes are a valid OpenUI program in kui's real parser.
    let mut parser = openui_core::StreamingParser::new();
    let text = String::from_utf8(body).unwrap();
    parser.push_chunk(&text).unwrap();
    parser.finish().unwrap();
    assert!(parser.program.statements.len() >= 30, "expected >=30 OpenUI statements, got {}", parser.program.statements.len());
}

#[test]
fn http_response_parser_chunked_content_length_and_eof() {
    let body = b"Hello OpenUI chunked world! This payload is decoded across tiny fragments.";
    let mut wire = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    wire.extend_from_slice(b"10;ext=abc\r\n");
    wire.extend_from_slice(&body[..16]);
    wire.extend_from_slice(b"\r\n8\r\n");
    wire.extend_from_slice(&body[16..24]);
    wire.extend_from_slice(b"\r\n");
    let rest = body.len() - 24;
    wire.extend_from_slice(format!("{rest:x}\r\n").as_bytes());
    wire.extend_from_slice(&body[24..]);
    wire.extend_from_slice(b"\r\n0\r\nX-Trailer: 1\r\n\r\n");

    // Feed one byte at a time (hardest fragmentation pattern).
    let mut p = http::HttpResponse::new(4096);
    for &b in &wire {
        p.feed(&[b]);
    }
    assert!(p.is_complete());
    assert!(p.is_ok());
    assert_eq!(p.into_body(), body.to_vec());

    // Content-Length without chunked.
    let cl = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
    let mut raw = cl.into_bytes();
    raw.extend_from_slice(body);
    raw.extend_from_slice(b"extra bytes after CL");
    let mut p2 = http::HttpResponse::new(4096);
    p2.feed(&raw);
    assert!(p2.is_complete());
    assert_eq!(p2.into_body(), body.to_vec());

    // EOF-delimited.
    let mut p3 = http::HttpResponse::new(4096);
    p3.feed(b"HTTP/1.0 200 OK\r\n\r\nstreamed until close");
    assert!(!p3.is_complete());
    p3.finish_eof();
    assert!(p3.is_complete());
    assert_eq!(p3.into_body(), b"streamed until close".to_vec());

    // 404 and oversized body and truncated CL.
    let mut p4 = http::HttpResponse::new(4096);
    p4.feed(b"HTTP/1.1 404 Not Found\r\nContent-Length: 3\r\n\r\nno!");
    assert!(p4.is_complete() && !p4.is_ok());
    assert_eq!(p4.status(), 404);

    let mut p5 = http::HttpResponse::new(64);
    p5.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n");
    assert!(p5.error().is_some());

    let mut p6 = http::HttpResponse::new(4096);
    p6.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\ntoo short");
    p6.finish_eof();
    assert!(!p6.is_complete());
    assert!(p6.error().is_some());
}

#[test]
fn malformed_and_truncated_frames_never_panic() {
    let mut stack = NetworkStack::new(OUR_MAC, 0x5555);
    let mut tx = Vec::new();
    stack.dhcp_start(0, &mut tx);
    tx.clear();
    let _ = stack.tcp_connect(GW_IP, 8080, 0, &mut tx);
    let mut seed = 0xdead_beef_u64;
    for i in 0..20_000u32 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let len = (seed as usize) % 1600;
        let mut f = vec![0u8; len];
        for b in f.iter_mut() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *b = seed as u8;
        }
        if len >= 14 && i % 3 == 0 {
            f[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
        } else if len >= 14 && i % 3 == 1 {
            f[12..14].copy_from_slice(&0x0806u16.to_be_bytes());
        }
        stack.on_ethernet(&f, u64::from(i) * 10, &mut tx);
        stack.tick(u64::from(i) * 10, &mut tx);
        tx.clear();
        let _ = stack.drain_events();
    }
}

#[test]
fn packet_layouts_preserve_xenon_options_and_checksums() {
    let mut stack = NetworkStack::new(OUR_MAC, 0x1234);
    let mut tx = Vec::new();
    stack.dhcp_start(0, &mut tx);
    let discover = tx.pop().unwrap();
    // DHCP has zero identification/flags, and the BOOTP broadcast bit is set.
    assert_eq!(&discover[18..22], &[0; 4]);
    assert_eq!(&discover[34..38], &[0, 68, 0, 67]);
    assert_eq!(&discover[52..54], &[0x80, 0]);
    assert_eq!(ip_checksum(&discover[14..34]), 0);

    stack.ip = CLIENT_IP;
    stack.netmask = [255, 255, 255, 0];
    assert!(stack.start_ping(GW_IP, 1, &mut tx));
    assert_eq!(
        tx.pop().unwrap(),
        make_arp([255; 6], OUR_MAC, 1, OUR_MAC, CLIENT_IP, [0; 6], GW_IP)
    );
    let arp = make_arp(OUR_MAC, GW_MAC, 2, GW_MAC, GW_IP, OUR_MAC, CLIENT_IP);
    stack.on_ethernet(&arp, 2, &mut tx);
    let ping = tx.pop().unwrap();
    assert_eq!(&ping[18..22], &[0x12, 0x34, 0x40, 0]);
    assert_eq!(ip_checksum(&ping[14..34]), 0);
    assert_eq!(ip_checksum(&ping[34..]), 0);
    assert_eq!(&ping[42..], &(1u8..=24).collect::<Vec<_>>());

    stack.tcp_connect(GW_IP, 80, 3, &mut tx).unwrap();
    let syn = tx.pop().unwrap();
    // This stack sends a plain 20-byte SYN. The PCI client advertises MSS.
    assert_eq!(syn.len(), 14 + 20 + 20);
    assert_eq!(&syn[46..48], &[0x50, 0x02]);
    assert_eq!(tcp_csum(CLIENT_IP, GW_IP, &syn[34..]), 0);
}

#[test]
fn vlan_udp_ignores_padding_but_rejects_corrupted_payload() {
    let mut stack = NetworkStack::new(OUR_MAC, 42);
    stack.ip = CLIENT_IP;
    let slot = stack.udp_open(4242).unwrap();
    let mut tx = Vec::new();
    let mut udp = vec![0, 53, 0x10, 0x92, 0, 11, 0, 0, 1, 2, 3];
    let mut pseudo = Vec::from(GW_IP);
    pseudo.extend_from_slice(&CLIENT_IP);
    pseudo.extend_from_slice(&[0, 17, 0, 11]);
    pseudo.extend_from_slice(&udp);
    put_be16(&mut udp, 6, ip_checksum(&pseudo));
    udp.extend_from_slice(&[88, 99]);
    let mut frame = wrap_ip(GW_MAC, OUR_MAC, GW_IP, CLIENT_IP, 17, &udp);
    frame.splice(12..12, [0x81, 0, 0, 42]);
    frame.extend_from_slice(&[0; 16]);
    stack.on_ethernet(&frame, 0, &mut tx);
    assert_eq!(stack.udp_recv(slot), Some((GW_IP, 53, vec![1, 2, 3])));
    frame[18 + 20 + 8] ^= 1;
    stack.on_ethernet(&frame, 1, &mut tx);
    assert!(stack.udp_recv(slot).is_none());
}
