//! Cooperative, bounded IPv4 sockets. The desktop network pump drives
//! retransmission and receive queues. No syscall busy-waits for a NIC or peer.
use super::{
    tcp::{build_tcp, TCP_ACK, TCP_FIN, TCP_PSH, TCP_RST, TCP_SYN},
    *,
};
use alloc::sync::{Arc, Weak};
use core::sync::atomic::AtomicU32;
const WINDOW: usize = 16 * 1024;
const MAX_SOCKETS: usize = 64;
const RETRY: u64 = 350;
static SOCKETS: Mutex<Vec<Weak<Mutex<Socket>>>> = Mutex::new(Vec::new());
static SEQ: AtomicU32 = AtomicU32::new(0x67cb5a19);
pub type Handle = Arc<Mutex<Socket>>;
#[derive(Clone, Copy, PartialEq)]
pub struct Address {
    pub ip: [u8; 4],
    pub port: u16,
}
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Connecting,
    Listening,
    SynReceived,
    Open,
    Done,
}
struct Segment {
    seq: u32,
    flags: u8,
    bytes: Vec<u8>,
    last: u64,
    attempts: u8,
}
pub struct Socket {
    stream: bool,
    pub nonblock: bool,
    pub port: u16,
    pub peer: Option<Address>,
    phase: Phase,
    seq: u32,
    ack: u32,
    send: Option<Segment>,
    recv: VecDeque<u8>,
    datagrams: VecDeque<(Address, Vec<u8>)>,
    error: Option<i64>,
    next_arp: u64,
    shutdown: bool,
    backlog: usize,
    pending: VecDeque<Socket>,
}
fn available(list: &[Weak<Mutex<Socket>>], port: u16, stream: bool, skip: Option<&Handle>) -> bool {
    !list.iter().filter_map(Weak::upgrade).any(|s| {
        if skip.is_some_and(|h| Arc::ptr_eq(h, &s)) {
            return false;
        }
        let guard = s.lock();
        guard.port == port && guard.stream == stream
    })
}
pub fn open(stream: bool, nonblock: bool) -> Result<Handle, i64> {
    let mut list = SOCKETS.lock();
    list.retain(|s| s.strong_count() > 0);
    if list.len() >= MAX_SOCKETS {
        return Err(-23);
    }
    // Keep the existing kernel DNS/TCP ephemeral range disjoint.
    // Rotate the starting port so a fresh connection does not immediately
    // reuse a tuple that is still closing on the other end.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    const RANGE: u32 = 65536 - 62000;
    let first = NEXT.fetch_add(1, Ordering::Relaxed) % RANGE;
    let port = (0..RANGE)
        .map(|offset| (62000 + (first + offset) % RANGE) as u16)
        .find(|&p| available(&list, p, stream, None))
        .ok_or(-98i64)?;
    let h = Arc::new(Mutex::new(Socket::new(stream, nonblock, port)));
    list.push(Arc::downgrade(&h));
    Ok(h)
}
pub fn bind(handle: &Handle, addr: Address, uid: u32) -> Result<i64, i64> {
    if addr.ip != [0; 4] && addr.ip != local_ip() {
        return Err(-99);
    }
    let list = SOCKETS.lock();
    let mut sock = handle.lock();
    if sock.peer.is_some() || sock.phase == Phase::Listening {
        return Err(-22);
    }
    if addr.port == 0 {
        return Ok(0);
    }
    // Only the local kui account can serve SSH. Keep all other low ports
    // and the kernel's ephemeral range reserved.
    let ssh = uid == 1000 && sock.stream && addr.port == 22;
    if (addr.port < 1024 && !ssh) || (49152..61000).contains(&addr.port) {
        return Err(-13);
    }
    if !available(&list, addr.port, sock.stream, Some(handle)) {
        return Err(-98);
    }
    sock.port = addr.port;
    Ok(0)
}
fn route(dst: [u8; 4], next_arp: &mut u64) -> Result<[u8; 6], i64> {
    let net = NET.lock();
    if !net.present {
        return Err(-101);
    }
    let hop = if is_same_subnet(dst, net.ip, net.subnet_mask) {
        dst
    } else {
        net.gateway
    };
    if let Some(mac) = net.arp_table.lookup(hop) {
        return Ok(mac);
    }
    if uptime_ms() >= *next_arp {
        *next_arp = uptime_ms() + 200;
        let arp = build_arp_request(net.mac, net.ip, hop);
        drop(net);
        transmit_raw_frame(&arp);
    }
    Err(-11)
}
pub fn accept(
    handle: &Handle,
    nonblock: bool,
    copy: impl FnOnce(Address) -> Result<(), i64>,
) -> Result<Handle, i64> {
    let mut list = SOCKETS.lock();
    list.retain(|w| w.strong_count() > 0);
    if list.len() >= MAX_SOCKETS {
        return Err(-23);
    }
    let mut listener = handle.lock();
    if listener.phase != Phase::Listening {
        return Err(-22);
    }
    let pos = listener
        .pending
        .iter()
        .position(|s| matches!(s.phase, Phase::Open | Phase::Done) && s.error.is_none())
        .ok_or(-11i64)?;
    copy(listener.pending[pos].peer.ok_or(-107i64)?)?;
    let mut child = listener.pending.remove(pos).unwrap();
    child.nonblock = nonblock;
    let h = Arc::new(Mutex::new(child));
    list.push(Arc::downgrade(&h));
    Ok(h)
}
impl Socket {
    fn new(stream: bool, nonblock: bool, port: u16) -> Self {
        Self {
            stream,
            nonblock,
            port,
            peer: None,
            phase: Phase::Idle,
            seq: SEQ
                .fetch_add(69721, Ordering::Relaxed)
                .wrapping_add(uptime_ms() as u32),
            ack: 0,
            send: None,
            recv: VecDeque::new(),
            datagrams: VecDeque::new(),
            error: None,
            next_arp: 0,
            shutdown: false,
            backlog: 0,
            pending: VecDeque::new(),
        }
    }
    pub fn listen(&mut self, n: i32) -> Result<i64, i64> {
        if !self.stream {
            return Err(-95);
        }
        if !matches!(self.phase, Phase::Idle | Phase::Listening) {
            return Err(-22);
        }
        self.phase = Phase::Listening;
        self.backlog = n.clamp(1, 8) as usize;
        Ok(0)
    }
    fn incoming(&mut self) {
        // Pending handshakes are private to the listener until accept. Keep
        // allocation bounded and avoid holding NET while transmitting.
        for s in &mut self.pending {
            s.service()
        }
        self.pending.retain(|s| s.error.is_none());
        while self.pending.len() < self.backlog {
            let syn = {
                let mut net = NET.lock();
                let Some(pos) = net.tcp_inbox.iter().position(|e| {
                    e.hdr.dst_port == self.port
                        && e.hdr.flags & (TCP_SYN | TCP_ACK | TCP_RST | TCP_FIN) == TCP_SYN
                }) else {
                    break;
                };
                net.tcp_inbox.remove(pos).unwrap()
            };
            let peer = Address {
                ip: syn.src_ip,
                port: syn.hdr.src_port,
            };
            if self.pending.iter().any(|s| s.peer == Some(peer)) {
                continue;
            }
            let mut child = Self::new(true, false, self.port);
            child.phase = Phase::SynReceived;
            child.peer = Some(peer);
            child.ack = syn.hdr.seq.wrapping_add(1);
            child.queue(TCP_SYN | TCP_ACK, &[]);
            child.service();
            self.pending.push_back(child);
        }
    }

    pub fn connect(&mut self, addr: Address, retry: bool) -> Result<i64, i64> {
        if addr.port == 0 || addr.ip == [0; 4] {
            return Err(-22);
        }
        if !NET.lock().present {
            return Err(-101);
        }
        if !self.stream {
            if let Some(error) = self.error {
                return Err(error);
            }
            self.peer = Some(addr);
            return Ok(0);
        }
        if self.phase == Phase::Idle {
            self.peer = Some(addr);
            self.phase = Phase::Connecting;
            clear_tcp_segments(addr.ip, addr.port, self.port);
            self.queue(TCP_SYN, &[]);
        }
        self.service();
        if let Some(e) = self.error {
            return Err(e);
        }
        match self.phase {
            Phase::Open if retry => Ok(0),
            Phase::Open => Err(-106),
            Phase::Connecting if self.nonblock => Err(-115),
            Phase::Connecting => Err(-11),
            _ => Err(-107),
        }
    }
    fn emit(&mut self, seq: u32, flags: u8, data: &[u8]) -> Result<(), i64> {
        let peer = self.peer.ok_or(-107i64)?;
        let mac = route(peer.ip, &mut self.next_arp)?;
        let tcp = build_tcp(
            local_ip(),
            peer.ip,
            self.port,
            peer.port,
            seq,
            self.ack,
            flags,
            (WINDOW - self.recv.len()) as u16,
            data,
        );
        send_ipv4_packet(mac, peer.ip, IP_PROTO_TCP, &tcp)
            .then_some(())
            .ok_or(-11)
    }
    fn queue(&mut self, flags: u8, data: &[u8]) {
        let seq = self.seq;
        self.seq = self
            .seq
            .wrapping_add(data.len() as u32 + u32::from(flags & (TCP_FIN | TCP_SYN) != 0));
        self.send = Some(Segment {
            seq,
            flags,
            bytes: data.to_vec(),
            last: 0,
            attempts: 0,
        });
    }
    pub fn write(&mut self, addr: Option<Address>, data: &[u8]) -> Result<i64, i64> {
        if self.shutdown {
            return Err(-32);
        }
        if !self.stream {
            let peer = addr.or(self.peer).ok_or(-89i64)?;
            if peer.port == 0 || peer.ip == [0; 4] {
                return Err(-22);
            }
            let mac = route(peer.ip, &mut self.next_arp)?;
            let packet = build_udp(local_ip(), peer.ip, self.port, peer.port, data);
            return send_ipv4_packet(mac, peer.ip, IP_PROTO_UDP, &packet)
                .then_some(data.len() as i64)
                .ok_or(-11);
        }
        if let Some(e) = self.error {
            return Err(e);
        }
        if self.phase != Phase::Open {
            return Err(-107);
        }
        if self.send.is_some() {
            return Err(-11);
        }
        let n = data.len().min(1400);
        if n != 0 {
            self.queue(TCP_ACK | TCP_PSH, &data[..n]);
            self.service();
        }
        Ok(n as i64)
    }
    pub fn poll(&self, events: i16) -> i16 {
        let readable = !self.datagrams.is_empty() || !self.recv.is_empty()
            || self.pending.iter().any(|child| child.phase == Phase::Open)
            || self.phase == Phase::Done;
        let writable = (!self.stream && !self.shutdown) || (self.phase == Phase::Open && self.send.is_none());
        (if readable {events & 1} else {0}) | (if writable {events & 4} else {0})
            | (if self.error.is_some() {8} else {0}) | (if self.phase == Phase::Done {16} else {0})
    }

    pub fn read(
        &mut self,
        n: usize,
        copy: impl FnOnce(Address, &[u8]) -> Result<(), i64>,
    ) -> Result<i64, i64> {
        if !self.stream {
            if let Some(error) = self.error {
                return Err(error);
            }
            let (src, bytes) = self.datagrams.front().ok_or(-11i64)?;
            let len = n.min(bytes.len());
            copy(*src, &bytes[..len])?;
            self.datagrams.pop_front();
            return Ok(len as i64);
        }
        let peer = self.peer.ok_or(-107i64)?;
        if n == 0 {
            return Ok(0);
        }
        if self.recv.is_empty() {
            if let Some(e) = self.error {
                return Err(e);
            }
            return if self.phase == Phase::Done {
                Ok(0)
            } else {
                Err(-11)
            };
        }
        let len = n.min(self.recv.len());
        copy(peer, &self.recv.make_contiguous()[..len])?;
        self.recv.drain(..len);
        let _ = self.emit(self.seq, TCP_ACK, &[]);
        Ok(len as i64)
    }
    pub fn shutdown(&mut self) -> Result<i64, i64> {
        if self.phase != Phase::Open {
            return Err(-107);
        }
        if self.send.is_some() {
            return Err(-11);
        }
        if !self.shutdown {
            self.shutdown = true;
            self.queue(TCP_FIN | TCP_ACK, &[]);
            self.service();
        }
        Ok(0)
    }
    pub fn is_stream(&self) -> bool {
        self.stream
    }
    pub fn socket_error(&self) -> i32 {
        -self.error.unwrap_or(if self.phase == Phase::Connecting {
            -115
        } else {
            0
        }) as i32
    }
    fn service(&mut self) {
        if self.phase == Phase::Done {
            return;
        }
        if !self.stream {
            let mut net = NET.lock();
            net.udp_inbox.retain_mut(|d| {
                if d.dst_port != self.port {
                    return true;
                }
                let addr = Address {
                    ip: d.src_ip,
                    port: d.src_port,
                };
                if self.datagrams.len() < 16 && self.peer.is_none_or(|p| p == addr) {
                    self.datagrams
                        .push_back((addr, core::mem::take(&mut d.payload)));
                }
                false
            });
            return;
        }
        if self.phase == Phase::Listening {
            self.incoming();
            return;
        }
        let Some(peer) = self.peer else { return };
        while let Some((hdr, data)) = pop_tcp_segment(peer.ip, peer.port, self.port) {
            if hdr.flags & TCP_RST != 0 {
                self.error = Some(if self.phase == Phase::Connecting {
                    -111
                } else {
                    -104
                });
                self.phase = Phase::Done;
                self.send = None;
                return;
            }
            if self.phase == Phase::Connecting {
                if hdr.flags & (TCP_SYN | TCP_ACK) != TCP_SYN | TCP_ACK || hdr.ack != self.seq {
                    continue;
                }
                self.ack = hdr.seq.wrapping_add(1);
                self.phase = Phase::Open;
                self.send = None;
                let _ = self.emit(self.seq, TCP_ACK, &[]);
                continue;
            }
            if self.phase == Phase::SynReceived {
                if hdr.flags & TCP_ACK == 0 || hdr.ack != self.seq || hdr.seq != self.ack {
                    continue;
                }
                self.phase = Phase::Open;
            }
            if hdr.flags & TCP_ACK != 0 && hdr.ack == self.seq {
                self.send = None;
            }
            if !data.is_empty() || hdr.flags & (TCP_FIN | TCP_SYN) != 0 {
                let offset = self.ack.wrapping_sub(hdr.seq) as usize;
                if offset <= data.len() && data.len() - offset <= WINDOW - self.recv.len() {
                    self.recv.extend(&data[offset..]);
                    self.ack = hdr.seq.wrapping_add(data.len() as u32);
                    if hdr.flags & TCP_FIN != 0 {
                        self.ack = self.ack.wrapping_add(1);
                        self.phase = Phase::Done;
                    }
                }
                let _ = self.emit(self.seq, TCP_ACK, &[]);
            }
        }
        if let Some(mut segment) = self.send.take() {
            let now = uptime_ms();
            if segment.attempts == 0 || now.saturating_sub(segment.last) >= RETRY {
                if segment.attempts == 9 {
                    self.error = Some(-110);
                    self.phase = Phase::Done;
                    return;
                }
                segment.last = now;
                segment.attempts += 1;
                let _ = self.emit(segment.seq, segment.flags, &segment.bytes);
            }
            self.send = Some(segment);
        }
    }
}
impl Drop for Socket {
    fn drop(&mut self) {
        if self.stream
            && matches!(self.phase, Phase::Open | Phase::Done)
            && !self.shutdown
            && self.error.is_none()
        {
            let _ = self.emit(self.seq, TCP_ACK | TCP_FIN, &[]);
        }
    }
}
// A queued TCP retransmit or an old UDP socket must never follow the
// next association, even when the new lease has the same address. Leave
// descriptors visible to their owners so poll/read can report ENETDOWN.
#[cfg(feature = "lab-https")]
pub(super) fn retire_wifi_sockets() {
    for handle in SOCKETS.lock().iter().filter_map(Weak::upgrade) {
        let mut socket = handle.lock();
        socket.shutdown = true;
        socket.error = Some(-100);
        socket.phase = Phase::Done;
        socket.send = None;
        socket.recv.clear();
        socket.datagrams.clear();
        for child in &mut socket.pending {
            child.shutdown = true;
        }
        socket.pending.clear();
    }
}

pub fn service() {
    let mut list = SOCKETS.lock();
    list.retain(|w| {
        if let Some(s) = w.upgrade() {
            s.lock().service();
            true
        } else {
            false
        }
    });
}
