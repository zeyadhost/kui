// SPDX-License-Identifier: MIT
//! Single boot-CPU session. No global NIC, socket descriptors, or task switch.
//! The port can hold one frame in each direction. The driver polls the RX
//! ring during synchronous TX and queues at most sixteen verified replies.
use super::{firmware::Result, ipv4::DhcpMessage, timing::HttpsDeadline, Log, Timer};
use alloc::{vec, vec::Vec};
use core::{ffi::c_void, slice};
use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet},
    socket::{dns, tcp},
    wire::{DnsQueryType, EthernetAddress, IpAddress, IpCidr, Ipv4Address},
};
use zeroize::Zeroizing;

pub trait Link {
    fn send(&mut self, frame: &[u8], deadline: HttpsDeadline) -> Result<()>;
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize>;
}
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::time::Instant;

const MTU: usize = 1514;
pub struct Slot {
    pub data: [u8; MTU],
    pub len: usize,
}
impl Slot {
    pub const fn empty() -> Self {
        Self {
            data: [0; MTU],
            len: 0,
        }
    }
}
pub struct Port {
    pub rx: Slot,
    pub tx: Slot,
}
pub struct Rx<'a>(&'a mut Slot);
pub struct Tx<'a>(&'a mut Slot);
impl RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        let n = core::mem::take(&mut self.0.len);
        f(&self.0.data[..n])
    }
}
impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let r = f(&mut self.0.data[..len]);
        self.0.len = len;
        r
    }
}
impl Device for Port {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;
    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        if self.rx.len == 0 || self.tx.len != 0 {
            return None;
        }
        Some((Rx(&mut self.rx), Tx(&mut self.tx)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        (self.tx.len == 0).then_some(Tx(&mut self.tx))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = MTU;
        caps.max_burst_size = Some(1);
        caps
    }
}

use super::vault::{Vault, HOST};
const ROOTS: &[u8] = include_bytes!(concat!(env!("LAB_TLS_DIR"), "/roots.der"));

struct Session<'a> {
    link: &'a mut dyn Link,
    port: Port,
    iface: Interface,
    sockets: SocketSet<'static>,
    tcp: SocketHandle,
    timer: Timer,
    deadline: HttpsDeadline,
    left: usize,
    error: Option<&'static str>,
}
impl Session<'_> {
    fn pump(&mut self) -> Result<()> {
        let elapsed = self.deadline.elapsed_us(self.timer.now())? / 1000;
        if self.left == 0 {
            return Err("HTTPS boot deadline");
        }
        self.left -= 1;
        if self.port.rx.len == 0 {
            self.port.rx.len = self.link.recv(&mut self.port.rx.data)?;
        }
        self.iface.poll(
            Instant::from_millis(elapsed as i64),
            &mut self.port,
            &mut self.sockets,
        );
        let len = core::mem::take(&mut self.port.tx.len);
        if len != 0 {
            self.link.send(&self.port.tx.data[..len], self.deadline)?;
        }
        Ok(())
    }
    fn transfer(&mut self, tx: Option<&[u8]>, mut rx: Option<&mut [u8]>) -> Result<i32> {
        loop {
            self.pump()?;
            let socket = self.sockets.get_mut::<tcp::Socket>(self.tcp);
            if let Some(bytes) = tx {
                if !socket.may_send() {
                    return Err("TCP send closed");
                }
                if socket.can_send() {
                    return socket
                        .send_slice(bytes)
                        .map(|n| n as i32)
                        .map_err(|_| "TCP send failed");
                }
            } else if let Some(bytes) = rx.as_deref_mut() {
                if socket.can_recv() {
                    return socket
                        .recv_slice(bytes)
                        .map(|n| n as i32)
                        .map_err(|_| "TCP receive failed");
                }
                if !socket.may_recv() {
                    return Err("TCP receive closed");
                }
            }
        }
    }
    fn finish_io(&mut self, r: Result<i32>) -> i32 {
        match r {
            Ok(n) => n,
            Err(e) => {
                self.error = Some(e);
                -1
            }
        }
    }
}

// BearSSL calls these synchronously and never retains the stream pointer.
// The C caller supplies disjoint buffers for the duration of each callback.
#[no_mangle]
unsafe extern "C" fn lab_receive(ctx: *mut c_void, p: *mut u8, n: usize) -> i32 {
    let s = &mut *ctx.cast::<Session<'_>>();
    let r = s.transfer(None, Some(slice::from_raw_parts_mut(p, n)));
    s.finish_io(r)
}
#[no_mangle]
unsafe extern "C" fn lab_send(ctx: *mut c_void, p: *const u8, n: usize) -> i32 {
    let s = &mut *ctx.cast::<Session<'_>>();
    let r = s.transfer(Some(slice::from_raw_parts(p, n)), None);
    s.finish_io(r)
}
// BearSSL calls back while the same single-CPU connection is alive.
pub(super) enum Target<'a> {
    Diagnostic(Option<&'a mut [u8; 256]>),
    Monid(&'a mut [u8], &'a mut usize),
    Body(&'a mut dyn super::reply::Sink),
}
struct Response<'a> {
    target: Target<'a>,
    sent: bool,
}
#[no_mangle]
unsafe extern "C" fn lab_response(reader: *mut c_void, out: *mut c_void) -> i32 {
    let mut byte = Zeroizing::new(0u8);
    let read = || (br_sslio_read_all(reader, &mut *byte, 1) == 0).then_some(*byte);
    let response = &mut *out.cast::<Response<'_>>();
    response.sent = true;
    match &mut response.target {
        Target::Diagnostic(first) => super::reply::response(read, first.as_deref_mut()),
        Target::Monid(bytes, used) => super::reply::json(read, bytes, used),
        Target::Body(sink) => {
            sink.sent();
            super::reply::stream(read, *sink)
        }
    }
    .map_or(-3, i32::from)
}

extern "C" {
    fn br_sslio_read_all(ctx: *mut c_void, buf: *mut u8, n: usize) -> i32;
    fn lab_request(
        ctx: *mut c_void,
        host: *const u8,
        roots: *const u8,
        len: usize,
        seed: *const u8,
        utc: u64,
        request: *const u8,
        size: usize,
        body: *mut c_void,
    ) -> i32;
}

pub fn request(
    link: &mut dyn Link,
    mac: [u8; 6],
    lease: DhcpMessage,
    request: &[u8],
    first: Option<&mut [u8; 256]>,
) -> Result<u16> {
    exchange(
        link,
        mac,
        lease,
        HOST,
        request,
        Target::Diagnostic(first),
        15_000_000,
    )
}

pub(super) fn exchange(
    link: &mut dyn Link,
    mac: [u8; 6],
    lease: DhcpMessage,
    name: &str,
    request: &[u8],
    target: Target<'_>,
    limit_us: u64,
) -> Result<u16> {
    if request.is_empty() || request.len() > 65536 {
        return Err("HTTPS request size");
    }
    if lease.msg_type != super::ipv4::DHCP_ACK || lease.yiaddr == [0; 4] {
        return Err("no DHCP lease");
    }
    if lease.dns == [0; 4] {
        return Err("DNS unavailable: no server in lease");
    }
    let mask = u32::from_be_bytes(lease.subnet_mask);
    let prefix = mask.leading_ones();
    if prefix == 0 || mask.count_ones() != prefix || lease.router == [0; 4] {
        return Err("DHCP missing route or netmask");
    }
    let utc = crate::drivers::rtc::unix_seconds().ok_or("HTTPS requires valid UTC")?;
    let mut entropy = Zeroizing::new([0u8; 42]);
    if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
        return Err("HTTPS requires RDRAND");
    }
    for chunk in entropy.chunks_mut(8) {
        let mut n = 0;
        if !(0..10).any(|_| unsafe { core::arch::x86_64::_rdrand64_step(&mut n) == 1 }) {
            return Err("HTTPS randomness unavailable");
        }
        chunk.copy_from_slice(&n.to_ne_bytes()[..chunk.len()]);
    }
    let mut port = Port {
        rx: Slot::empty(),
        tx: Slot::empty(),
    };
    let mut config = Config::new(EthernetAddress(mac).into());
    config.random_seed = u64::from_le_bytes(entropy[32..40].try_into().unwrap());
    let mut iface = Interface::new(config, &mut port, Instant::from_millis(0));
    iface.update_ip_addrs(|a| {
        a.push(IpCidr::new(
            IpAddress::Ipv4(lease.yiaddr.into()),
            prefix as u8,
        ))
        .unwrap()
    });
    iface
        .routes_mut()
        .add_default_ipv4_route(Ipv4Address::from(lease.router))
        .map_err(|_| "no IPv4 route")?;
    let mut sockets = SocketSet::new(Vec::new());
    let dns = sockets.add(dns::Socket::new(
        &[IpAddress::Ipv4(lease.dns.into())],
        Vec::new(),
    ));
    let query = sockets
        .get_mut::<dns::Socket>(dns)
        .start_query(iface.context(), name, DnsQueryType::A)
        .map_err(|_| "DNS request")?;
    let tcp = sockets.add(tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; 32768]),
        tcp::SocketBuffer::new(vec![0; 8192]),
    ));
    let timer = Timer::new()?;
    let mut s = Session {
        link,
        port,
        iface,
        sockets,
        tcp,
        timer,
        deadline: HttpsDeadline {
            start: timer.now(),
            ticks_per_us: timer.0,
            limit_us,
        },
        left: if limit_us > 15_000_000 {
            80_000_000
        } else {
            20_000_000
        },
        error: None,
    };
    let addr = loop {
        s.pump().map_err(|e| stage_error(e, "DNS timeout"))?;
        match s
            .sockets
            .get_mut::<dns::Socket>(dns)
            .get_query_result(query)
        {
            Ok(ips) => break *ips.first().ok_or("DNS no IPv4 address")?,
            Err(dns::GetQueryResultError::Pending) => continue,
            Err(_) => return Err("DNS lookup failed"),
        }
    };
    let local = 49152 + (u16::from_le_bytes([entropy[40], entropy[41]]) & 16383);
    s.sockets
        .get_mut::<tcp::Socket>(tcp)
        .connect(s.iface.context(), (addr, 443), local)
        .map_err(|_| "TCP connect")?;
    loop {
        s.pump()
            .map_err(|e| stage_error(e, "TCP connect timeout"))?;
        let sock = s.sockets.get::<tcp::Socket>(tcp);
        if sock.may_send() {
            break;
        }
        if !sock.is_open() {
            return Err("TCP connection refused");
        }
    }
    let host = alloc::ffi::CString::new(name).map_err(|_| "invalid TLS host")?;
    let mut response = Response {
        target,
        sent: false,
    };
    let status = unsafe {
        lab_request(
            (&mut s as *mut Session<'_>).cast(),
            host.as_ptr().cast(),
            ROOTS.as_ptr(),
            ROOTS.len(),
            entropy.as_ptr(),
            utc,
            request.as_ptr(),
            request.len(),
            (&mut response as *mut Response<'_>).cast(),
        )
    };
    s.sockets.get_mut::<tcp::Socket>(tcp).close();
    let _ = s.pump();
    if status < 0 {
        if let Some(e) = s.error {
            return Err(stage_error(
                e,
                if response.sent {
                    "HTTP response timeout"
                } else {
                    "TLS handshake timeout"
                },
            ));
        }
    }
    match status {
        200..=599 => Ok(status as u16),
        -3 => Err("HTTPS response malformed"),
        _ => Err("TLS failed, check UTC and trust roots"),
    }
}

fn stage_error(error: &'static str, timeout: &'static str) -> &'static str {
    if error == "HTTPS boot deadline" {
        timeout
    } else {
        error
    }
}

pub fn check(link: &mut dyn Link, mac: [u8; 6], lease: DhcpMessage, log: &mut Log) -> Result<()> {
    let req = alloc::format!("HEAD / HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n");
    let status = request(link, mac, lease, req.as_bytes(), None)?;
    log(&alloc::format!("wifi: HTTPS HEAD {HOST} HTTP {status}"));
    Ok(())
}

// Last chance to send before the radio is stopped. Do not retry POST on
// timeout: the service might have committed the record before the timeout.
pub(super) fn upload(
    link: &mut dyn Link,
    mac: [u8; 6],
    lease: DhcpMessage,
    vault: Option<Vault>,
    log: &mut Log,
) {
    let Some(vault) = vault else {
        log(super::log_record::MISSING);
        return;
    };
    let sha = option_env!("KUI_BUILD_SHA").unwrap_or("");
    let mut first = Zeroizing::new([0u8; 256]);
    let send = || {
        let body = crate::drivers::lab_log::online_body().ok_or("empty boot log")?;
        let req = vault.post(sha, &body)?;
        request(link, mac, lease, &req, Some(&mut first))
    };
    match send() {
        Ok(code) => {
            let status = match code {
                201 => "online upload accepted",
                401 => "ERROR upload authentication failed",
                _ => "ERROR upload failed",
            };
            let detail = super::reply::diagnostic(code, sha, &first);
            log(&alloc::format!("lab-log: {status} (HTTP {code}) {detail}"));
        }
        Err(why) => log(&alloc::format!("lab-log: ERROR upload failed: {why}")),
    }
}
