// SPDX-License-Identifier: MIT
use super::*;
use zeroize::Zeroizing;
const IP: [u8; 4] = [192, 0, 2, 49];
const SERVER: [u8; 4] = [192, 0, 2, 1];
const XID: u32 = 0x12345678;

fn setup() -> (association::Beacon, wpa::DataKeys, wire::Events) {
    let mut ap = beacon(&wrap(&lab_beacon(AP, b"test")), (6, -50)).unwrap();
    ap.enable_wpa(b"test").unwrap();
    let keys = wpa::DataKeys {
        pair: Zeroizing::new([17; 16]),
        group: Zeroizing::new([34; 16]),
        id: 2,
        rsc: 4,
    };
    let mut e = wire::Events::default();
    e.begin_station(ap.channel);
    e.data = Some(ccmp::Probe::new(&ap, LOCAL, XID, &keys));
    (ap, keys, e)
}

#[test]
fn key_commands_are_separate_and_fail_closed() {
    let (ap, mut k, mut e) = setup();
    k.rsc = 0x060504030201;
    let p = ccmp::install(&k, false);
    let g = ccmp::install(&k, true);
    assert_eq!(&p[..4], &[0, 0, 10, 0]);
    assert_eq!(&p[4..20], &[17; 16]);
    assert!(p[20..].iter().all(|&v| v == 0));
    assert_eq!(&g[..4], &[0, 1, 10, 0x42]);
    assert_eq!(&g[4..20], &[34; 16]);
    assert_eq!(&g[36..44], &[1, 2, 0, 0, 3, 4, 5, 6]);
    assert_eq!(&ccmp::multicast(&ap)[4..10], &AP);
    for status in [&[][..], &[0; 4], &[1, 0, 1, 0], &[1, 0, 0, 0]] {
        e.pending = Some((0x17, 9));
        let mut pkt = packet(0x17, status);
        pkt[6] = 9;
        pkt[7] = 0;
        let ok = e.page(&pkt).is_ok();
        assert_eq!(ok, status == [1, 0, 0, 0]);
        assert_eq!(ok, e.pending.is_none());
    }
}

// Model an MPDU after firmware decryption. No synthetic status bit
// establishes that a radio generated or checked a real MIC.
fn response(kind: u8, group: bool, pn: u8, change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut b = ipv4::build_dhcp_discover(LOCAL, XID);
    b[0] = 2;
    b[16..20].copy_from_slice(&IP);
    b.truncate(240);
    b.extend([53, 1, kind, 54, 4]);
    b.extend(SERVER);
    b.push(255);
    change(&mut b);
    let dst = if group { [255; 4] } else { IP };
    let udp = ipv4::build_udp(SERVER, dst, 67, 68, &b);
    let ip = ipv4::build_ipv4(SERVER, dst, 17, 7, &udp);
    let mut f = vec![0x88, 0x42, 0, 0];
    f.extend(if group { [255; 6] } else { LOCAL });
    f.extend(AP);
    f.extend(AP);
    f.extend([0, 0, 0, 0]); // sequence, QoS
    f.extend([pn, 0, 0, if group { 0xa0 } else { 0x20 }, 0, 0, 0, 0]);
    f.extend([0xaa, 0xaa, 3, 0, 0, 0, 8, 0]);
    f.extend(ip);
    let mut pkt = over_air(&f, 40);
    let end = 128 + 8 + 4 + f.len();
    pkt[end..end + 4].copy_from_slice(&0xa43u32.to_le_bytes());
    pkt
}

fn done(slot: u8) -> Vec<u8> {
    let mut data = [0; 44];
    data[0] = 1;
    data[36] = 1;
    let mut p = packet(0x1c, &data);
    p[6] = slot;
    p[7] = 5;
    p
}

#[test]
fn protected_discovery_accepts_early_offer_then_matched_ack() {
    let (ap, k, mut e) = setup();
    for (slot, kind) in [(4, ipv4::DHCP_OFFER), (5, ipv4::DHCP_ACK)] {
        let tx = e
            .data
            .as_mut()
            .unwrap()
            .transmit(&ap, &k, slot, 0x1000)
            .unwrap();
        assert_eq!(tx.cmd[21], 2);
        assert_eq!(&tx.cmd[24..40], &[17; 16]);
        assert_eq!(&tx.cmd[60..62], &[8, 0x41]);
        assert_eq!(&tx.cmd[64..70], &AP);
        assert_eq!(&tx.cmd[70..76], &LOCAL);
        assert_eq!(&tx.cmd[76..82], &[255; 6]);
        assert_eq!(&tx.cmd[84..92], &[slot - 3, 0, 0, 32, 0, 0, 0, 0]);
        assert_eq!(u16::from_le_bytes(tx.count), 96);
        let (_, udp) = ipv4::parse_ipv4(&tx.cmd[100..]).unwrap();
        let (_, request) = ipv4::parse_udp(udp).unwrap();
        assert_eq!(&request[10..12], &[128, 0]);
        assert_eq!(request[242], if slot == 4 { 1 } else { 3 });
        if slot == 5 {
            assert_eq!(&request[245..249], &IP);
            assert_eq!(&request[251..255], &SERVER);
        }
        assert!(e
            .data
            .as_mut()
            .unwrap()
            .transmit(&ap, &k, slot, 0x1000)
            .is_err());
        e.page(&response(kind, slot == 4, 5, |_| {})).unwrap();
        let d = e.data.as_ref().unwrap();
        assert_eq!(d.reply.unwrap().msg_type, kind);
        assert_eq!(d.status, None);
        e.page(&done(slot)).unwrap();
        assert_eq!(e.data.as_ref().unwrap().status, Some(1));
    }
}

#[test]
fn reject_unverified_mpdu_and_wrong_transaction() {
    let (ap, k, mut e) = setup();
    e.data
        .as_mut()
        .unwrap()
        .transmit(&ap, &k, 4, 0x1000)
        .unwrap();
    let p = response(2, true, 5, |_| {});
    let at = 128 + 8 + 4;
    let status = at + word(&p, at - 4).unwrap() as usize;
    for (i, mask) in [
        (30, 1),
        (at + 1, 64),
        (at + 4, 1),
        (at + 10, 2),
        (at + 22, 1),
        (at + 24, 128),
        (at + 29, 64),
        (status, 64),
        (status + 1, 8),
        (status + 1, 2),
        (status, 1),
    ] {
        let mut bad = p.clone();
        bad[i] ^= mask;
        e.page(&bad).unwrap();
        assert!(e.data.as_ref().unwrap().reply.is_none(), "{i}");
    }
    e.page(&response(2, true, 4, |_| {})).unwrap();
    assert!(e.data.as_ref().unwrap().reply.is_none());
    for (i, off) in [4, 28, 242, 243, 249].into_iter().enumerate() {
        e.page(&response(2, true, 5 + i as u8, |b| b[off] ^= 1))
            .unwrap();
        assert!(e.data.as_ref().unwrap().reply.is_none());
    }
    e.page(&p).unwrap(); // replay
    assert!(e.data.as_ref().unwrap().reply.is_none());
    let rx = &e.data.as_ref().unwrap().rx;
    assert_eq!(
        (rx.decrypt, rx.integrity, rx.replay, rx.dhcp_drop),
        (2, 1, 2, 5)
    );
    e.page(&response(2, true, 10, |_| {})).unwrap();
    e.page(&done(4)).unwrap();
    e.data
        .as_mut()
        .unwrap()
        .transmit(&ap, &k, 5, 0x1200)
        .unwrap();
    for (i, off) in [16, 245].into_iter().enumerate() {
        e.page(&response(5, true, 11 + i as u8, |b| b[off] ^= 1))
            .unwrap();
        assert!(e.data.as_ref().unwrap().reply.is_none());
    }
    e.page(&response(6, true, 13, |_| {})).unwrap();
    assert_eq!(e.data.unwrap().reply.unwrap().msg_type, ipv4::DHCP_NAK);
}

#[test]
fn ethernet_starts_only_after_ack_and_keeps_pn_across_protocols() {
    let (ap, k, mut e) = setup();
    assert!(e.data.as_mut().unwrap().start_link(true).is_err());
    for (slot, kind) in [(4, 2), (5, 5)] {
        e.data
            .as_mut()
            .unwrap()
            .transmit(&ap, &k, slot, 0x1000)
            .unwrap();
        e.page(&done(slot)).unwrap();
        e.page(&response(kind, slot == 4, 5, |_| {})).unwrap();
    }
    let p = e.data.as_mut().unwrap();
    assert_eq!(p.start_link(true).unwrap().yiaddr, IP);
    assert!(p.start_link(true).is_err());
    let mut bytes = vec![255; 42];
    bytes[6..12].copy_from_slice(&LOCAL);
    bytes[12..14].copy_from_slice(&[8, 6]);
    let tx = p.ethernet(&ap, &k, 0x4000, &bytes).unwrap();
    assert_eq!(&tx.cmd[84..92], &[3, 0, 0, 32, 0, 0, 0, 0]);
    assert_eq!(&tx.cmd[98..100], &[8, 6]);
    assert!(p.next_slot().is_err());
    e.page(&done(6)).unwrap();
    e.page(&response(5, false, 5, |_| {})).unwrap();
    assert!(e.data.as_ref().unwrap().incoming.is_empty());
    e.page(&response(5, false, 6, |_| {})).unwrap();
    let p = e.data.as_mut().unwrap();
    let frame = p.incoming.pop_front().unwrap();
    assert_eq!(&frame[..6], &LOCAL);
    assert_eq!(&frame[6..12], &AP);
    assert_eq!(&frame[12..14], &[8, 0]);
    bytes.resize(1514, 0);
    bytes[0..6].copy_from_slice(&AP);
    bytes[13] = 0;
    for pn in 4u16..=4096 {
        let slot = (pn + 3) as u8;
        assert_eq!(p.next_slot(), Ok(slot));
        let tx = p.ethernet(&ap, &k, 0x4000, &bytes).unwrap();
        assert_eq!(&tx.cmd[76..82], &AP);
        assert_eq!(tx.cmd[84..86], pn.to_le_bytes());
        assert!(p.next_slot().is_err());
        let mut ack = [0; 44];
        ack[0] = 1;
        ack[36] = 1;
        p.completion(slot, &ack).unwrap();
    }
    assert!(p.next_slot().is_err());
}

fn desktop_ack(mask: Option<[u8; 4]>) -> (association::Beacon, wpa::DataKeys, wire::Events) {
    let (ap, k, mut e) = setup();
    for (slot, kind) in [(4, 2), (5, 5)] {
        e.data
            .as_mut()
            .unwrap()
            .transmit(&ap, &k, slot, 0x1000)
            .unwrap();
        e.page(&done(slot)).unwrap();
        e.page(&response(kind, slot == 4, 5, |b| {
            b.pop();
            // A mask in the offer alone must never qualify the ACK.
            if let Some(value) = if kind == 2 {
                Some([255, 255, 255, 0])
            } else {
                mask
            } {
                b.extend([1, 4]);
                b.extend(value);
            }
            b.extend([3, 4]);
            b.extend(SERVER);
            b.extend([6, 4]);
            b.extend(SERVER);
            b.extend([51, 4, 0, 0, 0, 60, 255]);
        }))
        .unwrap();
    }
    (ap, k, e)
}

#[test]
fn desktop_requires_an_explicit_ack_subnet() {
    let (_, _, mut e) = desktop_ack(None);
    let p = e.data.as_mut().unwrap();
    assert_eq!(
        p.start_desktop().unwrap_err(),
        "DHCP ACK missing explicit subnet mask (option 1)"
    );
    assert!(!p.online());
    for mask in [[255, 255, 0, 0], [255, 255, 255, 0]] {
        let (_, _, mut e) = desktop_ack(Some(mask));
        assert_eq!(
            e.data
                .as_mut()
                .unwrap()
                .start_desktop()
                .unwrap()
                .subnet_mask,
            mask
        );
    }
    for mask in [[0; 4], [255, 0, 255, 0]] {
        let (_, _, mut e) = desktop_ack(Some(mask));
        assert!(e.data.as_mut().unwrap().start_desktop().is_err());
    }
}

#[test]
fn desktop_uses_verified_lease_and_retires_on_ap_disconnect() {
    let (ap, k, mut e) = desktop_ack(Some([255, 255, 255, 0]));
    let p = e.data.as_mut().unwrap();
    assert_eq!(p.reply.unwrap().lease_seconds, Some(60));
    p.reply.as_mut().unwrap().lease_seconds = None;
    assert!(p.start_desktop().is_err());
    assert!(!p.online());
    p.reply.as_mut().unwrap().lease_seconds = Some(60);
    let lease = p.start_desktop().unwrap();
    assert_eq!(ccmp::lease_remaining_us(&lease, 59_999_999), Ok(1));
    assert_eq!(
        ccmp::lease_remaining_us(&lease, 60_000_000),
        Err("DHCP lease expired")
    );
    let mut arp = [255; 42];
    arp[6..12].copy_from_slice(&LOCAL);
    arp[12..14].copy_from_slice(&[8, 6]);
    let mut ack = [0; 44];
    ack[0] = 1;
    ack[36] = 1;
    for pn in 3u32..=65_536 {
        let tx = p.ethernet(&ap, &k, 0x4000, &arp).unwrap();
        if pn == 65_536 {
            assert_eq!(&tx.cmd[84..92], &[0, 0, 0, 32, 1, 0, 0, 0]);
        }
        p.completion((pn + 3) as u8, &ack).unwrap();
    }
    let mut f = [0; 26];
    f[0] = 0xc0;
    f[4..10].copy_from_slice(&LOCAL);
    f[10..16].copy_from_slice(&AP);
    e.page(&over_air(&f, 40)).unwrap(); // wrong BSSID
    f[16..22].copy_from_slice(&AP);
    assert_eq!(e.page(&over_air(&f, 40)), Err("AP disconnected station"));
}

#[test]
fn association_protection_can_end_during_dhcp_but_not_fail() {
    for status in [0, 1] {
        let (_, _, mut e) = setup();
        e.pending = Some((0x29, 29));
        e.page(&event_packet(0x29, &[0, 0, 42, 0])).unwrap();
        e.page(&event_packet(0x2a, &[123, 7, 42, 0, 1, 1])).unwrap();
        assert_eq!(
            e.page(&event_packet(0x2a, &[124, 7, 42, 0, 2, status]))
                .is_ok(),
            status == 1
        );
        assert!(!e.session_active);
    }
}

#[test]
fn dhcp_retransmissions_keep_xid_and_offer_but_advance_slot_and_pn() {
    let (ap, k, mut e) = setup();
    for slot in 4..=7 {
        let d = e.data.as_mut().unwrap();
        let tx = d.transmit(&ap, &k, slot, 0x1000).unwrap();
        assert_eq!(tx.cmd[84], slot - 3);
        let (_, udp) = ipv4::parse_ipv4(&tx.cmd[100..]).unwrap();
        let (_, req) = ipv4::parse_udp(udp).unwrap();
        assert_eq!(&req[4..8], &XID.to_be_bytes());
        assert_eq!(req[242], if slot < 6 { 1 } else { 3 });
        if slot >= 6 {
            assert_eq!(&req[245..249], &IP);
            assert_eq!(&req[251..255], &SERVER);
        }
        assert!(d.transmit(&ap, &k, slot + 1, 0x1000).is_err());
        e.page(&done(slot)).unwrap();
        if slot == 5 {
            e.page(&response(2, true, 5, |_| {})).unwrap();
        }
    }
    e.page(&response(5, true, 6, |_| {})).unwrap();
    let d = e.data.as_mut().unwrap();
    assert_eq!(d.start_link(false).unwrap().yiaddr, IP);
    assert_eq!(d.next_slot(), Ok(8));
}

#[test]
fn dhcp_timeouts_are_bounded_and_nak_or_tx_failure_never_retries() {
    use ipv4::{DHCP_ACK as ACK, DHCP_NAK as NAK, DHCP_OFFER as OFFER};
    for (replies, expected) in [
        (vec![None, None], Err("DHCP OFFER timeout")),
        (vec![Some(OFFER), None, None], Err("DHCP ACK timeout")),
        (vec![Some(OFFER), Some(NAK)], Err("DHCP NAK")),
        (vec![None, Some(OFFER), None, Some(ACK)], Ok(())),
    ] {
        let mut replies = replies.into_iter().enumerate();
        let result = ccmp::acquire(0xffff0000, |slot, stage, attempt, wait| {
            let (i, reply) = replies.next().expect("extra transmission");
            assert_eq!(usize::from(slot), i + 4);
            assert_eq!(
                wait,
                if stage == "DHCP DISCOVER" {
                    3_000_000
                } else {
                    5_000_000
                }
            );
            assert!((1..=2).contains(&attempt));
            Ok(reply)
        });
        assert_eq!(result, expected);
        assert!(replies.next().is_none());
    }
    let mut calls = 0;
    assert_eq!(
        ccmp::acquire(1, |_, _, _, _| {
            calls += 1;
            Err("CCMP TX failed")
        }),
        Err("CCMP TX failed")
    );
    assert_eq!(calls, 1);
}

#[test]
fn dhcp_counts_filtered_frames_and_stops_on_disconnect_before_lease() {
    let (ap, k, mut e) = setup();
    e.data
        .as_mut()
        .unwrap()
        .transmit(&ap, &k, 4, 0x1000)
        .unwrap();
    let wrong = response(2, true, 6, |b| b[4] ^= 1);
    e.page(&wrong[128..]).unwrap(); // no PHY in this epoch yet
    e.page(&wrong).unwrap();
    e.page(&wrong).unwrap(); // replay, not counted as verified twice
    let data = e.data.as_ref().unwrap();
    let rx = &data.rx;
    assert_eq!(rx.missing_phy, 1);
    assert_eq!((rx.frames, rx.verified, rx.ipv4, rx.replies), (2, 1, 1, 1));
    assert!(data.reply.is_none());
    let mut f = [0; 26];
    f[0] = 0xc0;
    f[4..10].copy_from_slice(&LOCAL);
    f[10..16].copy_from_slice(&AP);
    f[16..22].copy_from_slice(&AP);
    assert_eq!(e.page(&over_air(&f, 40)), Err("AP disconnected station"));
    assert_eq!(
        e.disconnect,
        Some(("deauth", u16::from_le_bytes([f[24], f[25]])))
    );
}

#[test]
fn disconnect_requires_this_ap_receiver_and_primary() {
    for (kind, label) in [(0xa0, "disassoc"), (0xc0, "deauth")] {
        let (_, _, mut events) = desktop_ack(Some([255, 255, 255, 0]));
        events.data.as_mut().unwrap().start_desktop().unwrap();
        let mut f = [0; 26];
        f[0] = kind;
        f[4..10].copy_from_slice(&LOCAL);
        f[10..16].copy_from_slice(&AP);
        f[16..22].copy_from_slice(&AP);
        f[24..26].copy_from_slice(&8u16.to_le_bytes());
        for at in [4, 10, 16] {
            let mut other = f;
            other[at + 5] ^= 0x10;
            events.page(&over_air(&other, 40)).unwrap();
        }
        let mut other = over_air(&f, 40);
        other[30] = 11;
        events.page(&other).unwrap();
        assert!(events.disconnect.is_none());
        assert_eq!(
            events.page(&over_air(&f, 40)),
            Err("AP disconnected station")
        );
        assert_eq!(events.disconnect, Some((label, 8)));
    }
}

#[test]
fn silent_broadcast_retry_requests_unicast_and_survives_time_end() {
    let (ap, k, mut e) = setup();
    e.pending = Some((0x29, 29));
    e.page(&event_packet(0x29, &[0, 0, 42, 0])).unwrap();
    e.page(&event_packet(0x2a, &[123, 7, 42, 0, 1, 1])).unwrap();
    for slot in 4..=6 {
        let d = e.data.as_mut().unwrap();
        if slot == 5 {
            d.discover_secs = 4;
        }
        let tx = d.transmit(&ap, &k, slot, 0x1000).unwrap();
        assert_eq!(&tx.cmd[60..62], &[8, 0x41]);
        assert_eq!(&tx.cmd[64..70], &AP);
        assert_eq!(&tx.cmd[76..82], &[255; 6]);
        assert_eq!(tx.cmd[84], slot - 3);
        let (ip, udp) = ipv4::parse_ipv4(&tx.cmd[100..]).unwrap();
        assert_eq!((ip.src, ip.dst), ([0; 4], [255; 4]));
        assert_eq!(ipv4::checksum(&tx.cmd[100..120]), 0);
        let (hdr, req) = ipv4::parse_udp(udp).unwrap();
        assert_eq!((hdr.src_port, hdr.dst_port), (68, 67));
        let sum = ipv4::pseudo_header_sum(ip.src, ip.dst, 17, hdr.length);
        assert_eq!(ipv4::checksum_finish(ipv4::checksum_partial(sum, udp)), 0);
        assert_eq!(&req[4..8], &XID.to_be_bytes());
        assert_eq!(&req[28..34], &LOCAL);
        assert_eq!(
            &req[8..12],
            if slot == 4 {
                &[0, 0, 128, 0]
            } else {
                &[0, 4, 0, 0]
            }
        );
        e.page(&done(slot)).unwrap();
        if slot == 4 {
            e.page(&event_packet(0x2a, &[124, 7, 42, 0, 2, 1])).unwrap();
            assert!(!e.session_active);
        } else {
            let kind = if slot == 5 {
                ipv4::DHCP_OFFER
            } else {
                ipv4::DHCP_ACK
            };
            e.page(&response(kind, false, slot - 4, |_| {})).unwrap();
            assert_eq!(e.data.as_ref().unwrap().reply.unwrap().msg_type, kind);
        }
    }
    assert_eq!(
        e.data.as_mut().unwrap().start_link(false).unwrap().yiaddr,
        IP
    );
}

// Reproduce the *counters* from the Latitude, without assuming which
// packets the AP actually sent. No observed packet contents are available.
#[test]
fn busy_group_traffic_does_not_establish_ap_authorization_or_hide_unicast() {
    let (ap, k, mut e) = setup();
    let base = 128 + 8 + 4;
    let llc = base + 26 + 8;
    e.data
        .as_mut()
        .unwrap()
        .transmit(&ap, &k, 4, 0x1000)
        .unwrap();
    e.page(&done(4)).unwrap();
    for pn in [5, 6, 7, 8, 9, 10, 11, 11] {
        let mut pkt = response(2, true, pn, |_| {});
        pkt[llc + 6..llc + 8].copy_from_slice(if pn == 5 { &[8, 6] } else { &[0x86, 0xdd] });
        e.page(&pkt).unwrap();
    }
    let d = e.data.as_mut().unwrap();
    let r = &d.rx;
    assert_eq!(
        (
            r.verified,
            r.pairwise,
            r.replay,
            r.replay_pairwise,
            r.arp,
            r.ipv6
        ),
        (7, 0, 1, 0, 1, 6)
    );
    assert!(d.reply.is_none());
    d.transmit(&ap, &k, 5, 0x1000).unwrap();
    let mut other = response(2, true, 12, |_| {});
    other[llc + 8 + 20 + 1] = 66;
    e.page(&other).unwrap();
    let pkt = response(2, false, 1, |_| {});
    for (offset, bit) in [(24, 128), (29, 64)] {
        let mut bad = pkt.clone();
        bad[base + offset] ^= bit;
        e.page(&bad).unwrap();
    }
    let d = e.data.as_ref().unwrap();
    assert!(d.reply.is_none());
    let r = &d.rx;
    assert_eq!(
        (r.ipv4, r.other_udp, r.replies, r.amsdu, r.bad_iv),
        (1, 1, 0, 1, 1)
    );
    e.page(&pkt).unwrap();
    let d = e.data.as_ref().unwrap();
    assert_eq!(d.reply.unwrap().msg_type, ipv4::DHCP_OFFER);
    assert_eq!(
        (d.rx.pairwise, d.rx.last_fc, d.rx.last_key_id),
        (1, 0x4288, Some(0))
    );
}

#[test]
fn tx_descriptor_stays_compact_on_stack() {
    assert!(core::mem::size_of::<association::Tx>() <= 256);
    assert!(core::mem::size_of::<Result<association::Tx, &'static str>>() <= 256);
    let (ap, k, mut e) = desktop_ack(Some([255, 255, 255, 0]));
    let p = e.data.as_mut().unwrap();
    p.start_desktop().unwrap();
    let mut frame = vec![0u8; 60];
    frame[..6].copy_from_slice(&AP);
    frame[6..12].copy_from_slice(&LOCAL);
    frame[12..14].copy_from_slice(&[8, 0]);
    let tx = p.ethernet(&ap, &k, 0x4000, &frame).unwrap();
    assert_eq!(tx.cmd.len(), association::SLOT_BYTES);
    assert_eq!(tx.cmd[21], 2);
    assert_eq!(&tx.cmd[24..40], &*k.pair);
    drop(tx);
}
