//! Minimal RFC-793 bare-metal TCP client and HTTP/1.0 GET helper.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::arch::pic_pit::{ticks, uptime_ms};
use crate::net::ipv4::IP_PROTO_TCP;

pub const TCP_FIN: u8 = 0x01;
pub const TCP_SYN: u8 = 0x02;
pub const TCP_RST: u8 = 0x04;
pub const TCP_PSH: u8 = 0x08;
pub const TCP_ACK: u8 = 0x10;

const TCP_WINDOW_SIZE: u16 = 16384;
const TCP_MAX_SEGMENT_PAYLOAD: usize = 1400;
const TCP_MAX_RESPONSE_BYTES: usize = 65536;
const TCP_IDLE_DONE_MS: u64 = 350;

static ISN_COUNTER: AtomicU32 = AtomicU32::new(0x1357_2468);

/// Builds a TCP segment with a complete IPv4 pseudo-header checksum.
/// Automatically attaches an MSS=1460 option on SYN segments.
#[allow(clippy::too_many_arguments)]
pub fn build_tcp(
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
    payload: &[u8],
) -> Vec<u8> {
    let mss = (flags & TCP_SYN != 0).then_some(1460);
    super::segment::build_segment(
        src_ip, dst_ip, src_port, dst_port, seq, ack, flags, window, mss, payload,
    )
}

/// Performs a full RFC-793 TCP client exchange:
/// ARP next-hop resolution -> SYN -> SYN|ACK -> ACK -> PSH|ACK payload -> RX until FIN/idle -> FIN|ACK.
pub fn tcp_exchange(
    dst_ip: [u8; 4],
    dst_port: u16,
    payload: &[u8],
    timeout_ms: u32,
) -> Option<Vec<u8>> {
    let dst_mac = super::resolve_next_hop_mac(dst_ip, 400)?;
    let src_ip = super::local_ip();
    if src_ip == [0, 0, 0, 0] {
        return None;
    }

    let src_port = super::next_ephemeral_port();
    let isn = ISN_COUNTER
        .fetch_add(64007, Ordering::Relaxed)
        .wrapping_add((ticks() as u32).wrapping_mul(1009))
        .wrapping_add((src_port as u32) << 16);

    super::clear_tcp_segments(dst_ip, dst_port, src_port);

    // 1. Send SYN
    let syn_seg = build_tcp(
        src_ip,
        dst_ip,
        src_port,
        dst_port,
        isn,
        0,
        TCP_SYN,
        TCP_WINDOW_SIZE,
        &[],
    );
    if !super::send_ipv4_packet(dst_mac, dst_ip, IP_PROTO_TCP, &syn_seg) {
        return None;
    }

    let mut my_seq = isn.wrapping_add(1);
    let mut peer_seq = 0u32;
    let mut connected = false;

    // 2. Wait for SYN|ACK (with one retry at half timeout)
    let handshake_timeout = timeout_ms.clamp(400, 3000);
    let mut syn_deadline = super::Deadline::new(handshake_timeout);
    let mut syn_retried = false;
    let mut idle_iters = 0u32;

    while !syn_deadline.expired() {
        super::poll();
        if let Some((hdr, _)) = super::pop_tcp_segment(dst_ip, dst_port, src_port) {
            if (hdr.flags & TCP_RST) != 0 {
                return None;
            }
            if (hdr.flags & (TCP_SYN | TCP_ACK)) == (TCP_SYN | TCP_ACK) && hdr.ack == my_seq {
                peer_seq = hdr.seq.wrapping_add(1);
                connected = true;
                break;
            }
        }
        if !syn_retried && syn_deadline.elapsed_ms() >= handshake_timeout / 2 {
            syn_retried = true;
            let _ = super::send_ipv4_packet(dst_mac, dst_ip, IP_PROTO_TCP, &syn_seg);
        }
        super::wait_step(&mut idle_iters);
    }

    if !connected {
        return None;
    }

    // 3. Send ACK completing 3-way handshake
    let ack_seg = build_tcp(
        src_ip,
        dst_ip,
        src_port,
        dst_port,
        my_seq,
        peer_seq,
        TCP_ACK,
        TCP_WINDOW_SIZE,
        &[],
    );
    let _ = super::send_ipv4_packet(dst_mac, dst_ip, IP_PROTO_TCP, &ack_seg);

    // 4. Send payload via PSH|ACK segments
    for chunk in payload.chunks(TCP_MAX_SEGMENT_PAYLOAD) {
        let data_seg = build_tcp(
            src_ip,
            dst_ip,
            src_port,
            dst_port,
            my_seq,
            peer_seq,
            TCP_PSH | TCP_ACK,
            TCP_WINDOW_SIZE,
            chunk,
        );
        if !super::send_ipv4_packet(dst_mac, dst_ip, IP_PROTO_TCP, &data_seg) {
            break;
        }
        my_seq = my_seq.wrapping_add(chunk.len() as u32);
    }

    // 5. Read response segments until FIN, RST, idle timeout after data, or overall timeout
    let mut response = Vec::new();
    let mut rx_deadline = super::Deadline::new(timeout_ms.max(500));
    let mut last_rx_ms = uptime_ms();
    let mut got_fin = false;
    let mut got_rst = false;
    let mut rx_idle = 0u32;

    while !rx_deadline.expired() {
        super::poll();
        let mut progressed = false;

        while let Some((hdr, seg_data)) = super::pop_tcp_segment(dst_ip, dst_port, src_port) {
            progressed = true;
            let mut need_ack = false;

            if !seg_data.is_empty() {
                if hdr.seq == peer_seq {
                    let take = seg_data
                        .len()
                        .min(TCP_MAX_RESPONSE_BYTES.saturating_sub(response.len()));
                    response.extend_from_slice(&seg_data[..take]);
                    peer_seq = peer_seq.wrapping_add(seg_data.len() as u32);
                    last_rx_ms = uptime_ms();
                    need_ack = true;
                } else {
                    let overlap = peer_seq.wrapping_sub(hdr.seq) as usize;
                    if overlap < seg_data.len() {
                        let new_bytes = &seg_data[overlap..];
                        let take = new_bytes
                            .len()
                            .min(TCP_MAX_RESPONSE_BYTES.saturating_sub(response.len()));
                        response.extend_from_slice(&new_bytes[..take]);
                        peer_seq = peer_seq.wrapping_add(new_bytes.len() as u32);
                        last_rx_ms = uptime_ms();
                        need_ack = true;
                    } else {
                        // Duplicate or out-of-order segment: re-ACK expected sequence number
                        need_ack = true;
                    }
                }
            }

            if (hdr.flags & TCP_FIN) != 0 {
                let fin_seq = hdr.seq.wrapping_add(seg_data.len() as u32);
                if fin_seq == peer_seq {
                    peer_seq = peer_seq.wrapping_add(1);
                }
                got_fin = true;
                need_ack = true;
            }

            if need_ack {
                let ack = build_tcp(
                    src_ip,
                    dst_ip,
                    src_port,
                    dst_port,
                    my_seq,
                    peer_seq,
                    TCP_ACK,
                    TCP_WINDOW_SIZE,
                    &[],
                );
                let _ = super::send_ipv4_packet(dst_mac, dst_ip, IP_PROTO_TCP, &ack);
            }

            if (hdr.flags & TCP_RST) != 0 {
                got_rst = true;
                break;
            }

            if got_fin || response.len() >= TCP_MAX_RESPONSE_BYTES {
                break;
            }
        }

        if got_fin || got_rst || response.len() >= TCP_MAX_RESPONSE_BYTES {
            break;
        }

        if !response.is_empty() && uptime_ms().saturating_sub(last_rx_ms) >= TCP_IDLE_DONE_MS {
            break;
        }

        if !progressed {
            super::wait_step(&mut rx_idle);
        }
    }

    // 6. Send FIN|ACK to close our half cleanly
    if !got_rst {
        let fin_seg = build_tcp(
            src_ip,
            dst_ip,
            src_port,
            dst_port,
            my_seq,
            peer_seq,
            TCP_FIN | TCP_ACK,
            TCP_WINDOW_SIZE,
            &[],
        );
        let _ = super::send_ipv4_packet(dst_mac, dst_ip, IP_PROTO_TCP, &fin_seg);
    }

    if !response.is_empty() || got_fin {
        Some(response)
    } else {
        None
    }
}

/// Performs an HTTP/1.0 GET request over native bare-metal TCP and returns the response text.
pub fn http_get(dst_ip: [u8; 4], port: u16, host: &str, path: &str) -> Option<String> {
    let norm_path = if path.is_empty() {
        String::from("/")
    } else if path.starts_with('/') {
        String::from(path)
    } else {
        format!("/{}", path)
    };

    let req = format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: kui-os/1.0\r\nConnection: close\r\n\r\n",
        norm_path, host
    );
    let raw = tcp_exchange(dst_ip, port, req.as_bytes(), 3000)?;
    Some(String::from_utf8_lossy(&raw).into_owned())
}
