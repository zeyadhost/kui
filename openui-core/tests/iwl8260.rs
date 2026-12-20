extern crate alloc;
#[path = "../../kernel/src/drivers/iwl8260/association.rs"]
mod association;
#[path = "../../kernel/src/drivers/iwl8260/ccmp.rs"]
mod ccmp;
#[path = "../../kernel/src/drivers/iwl8260/firmware.rs"]
mod firmware;
#[path = "../../kernel/src/drivers/iwl8260/regulatory.rs"]
mod regulatory;
use regulatory::ChannelPlan;
#[allow(dead_code)]
#[path = "../../kernel/src/net/ipv4.rs"]
mod ipv4;
#[path = "../../kernel/src/drivers/iwl8260/log_record.rs"]
mod log_record;
#[path = "../../kernel/src/drivers/iwl8260/reply.rs"]
mod reply;
#[path = "../../kernel/src/drivers/iwl8260/survey.rs"]
mod survey;
#[path = "../../kernel/src/drivers/iwl8260/vault.rs"]
mod vault;
#[path = "../../kernel/src/drivers/iwl8260/wire.rs"]
mod wire;
#[path = "../../kernel/src/drivers/iwl8260/wpa.rs"]
mod wpa;
use firmware::word;

#[test]
fn pinned_dual_cpu_firmware_and_truncated_tlvs() {
    let fw = firmware::verified().unwrap();
    assert_eq!(fw.version, [36, 0xc8e8e144, 0]);
    assert_eq!(fw.init.cpu.each_ref().map(Vec::len), [5, 4]);
    assert_eq!(fw.runtime.cpu.each_ref().map(Vec::len), [4, 4]);
    assert_eq!(fw.runtime.pages[1].len(), 38 * 4096);
    for len in [0, 87, 88, 96, 1024, firmware::IMAGE.len() - 1] {
        assert!(firmware::parse(&firmware::IMAGE[..len]).is_err());
    }
    let mut bad = firmware::IMAGE.to_vec();
    bad[92..96].fill(255);
    assert!(firmware::parse(&bad).is_err());
}
#[test]
fn fh_wrap_and_dma32_tfd() {
    for n in 0..=u8::MAX {
        let tail = wire::replenish(n);
        assert_eq!(tail % 8, 0);
        assert!((1..=8).contains(&n.wrapping_sub(tail as u8)));
    }
    let (bytes, d) = wire::command(0x10d, 255, 0x12345000, &[9, 8]).unwrap();
    assert_eq!(bytes, [13, 1, 255, 0, 2, 0, 0, 0, 9, 8]);
    assert_eq!(&d[..10], &[0, 0, 0, 1, 0, 80, 52, 18, 160, 0]);
    assert_eq!(
        wire::command(0x98, 0, 0, &[3, 0, 0, 0]).unwrap().0,
        [152, 0, 0, 0, 3, 0, 0, 0]
    );
    assert!(wire::command(0x100, 1, 0, &[0; 4085]).is_err());
}
#[test]
fn passive_v7_request_has_one_iteration_and_no_probe() {
    let req = wire::scan(Band::Low, &ChannelPlan::fixture());
    assert_eq!(req.len(), 1684);
    assert_eq!(req[45], 13);
    assert_eq!(word(&req, 12), Ok(0x202c));
    let cfg = wire::config([1; 6], &ChannelPlan::fixture());
    assert_eq!(word(&cfg, 0).unwrap() >> 26, 22);
    for i in 0..13 {
        assert_eq!(
            &req[48 + i * 8..56 + i * 8],
            &[0, 0, 0, 0, cfg[36 + i], 1, 0, 0]
        );
        assert_eq!(cfg[36 + i], 1 + i as u8);
    }
    assert_eq!(req[466], 1);
    assert_eq!(req[152..].iter().filter(|v| **v != 0).count(), 1);
    let high = wire::scan(Band::High, &ChannelPlan::fixture());
    assert_eq!(high[45], 9);
    assert_eq!(&high[..45], &req[..45]);
    for (i, channel) in [36, 40, 44, 48, 149, 153, 157, 161, 165]
        .into_iter()
        .enumerate()
    {
        assert_eq!(cfg[49 + i], channel);
        assert_eq!(
            &high[48 + 8 * i..56 + 8 * i],
            &[0, 0, 0, 0, channel, 1, 0, 0]
        );
    }
    assert!(high[120..wire::TAIL].iter().all(|&b| b == 0));
    assert_eq!(&high[wire::TAIL..], &req[wire::TAIL..]);
    assert_eq!(wire::AUX_QUEUE[3], 1);
    assert_eq!(wire::aux()[40], 2);
    let pages = wire::paging(0x200000);
    assert_eq!(word(&pages, 0), Ok(0x306));
    assert_eq!(word(&pages, 32), Ok(0x221));
}
fn packet(code: u8, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::from(((data.len() + 4) as u32).to_le_bytes());
    v.extend([code, 0, 0, 0x80]);
    v.extend(data);
    v.resize(v.len().next_multiple_of(64), 0);
    v
}
#[test]
fn alive_and_async_notices_can_share_a_page_with_a_reply() {
    let mut rx = wire::Events::default();
    let mut data = [0; 68];
    assert!(wire::alive(&data).is_err());
    data[..2].copy_from_slice(&0xcafeu16.to_le_bytes());
    data[4] = 36;
    data[40..44].copy_from_slice(&0x800000u32.to_le_bytes());
    rx.page(&packet(1, &data)).unwrap();
    assert_eq!(
        rx.boot.take().unwrap(),
        wire::Alive {
            major: 36,
            minor: 0,
            scd: 0x800000
        }
    );
    rx.pending = Some((0x6a, 9));
    let mut page = packet(0x6b, &[1, 0, 2, 0, 5, 6]);
    page.extend(packet(4, &[]));
    page.extend([4, 0, 0, 0, 0x6a, 0, 9, 0]);
    rx.page(&page).unwrap();
    assert!(rx.init_done && rx.pending.is_none());
    assert_eq!(rx.calibration[0], [1, 0, 2, 0, 5, 6]);
    assert!(rx.page(&[255; 8]).is_err());
    assert!(rx.page(&packet(0x6b, &[1, 0, 80, 0])).is_err());
}
use association::{beacon, Band, Exchange, Step};
const LOCAL: [u8; 6] = [2, 0, 0, 0, 0, 1];
const AP: [u8; 6] = [2, 0, 0, 0, 0, 2];

fn wrap(frame: &[u8]) -> Vec<u8> {
    let mut p = (frame.len() as u32).to_le_bytes().to_vec();
    p.extend(frame);
    p.extend(3u32.to_le_bytes());
    p
}

fn advertisement(peer: [u8; 6]) -> Vec<u8> {
    let mut f = vec![0; 36];
    f[0] = 0x80;
    f[4..10].fill(255);
    f[10..16].copy_from_slice(&peer);
    f[16..22].copy_from_slice(&peer);
    f[34..36].copy_from_slice(&0x421u16.to_le_bytes());
    f.extend([
        0, 2, b'x', 0xff, 1, 8, 0x82, 0x84, 11, 22, 12, 18, 24, 36, 50, 4, 48, 72, 96, 108, 3, 1, 6,
    ]);
    f
}

fn over_air(f: &[u8], energy: u8) -> Vec<u8> {
    let mut phy = [0; 68];
    phy[22] = 6;
    phy[28..31].copy_from_slice(&[90, energy, 0]);
    let mut pair = packet(0xc0, &phy);
    pair.extend(packet(0xc1, &wrap(f)));
    pair
}

#[test]
fn strongest_beacon_is_final_only_after_matching_scan_complete() {
    let mut rx = wire::Events::default();
    let weak = over_air(&advertisement(AP), 79);
    rx.page(&weak).unwrap();
    assert!(rx.survey.result.is_none());
    rx.begin_scan(Band::Low, &ChannelPlan::fixture()).unwrap();
    rx.page(&packet(0xc1, &wrap(&advertisement(AP)))).unwrap();
    assert!(rx.survey.result.is_none());
    rx.page(&weak).unwrap();
    let other = [2, 0, 0, 0, 0, 3];
    let mut extended_only = advertisement(other);
    extended_only.drain(40..50); // Remove Supported Rates but keep Extended Supported Rates.
    extended_only[42] |= 0x80;
    rx.page(&over_air(&extended_only, 20)).unwrap();
    assert_eq!(rx.survey.result.as_ref().unwrap().bssid, AP);
    rx.page(&over_air(&advertisement(other), 44)).unwrap();
    rx.page(&weak).unwrap();
    rx.page(&packet(0xb5, &[0; 16])).unwrap();
    let mut done = [0; 16];
    done[6] = 1;
    done[0] = 1;
    rx.page(&packet(0xf, &done)).unwrap();
    assert!(!rx.complete && rx.scanning);
    done[0] = 0;
    let mut wide = packet(0xf, &done);
    wide[5] = 1;
    rx.page(&wide).unwrap();
    assert!(rx.complete && !rx.scanning);
    rx.page(&over_air(&advertisement(AP), 20)).unwrap();
    let winner = rx.survey.result.unwrap();
    assert_eq!((winner.channel, winner.dbm, winner.bssid), (6, -44, other));
    let mut aborted = wire::Events::default();
    aborted
        .begin_scan(Band::Low, &ChannelPlan::fixture())
        .unwrap();
    done[6] = 2;
    assert!(aborted.page(&packet(0xf, &done)).is_err());
}

#[test]
fn invalid_beacons_do_not_select_a_target() {
    let frame = advertisement(AP);
    let parse = |f: &[u8]| beacon(&wrap(f), (6, -50));
    for n in 0..50 {
        assert!(parse(&frame[..n]).is_none());
    }
    for (i, v) in [
        (0, 0x40),
        (1, 4),
        (10, 3),
        (34, 2),
        (37, 33),
        (42, 0xfe),
        (58, 1),
    ] {
        let mut bad = frame.clone();
        bad[i] = v;
        assert!(parse(&bad).is_none(), "{i}");
    }
    let mut bad = wrap(&frame);
    bad[4 + frame.len()] = 2;
    assert!(beacon(&bad, (6, -50)).is_none());
    assert!(beacon(&wrap(&frame), (7, -50)).is_none());
    let mut hidden = frame;
    hidden[38..40].fill(0);
    assert!(parse(&hidden).is_none());
}

#[test]
fn station_contexts_and_requests_preserve_ssid_octets_and_rates() {
    assert_eq!((Step::Auth.label(), Step::Assoc.label()), ("auth", "assoc"));
    let mut f = advertisement(AP);
    let parse = |f: &[u8]| beacon(&wrap(f), (6, -70)).unwrap();
    let ap = parse(&f);
    assert_eq!(&ap.phy()[16..20], &[1, 6, 0, 0]);
    assert_eq!(word(&ap.phy(), 24), Ok(0x1406));
    assert_eq!(word(&association::binding(), 12), Ok(u32::MAX));
    assert_eq!(&ap.mac(LOCAL)[16..22], &LOCAL);
    assert_eq!(&ap.mac(LOCAL)[24..30], &AP);
    assert_eq!(word(&ap.station(), 40), Ok(1 << association::QUEUE));
    assert_eq!(association::QUEUE_CFG[3], association::QUEUE);
    assert_eq!(association::session()[34..], [3, 8]);
    let auth = ap.request(LOCAL, Step::Auth);
    assert_eq!(auth[0], 0xb0);
    assert_eq!(&auth[4..10], &AP);
    assert_eq!(&auth[10..16], &LOCAL);
    assert_eq!(&auth[16..22], &AP);
    assert_eq!(&auth[24..], &[0, 0, 1, 0, 0, 0]);
    let assoc = ap.request(LOCAL, Step::Assoc);
    assert_eq!(assoc[0], 0);
    assert_eq!(
        &assoc[24..],
        &[
            0x21, 4, 10, 0, 0, 2, b'x', 255, 1, 8, 0x82, 0x84, 11, 22, 12, 18, 24, 36, 50, 4, 48,
            72, 96, 108
        ]
    );
    f.extend([45, 26]);
    let mut ht = [0; 26];
    ht[3] = 255;
    f.extend(ht);
    let high = parse(&f).request(LOCAL, Step::Assoc);
    assert_eq!(&high[assoc.len()..assoc.len() + 6], &[45, 26, 0, 0, 0, 255]);
    assert_eq!(
        &high[assoc.len() + 28..],
        &[221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0]
    );
}

#[test]
fn management_tfd_and_lowest_basic_cck_or_ofdm_rate() {
    let mut f = advertisement(AP);
    let ap = beacon(&wrap(&f), (6, -70)).unwrap();
    let tx = ap.tx(LOCAL, Step::Auth, 0x10000).unwrap();
    assert_eq!(&tx.cmd[..6], &[0x1c, 0, 0, 5, 30, 0]);
    assert_eq!(word(&tx.cmd, 16), Ok(0x420a));
    assert_eq!(word(&tx.cmd, 48), Ok(0x1000c));
    assert_eq!(&tx.cmd[60..90], &ap.request(LOCAL, Step::Auth));
    assert_eq!(tx.tfd[3], 3);
    for (i, addr, len) in [(4, 0x10000, 16), (10, 0x10010, 68), (16, 0x10054, 6)] {
        assert_eq!(word(&tx.tfd, i), Ok(addr));
        assert_eq!(
            u16::from_le_bytes(tx.tfd[i + 4..i + 6].try_into().unwrap()),
            len << 4
        );
    }
    assert_eq!(tx.count, [10, 0]);
    f[42..44].copy_from_slice(&[2, 4]);
    f[46] = 0x8c;
    let ap = beacon(&wrap(&f), (6, -42)).unwrap();
    let tx = ap.tx(LOCAL, Step::Assoc, 0x10100).unwrap();
    assert_eq!(ap.rate(), 12);
    assert_eq!(word(&tx.cmd, 16), Ok(0x400d));
    assert_eq!(tx.cmd[2], 1);
    assert_eq!(tx.cmd[56], 3);
    assert!(ap.tx(LOCAL, Step::Assoc, u32::MAX).is_err());
}

#[test]
fn mandatory_ack_fallbacks_do_not_change_management_rates() {
    let mut f = advertisement(AP);
    f[42..44].copy_from_slice(&[2, 4]);
    f[48] = 0x98; // 12 Mb/s basic, 6 Mb/s supported
    let ap = beacon(&wrap(&f), (6, -42)).unwrap();
    assert_eq!(ap.mac(LOCAL)[36], 0b101);
    assert_eq!(ap.rate(), 24);
    assert_eq!(
        word(&ap.tx(LOCAL, Step::Auth, 0x10000).unwrap().cmd, 16),
        Ok(0x4005)
    );
    assert_eq!(&ap.request(LOCAL, Step::Assoc)[34..42], &f[42..50]);
    f[48] = 24;
    f[55] = 0xec; // 54 Mb/s basic in Extended Supported Rates
    let ap = beacon(&wrap(&f), (6, -42)).unwrap();
    assert_eq!(ap.mac(LOCAL)[36], 0b10010101);
    f[45] = 0x96; // 11 Mb/s basic
    let ap = beacon(&wrap(&f), (6, -42)).unwrap();
    assert_eq!(ap.mac(LOCAL)[32], 0xf);
    assert_eq!(ap.rate(), 22);
}

fn response(code: u8, body: [u8; 6]) -> Vec<u8> {
    let mut f = vec![0; 24];
    f[0] = code;
    f[4..10].copy_from_slice(&LOCAL);
    f[10..16].copy_from_slice(&AP);
    f[16..22].copy_from_slice(&AP);
    f.extend(body);
    f
}

#[test]
fn early_reply_survives_tx_completion_but_mismatched_frames_do_not() {
    let ap = beacon(&wrap(&advertisement(AP)), (6, -50)).unwrap();
    let mut rx = wire::Events::default();
    rx.begin_exchange(Exchange::new(Step::Auth, LOCAL, &ap));
    let auth = response(0xb0, [0, 0, 2, 0, 0, 0]);
    for i in [0, 4, 10, 16, 24, 26] {
        let mut wrong = auth.clone();
        wrong[i] ^= 1;
        rx.page(&over_air(&wrong, 50)).unwrap();
    }
    rx.exchange.as_mut().unwrap().reply(&wrap(&auth), 1);
    assert!(rx.exchange.as_ref().unwrap().response.is_none());
    let mut data = [0; 44];
    data[0] = 1;
    data[36] = 1;
    let mut done = packet(0x1c, &data);
    done[7] = 5;
    done[6] = 1;
    rx.page(&done).unwrap();
    assert!(rx.exchange.as_ref().unwrap().tx.is_none());
    done[6] = 0;
    let mut both = over_air(&auth, 50);
    both.extend(done);
    rx.page(&both).unwrap();
    let exchange = rx.exchange.take().unwrap();
    assert_eq!(exchange.tx, Some(1));
    assert_eq!(exchange.response.unwrap().status, 0);
    let mut assoc = Exchange::new(Step::Assoc, LOCAL, &ap);
    assert!(assoc.completion(1, &data[..36]).is_err());
    assoc.reply(&wrap(&auth), 6);
    assert!(assoc.response.is_none());
    let mut complete = response(0x10, [0, 0, 0, 0, 42, 0xc0]);
    complete.extend([1, 2, 0x82, 0x84]);
    assoc.reply(&wrap(&complete), 6);
    assert_eq!(assoc.response.unwrap().aid, 42);
    assert_eq!(assoc.response.unwrap().validate(Step::Assoc), Ok(()));
    for aid in [0, 2008, 0x3fff] {
        let reply = association::Response { status: 0, aid };
        assert!(reply.validate(Step::Assoc).is_err());
    }
    let mut rejected = Exchange::new(Step::Auth, LOCAL, &ap);
    rejected.reply(&wrap(&response(0xb0, [0, 0, 2, 0, 13, 0])), 6);
    assert_eq!(rejected.response.unwrap().status, 13);
    assert!(rejected.response.unwrap().validate(Step::Auth).is_err());
}

#[test]
fn association_needs_complete_rates_only_for_status_zero() {
    let ap = beacon(&wrap(&advertisement(AP)), (6, -50)).unwrap();
    let mut assoc = Exchange::new(Step::Assoc, LOCAL, &ap);
    for ies in [
        &[][..],
        &[50, 1, 0x82],
        &[1, 0],
        &[1, 2, 0x82],
        &[1, 9, 2, 4, 11, 22, 12, 18, 24, 36, 48],
        &[1, 1, 0x82, 50],
        &[1, 1, 0x82, 1, 1, 0x84],
    ] {
        let mut f = response(0x10, [0, 0, 0, 0, 42, 0xc0]);
        f.extend(ies);
        assoc.reply(&wrap(&f), 6);
        assert!(assoc.response.is_none(), "{ies:?}");
    }
    assoc.reply(&wrap(&response(0x10, [0, 0, 17, 0, 0, 0])), 6);
    assert_eq!(assoc.response.unwrap().status, 17);
}

fn event_packet(id: u8, words: &[u32]) -> Vec<u8> {
    let data: Vec<_> = words.iter().flat_map(|x| x.to_le_bytes()).collect();
    let mut frame = packet(id, &data);
    if id == 0x29 {
        frame[6] = 29;
        frame[7] = 0;
    }
    frame
}

#[test]
fn immediate_association_command_matches_api36() {
    let body = association::session();
    let (cmd, _) = wire::command(0x29, 29, 0x10000, &body).unwrap();
    assert_eq!(&cmd[..4], &[0x29, 0, 29, 0]);
    assert_eq!(cmd.len(), 40);
    for (i, expected) in [0, 1, 0, 0, 50, 0, 1, 2000].into_iter().enumerate() {
        assert_eq!(word(&body, i * 4), Ok(expected));
    }
    assert_eq!(&body[32..], &[1, 0, 3, 8]);
}

#[test]
fn zero_add_status_waits_for_matching_start() {
    let mut rx = wire::Events::default();
    rx.pending = Some((0x29, 29));
    let start = event_packet(0x2a, &[123, 7, 42, 0, 1, 1]);
    rx.page(&start).unwrap();
    let mut add = event_packet(0x29, &[0, 0, 42, 0]);
    add[6] = 28;
    rx.page(&add).unwrap();
    assert_eq!(rx.pending, Some((0x29, 29)));
    add[6] = 29;
    rx.page(&add).unwrap();
    assert!(rx.pending.is_none());
    assert!(!rx.session_active);
    rx.page(&event_packet(0x2a, &[123, 7, 43, 0, 1, 1]))
        .unwrap();
    assert!(!rx.session_active);
    rx.page(&start).unwrap();
    assert!(rx.session_active);
    assert!(rx
        .page(&event_packet(0x2a, &[124, 7, 42, 0, 2, 1]))
        .is_err());
    assert!(!rx.session_active);
}

#[test]
fn event_reply_and_start_can_share_one_page() {
    for status in [0, 1] {
        let mut rx = wire::Events::default();
        rx.pending = Some((0x29, 29));
        let mut page = event_packet(0x29, &[status, 0, 42, 0]);
        page.extend(event_packet(0x2a, &[123, 7, 42, 0, 1, 1]));
        rx.page(&page).unwrap();
        assert!(rx.pending.is_none() && rx.session_active);
    }
}

#[test]
fn invalid_add_cannot_arm_a_later_start() {
    let mut failed = event_packet(0x29, &[0, 0, 42, 0]);
    failed[5] = 0x40;
    for reply in [
        failed,
        event_packet(0x29, &[2, 0, 42, 0]),
        event_packet(0x29, &[3, 0, 42, 0]),
        event_packet(0x29, &[0, 1, 42, 0]),
        event_packet(0x29, &[1, 0, 42, 1]),
        event_packet(0x29, &[0, 0, 42]),
        event_packet(0x29, &[1, 0, 42, 0, 0]),
    ] {
        let mut rx = wire::Events::default();
        rx.pending = Some((0x29, 29));
        assert!(rx.page(&reply).is_err());
        assert!(rx.pending.is_some());
        rx.page(&event_packet(0x2a, &[123, 7, 42, 0, 1, 1]))
            .unwrap();
        assert!(!rx.session_active);
    }
}

#[test]
fn failed_or_malformed_start_is_terminal() {
    for words in [
        &[123, 7, 42, 0, 1, 0][..],
        &[123, 7, 42, 1, 1, 1],
        &[123, 7, 42, 0, 1],
        &[123, 7, 42, 0, 1, 1, 0],
        &[123, 7, 42, 0, 3, 1],
    ] {
        let mut rx = wire::Events::default();
        rx.pending = Some((0x29, 29));
        rx.page(&event_packet(0x29, &[1, 0, 42, 0])).unwrap();
        assert!(rx.page(&event_packet(0x2a, words)).is_err());
        assert!(!rx.session_active);
    }
}

#[test]
fn setup_diagnostics_show_wire_values_and_hide_addresses() {
    let mut lines = Vec::new();
    let mut body = association::session();
    body[16] = 37; // Verify diagnostics read the submitted payload.
    association::log_setup(0x29, 29, &body, &mut |line| lines.push(line.to_owned()));
    assert!(lines[0].contains("group=0x00 id=0x29 Q0 slot=29 payload=36 B"));
    assert!(lines[1].contains("mac_ctx=0 action=1 type=0 apply_gp2=0 max_delay=37 TU depends_on=0"));
    assert!(lines[2].contains("interval=1 TU duration=2000 TU repeat=1 max_frags=0 policy=0x0803"));
    let mut rx = wire::Events::default();
    rx.pending = Some((0x29, 29));
    let mut page = event_packet(0x29, &[0, 0, 42, 0]);
    page.extend(event_packet(0x2a, &[123, 7, 42, 0, 1, 0]));
    assert_eq!(rx.page(&page), Err("time event not executed"));
    rx.log_time_event(&mut |line| lines.push(line.to_owned()));
    assert!(lines[3].contains("reply status=00000000 type=0 uid=42 mac_ctx=0"));
    assert!(lines[4].contains("gp2=123 session=7 uid=42 mac_ctx=0 action=0x1 status=0"));

    let ap = beacon(&wrap(&advertisement([0xaa; 6])), (6, -50)).unwrap();
    lines.clear();
    association::log_setup(0x28, 1, &ap.mac([0xbb; 6]), &mut |s| {
        lines.push(s.to_owned())
    });
    association::log_setup(0x18, 2, &ap.station(), &mut |s| lines.push(s.to_owned()));
    let output = lines.join("\n");
    assert_eq!(lines.len(), 2);
    assert!(!output.contains("setup +"));
    assert!(!output.contains(" aa") && !output.contains(" bb"));
}

#[test]
fn reply_must_match_command_queue_and_slot() {
    let mut rx = wire::Events::default();
    rx.pending = Some((0x10d, 7));
    for header in [
        [13, 1, 7, 0x80],
        [13, 1, 6, 0],
        [13, 1, 7, 1],
        [12, 1, 7, 0],
    ] {
        let mut frame = vec![4, 0, 0, 0];
        frame.extend(header);
        rx.page(&frame).unwrap();
        assert_eq!(rx.pending, Some((0x10d, 7)));
    }
    assert!(rx.page(&[4, 0, 0, 0, 13, 0x41, 7, 0]).is_err());
    rx.page(&[4, 0, 0, 0, 13, 1, 7, 0]).unwrap();
    assert!(rx.pending.is_none());
    rx.pending = Some((0x18, 8));
    assert!(rx.page(&[8, 0, 0, 0, 0x18, 0, 8, 0, 0, 0, 0, 0]).is_err());
    rx.page(&[8, 0, 0, 0, 0x18, 0, 8, 0, 1, 0, 0, 0]).unwrap();
    assert!(rx.pending.is_none());
}

#[path = "../../kernel/src/drivers/iwl8260/shutdown.rs"]
mod shutdown;
#[path = "../../kernel/src/drivers/iwl8260/timing.rs"]
mod timing;

use shutdown::{Readback, Shutdown, StopError};

const OFF: Readback = Readback {
    id: 0x24f38086,
    command_status: 0x00100402,
};
const ON: Readback = Readback {
    command_status: 0x00100406,
    ..OFF
};

#[test]
fn timeout_still_disables_master_and_retains_the_arena() {
    for attempts in [vec![OFF], vec![ON, OFF]] {
        let mut reads = attempts.into_iter();
        let result = Shutdown::default().stop(
            || (Err("STOP_MASTER timeout"), 0x200),
            || reads.next().unwrap(),
            || panic!("must not reset or reuse an active arena"),
        );
        assert_eq!(result, Err(StopError::Contained("STOP_MASTER timeout")));
        assert!(reads.next().is_none());
    }
}

#[test]
fn stuck_master_or_unreadable_pci_is_terminal_even_during_init() {
    for last in [
        ON,
        Readback { id: 0, ..OFF },
        Readback {
            command_status: u32::MAX,
            ..OFF
        },
    ] {
        for idle in [Ok(()), Err("STOP_MASTER timeout")] {
            let mut stop = Shutdown::default();
            let mut reads = [ON, last].into_iter();
            let err = stop
                .stop(
                    || (idle, 0x200),
                    || reads.next().unwrap(),
                    || panic!("no reset after a failed readback"),
                )
                .unwrap_err();
            let StopError::Unconfirmed(fault) = err else {
                panic!("boot would continue")
            };
            assert_eq!(fault.attempts, [ON, last]);
            assert_eq!(fault.reset, 0x200);
            assert_eq!(err.reason(), "PCI bus master disable unconfirmed");
            let mut lines = Vec::new();
            fault.report(|line| lines.push(line.to_owned()));
            assert_eq!(lines.len(), 5);
            assert!(lines[0].contains("HALT"));
            assert!(lines[1].contains("CSR_RESET (BAR0+0x20)=00000200"));
            assert!(lines[2].contains("COMMAND/STATUS[0x04]=00100406 BME(bit 2)=1"));
            assert!(lines[3].contains(&format!("PCI ID[0x00]={:08x}", last.id)));
            assert!(lines[4].contains("reboot into plain kui"));
            // INIT failed. Final cleanup must propagate this exact fault once more.
            assert_eq!(
                stop.stop(|| unreachable!(), || unreachable!(), || unreachable!()),
                Err(err)
            );
        }
    }
}

#[test]
fn recovered_disable_allows_regular_then_final_stop() {
    let mut stop = Shutdown::default();
    for attempts in [vec![ON, OFF], vec![OFF]] {
        let mut reads = attempts.into_iter();
        let mut did_reset = false;
        stop.stop(
            || (Ok(()), 0x300),
            || reads.next().unwrap(),
            || {
                did_reset = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(did_reset && reads.next().is_none());
    }
    let result = stop.stop(|| (Ok(()), 0x300), || OFF, || Err("TSC stalled".into()));
    assert_eq!(result, Err(StopError::Contained("TSC stalled")));
}

#[test]
fn missing_crystal_or_ratio_uses_bounded_rtc_sample_with_same_limits() {
    use timing::tsc_hz;
    assert_eq!(
        tsc_hz(38_400_000, 140, 2, || unreachable!()),
        Ok(2_688_000_000)
    );
    for args in [
        (0, 140, 2),
        (38_400_000, 0, 2),
        (38_400_000, 140, 0),
        (0, 0, 0),
    ] {
        let start = u32::MAX - 1000;
        assert_eq!(
            tsc_hz(args.0, args.1, args.2, || Some((
                start,
                start.wrapping_add(42_000_000)
            ))),
            Ok(2_688_000_000)
        );
    }
    for sample in [None, Some((0, 1_562_499)), Some((0, 156_250_001))] {
        assert!(tsc_hz(0, 0, 0, || sample).is_err());
    }
}

#[test]
fn wpa_requires_matching_network_and_emits_only_the_station_rsne() {
    let mut f = advertisement(AP);
    f[32] = 100;
    f[34] |= 16;
    f.extend([5, 4, 1, 2, 0, 0]);
    f.extend(wpa::RSNE);
    let mut ap = beacon(&wrap(&f), (6, -46)).unwrap();
    let plain = ap.request(LOCAL, Step::Assoc);
    assert!(ap.enable_wpa(b"other").is_err());
    assert_eq!(plain, ap.request(LOCAL, Step::Assoc));
    ap.enable_wpa(&[b'x', 255]).unwrap();
    let req = ap.request(LOCAL, Step::Assoc);
    assert_eq!(req[24], plain[24] | 16);
    assert_eq!(&req[plain.len()..], wpa::RSNE);
    ap.gp2 = 123;
    let b = ap.associated_mac(LOCAL, 42).unwrap();
    assert_eq!((b[4], b[52], b[100]), (2, 4, 1));
    assert_eq!(word(&b, 104), Ok(102523));
    assert_eq!(word(&b, 124), Ok(200));
    assert_eq!(word(&b, 136), Ok(42));
    let tx = ap.key_tx(LOCAL, 2, &[0; 121], 0x20000).unwrap();
    assert_eq!(&tx.cmd[..4], &[0x1c, 0, 2, 5]);
    assert_eq!(&tx.cmd[60..62], &[8, 1]);
    assert_eq!(&tx.cmd[64..70], &AP);
    assert_eq!(&tx.cmd[70..76], &LOCAL);
    assert_eq!(&tx.cmd[84..92], wpa::LLC);
    assert!(ap.key_tx(LOCAL, 3, &[0; 165], 0x20000).is_err());
    for off in [7, 13, 19, 20] {
        let mut ie = wpa::RSNE.to_vec();
        ie[off] ^= 64;
        assert!(!wpa::compatible(&ie));
    }
}

#[test]
fn associated_unicast_eapol_can_share_the_reply_page() {
    let ap = beacon(&wrap(&advertisement(AP)), (6, -50)).unwrap();
    let mut rx = wire::Events::default();
    rx.keys = Some(wire::KeyEvents::new(&ap, LOCAL));
    rx.begin_exchange(Exchange::new(Step::Assoc, LOCAL, &ap));
    let mut f = response(8, [0; 6]);
    f.truncate(24);
    f[1] = 2;
    f.extend(wpa::LLC);
    let mut m1 = [0u8; 99];
    m1[..9].copy_from_slice(&[2, 3, 0, 95, 2, 0, 0x8a, 0, 16]);
    m1[16] = 1;
    m1[17..49].fill(7);
    let header = f.len();
    f.extend(m1);
    for n in 0..m1.len() {
        assert!(wpa::key_body(&f[..header + n], &AP, &LOCAL).is_none());
    }
    rx.page(&over_air(&f, 44)).unwrap();
    assert!(rx.keys.as_ref().unwrap().body.is_none());
    let mut assoc = response(0x10, [0, 0, 0, 0, 42, 192]);
    assoc.extend([1, 1, 0x82]);
    let mut page = over_air(&assoc, 44);
    // A truncated descriptor and inconsistent length fields must not
    // displace the valid M1 even on the association response page.
    page.extend(over_air(&f[..header + 4], 44));
    for off in [3, 98] {
        let mut incomplete = f.clone();
        incomplete[header + off] += 1;
        page.extend(over_air(&incomplete, 44));
    }
    page.extend(over_air(&f, 44));
    rx.page(&page).unwrap();
    assert_eq!(**rx.keys.as_ref().unwrap().body.as_ref().unwrap(), m1);
    assert!(rx.page(&over_air(&f, 44)).is_err());
    for off in [0, 1, 4, 10, 16, 22, 24, 31, 33] {
        let mut bad = f.clone();
        bad[off] ^= 1;
        assert!(wpa::key_body(&bad, &AP, &LOCAL).is_none());
    }
    f[0] = 0x88;
    f.splice(24..24, [0, 0]);
    assert!(wpa::key_body(&f, &AP, &LOCAL).is_some());
    f[24] = 128;
    assert!(wpa::key_body(&f, &AP, &LOCAL).is_none());
}

#[path = "../../kernel/src/drivers/iwl8260/retry.rs"]
mod retry;

#[test]
fn typo_then_match_preserves_spaces_without_echoing_input() {
    let mut session = retry::Session::default();
    let mut fields = [
        b" sample ".to_vec(),
        b" sample".to_vec(),
        b" sample ".to_vec(),
        b" sample ".to_vec(),
    ]
    .into_iter();
    let mut lines = Vec::new();
    let password = session
        .passphrase(&mut |s| lines.push(s.to_owned()), || {
            Ok(zeroize::Zeroizing::new(fields.next().unwrap()))
        })
        .unwrap();
    assert_eq!(password.as_slice(), b" sample ");
    assert_eq!(
        lines.iter().filter(|s| s.contains("do not match")).count(),
        1
    );
    assert!(lines.iter().all(|s| !s.contains("sample")));
    assert!(fields.next().is_none());
}

#[test]
fn three_mismatches_stop_without_an_exchange() {
    let mut reads = 0;
    let result = retry::run(true, |input| {
        input.unwrap().passphrase(&mut |_| {}, || {
            reads += 1;
            Ok(zeroize::Zeroizing::new(vec![b'a' + reads; 8]))
        })?;
        panic!("mismatched fields reached the radio");
    });
    assert_eq!(reads, 6);
    assert_eq!(
        result,
        Err(StopError::Contained("passphrase attempts exhausted"))
    );
}

#[test]
fn local_corrections_and_radio_retry_share_three_pairs() {
    let mut calls = 0;
    let mut fields = [1, 2, 3, 3, 4, 5].into_iter();
    let result = retry::run(true, |input| {
        calls += 1;
        let session = input.unwrap();
        if calls == 1 {
            session.ssid = Some(zeroize::Zeroizing::new(vec![b'x']));
        }
        assert_eq!(session.ssid.as_ref().unwrap().as_slice(), b"x");
        session.passphrase(&mut |_| {}, || {
            Ok(zeroize::Zeroizing::new(vec![fields.next().unwrap(); 8]))
        })?;
        Ok(retry::Outcome::HandshakeFailed("M3 timeout"))
    });
    assert_eq!(calls, 2);
    assert_eq!(
        result,
        Err(StopError::Contained("passphrase attempts exhausted"))
    );
}

#[test]
fn retry_only_one_failed_handshake_after_clean_teardown() {
    use retry::Outcome::*;
    for succeed in [true, false] {
        let mut calls = 0;
        let result = retry::run(true, |input| {
            calls += 1;
            input
                .unwrap()
                .passphrase(&mut |_| {}, || Ok(zeroize::Zeroizing::new(vec![b'a'; 8])))?;
            Ok(if succeed && calls == 2 {
                Complete
            } else {
                HandshakeFailed("M3 timeout")
            })
        });
        assert_eq!(calls, 2);
        assert_eq!(result.is_ok(), succeed);
    }
    for why in [
        StopError::Contained("input cancelled"),
        StopError::Unconfirmed(shutdown::DmaFault {
            reset: 0,
            attempts: [OFF; 2],
        }),
    ] {
        let mut calls = 0;
        assert_eq!(
            retry::run(true, |_| {
                calls += 1;
                Err(why)
            }),
            Err(why)
        );
        assert_eq!(calls, 1);
    }
    retry::run(false, |input| {
        assert!(input.is_none());
        Ok(Complete)
    })
    .unwrap();
}

#[test]
fn local_hints_include_unlisted_names_and_never_enter_public_text() {
    let mut scan = survey::Survey::for_network(b"Z a!");
    for n in 0..9 {
        scan.observe(
            &wrap(&lab_beacon(AP, &[b'a' + n])),
            6,
            -20,
            0,
            &ChannelPlan::fixture(),
        );
    }
    scan.observe(
        &wrap(&lab_beacon(AP, b"abcde")),
        6,
        -87,
        0,
        &ChannelPlan::fixture(),
    );
    let mut hint = String::new();
    let _ = scan.finish(&mut |line, name| {
        assert!(!line.contains("first=") && !line.contains("length="));
        if line.is_empty() {
            hint = name.unwrap().to_owned();
        }
    });
    assert_eq!(
        hint,
        "length=4 first='Z' last='!' closest length minus requested=+1"
    );
    let mut plain = survey::Survey::default();
    plain.observe(
        &wrap(&advertisement(AP)),
        6,
        -40,
        0,
        &ChannelPlan::fixture(),
    );
    let mut row = false;
    plain
        .finish(&mut |line, name| {
            if name.is_some() {
                assert!(line.ends_with("requested=n/a"));
                assert_eq!(name, Some("0x78ff"));
                row = true;
            }
        })
        .unwrap();
    assert!(row);
}

fn lab_beacon(peer: [u8; 6], name: &[u8]) -> Vec<u8> {
    let mut f = advertisement(peer);
    f[32] = 100;
    f[34] |= 16;
    f[37] = name.len() as u8;
    f.splice(38..40, name.iter().copied());
    f.extend([5, 4, 1, 2, 0, 0]);
    f.extend(wpa::RSNE);
    f
}

fn lab_scan(
    name: &[u8],
    frames: &[(Vec<u8>, u8)],
) -> (firmware::Result<association::Beacon>, Vec<(String, String)>) {
    let mut rx = wire::Events::default();
    rx.begin_scan(Band::Low, &ChannelPlan::fixture()).unwrap();
    rx.survey = survey::Survey::for_network(name);
    for (frame, energy) in frames {
        rx.page(&over_air(frame, *energy)).unwrap();
    }
    let mut done = [0; 16];
    done[6] = 1;
    rx.page(&packet(0xf, &done)).unwrap();
    assert!(rx.complete);
    let mut lines = Vec::new();
    let selected = rx.survey.finish(&mut |line, display| {
        if !line.is_empty() {
            lines.push((line.to_owned(), display.unwrap_or_default().to_owned()))
        }
    });
    (selected, lines)
}

#[test]
fn requested_network_beats_louder_neighbour_in_either_order() {
    let mut frames = [
        (lab_beacon(LOCAL, b"neighbour"), 30),
        (lab_beacon(AP, b"my ap"), 79),
    ];
    for _ in 0..2 {
        let (result, lines) = lab_scan(b"my ap", &frames);
        let ap = result.unwrap();
        assert_eq!((ap.bssid, ap.dbm), (AP, -79));
        assert_eq!(lines[2].1, r#""neighbour""#);
        assert_eq!(lines[3].1, r#""my ap""#);
        assert!(lines[3].0.contains("channel=6 RSSI=-79 dBm requested=yes"));
        assert!(lines
            .iter()
            .all(|(line, _)| !line.contains("my ap") && !line.contains("neighbour")));
        frames.reverse();
    }
}

#[test]
fn missing_network_never_falls_back_or_logs_names() {
    let (result, lines) = lab_scan(
        b"wanted",
        &[
            (lab_beacon(AP, b"Wanted"), 36),
            (lab_beacon(LOCAL, b"evil\n\xff"), 49),
        ],
    );
    assert_eq!(
        result.err(),
        Some("requested network not found on scanned 2.4 or 5 GHz channels")
    );
    assert_eq!(lines[3].1, "0x6576696c0aff");
    assert!(lines[1].0.contains("absent from both"));
    assert!(lines[2..4]
        .iter()
        .all(|(line, _)| line.contains("requested=no")
            && !line.contains("Wanted")
            && !line.contains("evil")));
    assert!(lab_scan(b"wanted", &[]).0.is_err());
}

#[test]
fn same_name_selects_strongest_eligible_bssid() {
    let a = lab_beacon(AP, b"same");
    let b = lab_beacon(LOCAL, b"same");
    let (winner, lines) = lab_scan(b"same", &[(a.clone(), 65), (b, 42), (a, 70)]);
    assert_eq!(winner.unwrap().bssid, LOCAL);
    assert_eq!(lines.iter().filter(|(_, name)| !name.is_empty()).count(), 2);
    assert!(lines[2].0.contains("RSSI=-42"));
    assert!(lines[1].0.contains("2.4 GHz only"));
}

#[test]
fn single_requested_ap_and_incompatible_lookalikes() {
    let good = lab_beacon(AP, b"same");
    let ap = lab_scan(b"same", &[(good.clone(), 65)]).0.unwrap();
    assert_eq!(ap.bssid, AP);
    assert!(ap.request(LOCAL, Step::Assoc).ends_with(wpa::RSNE));
    let mut open = lab_beacon(LOCAL, b"same");
    open.truncate(open.len() - wpa::RSNE.len());
    let mut rates = lab_beacon(LOCAL, b"same");
    rates[44] = 0xff;
    let mut ibss = lab_beacon(LOCAL, b"same");
    ibss[34] ^= 3;
    let mut frames = vec![(open, 30), (rates, 25), (ibss, 35)];
    let (bad, lines) = lab_scan(b"same", &frames);
    assert!(bad.err().unwrap().contains("heard but no compatible"));
    assert!(lines[2].0.contains("requested=yes"));
    frames.push((good, 65));
    assert_eq!(lab_scan(b"same", &frames).0.unwrap().bssid, AP);
}

#[test]
fn requested_ap_beyond_eight_names_still_wins_and_is_shown() {
    let mut frames: Vec<_> = (0..12)
        .map(|n| (lab_beacon([2, 0, 0, 0, 0, n], &[b'a' + n]), 20 + n))
        .collect();
    frames.push((lab_beacon([2, 0, 0, 0, 0, 99], b"wanted"), 80));
    let (winner, lines) = lab_scan(b"wanted", &frames);
    assert_eq!(winner.unwrap().dbm, -80);
    let names: Vec<_> = lines.iter().filter(|(_, name)| !name.is_empty()).collect();
    assert_eq!(names.len(), 13);
    assert_eq!(names[12].1, r#""wanted""#);
    assert!(names[12].0.contains("requested=yes"));
}

#[test]
fn hidden_placeholder_is_not_selectable_and_off_channel_frames_are_ignored() {
    let mut scan = survey::Survey::for_network(b"wanted");
    scan.observe(
        &wrap(&lab_beacon(AP, b"")),
        6,
        -30,
        0,
        &ChannelPlan::fixture(),
    );
    scan.observe(
        &wrap(&lab_beacon(AP, b"wanted")),
        7,
        -40,
        0,
        &ChannelPlan::fixture(),
    );
    let mut frame = lab_beacon(AP, b"wanted");
    // Remove the DS channel IE so only the receive channel can reject it.
    let pos = frame.len() - wpa::RSNE.len() - 6 - 3;
    assert_eq!(&frame[pos..pos + 3], &[3, 1, 6]);
    frame.drain(pos..pos + 3);
    for channel in [0, 14, 35, 52, 144, 166, 292] {
        scan.observe(&wrap(&frame), channel, -20, 0, &ChannelPlan::fixture());
    }
    assert_eq!(scan.snapshot().len(), 1);
    let mut names = 0;
    let result =
        scan.finish(&mut |line, name| names += usize::from(!line.is_empty() && name.is_some()));
    assert_eq!(names, 0);
    assert_eq!(
        result.err(),
        Some("requested network not found on scanned 2.4 or 5 GHz channels")
    );
}

fn high_beacon(channel: u8) -> Vec<u8> {
    let mut f = lab_beacon(AP, b"test");
    // Replace the 2.4 GHz rate and DS elements with eight OFDM rates.
    f.splice(
        42..61,
        [1, 8, 0x8c, 18, 0x98, 36, 0xb0, 72, 96, 108, 3, 1, channel],
    );
    f
}

#[test]
fn high_band_context_and_auth_use_only_ofdm() {
    for &channel in Band::High.channels() {
        let mut f = high_beacon(channel);
        let mut ap = beacon(&wrap(&f), (channel.into(), -55)).unwrap();
        ap.enable_wpa(b"test").unwrap();
        assert_eq!(&ap.phy()[16..18], &[0, channel]);
        assert_eq!((ap.mac(LOCAL)[32], ap.mac(LOCAL)[36]), (0, 0x15));
        assert_eq!(ap.rate(), 12);
        for step in [Step::Auth, Step::Assoc] {
            assert_eq!(
                word(&ap.tx(LOCAL, step, 0x10000).unwrap().cmd, 16),
                Ok(0x400d)
            );
        }
        let request = ap.request(LOCAL, Step::Assoc);
        assert_eq!(
            &request[34..44],
            &[1, 8, 0x8c, 18, 0x98, 36, 0xb0, 72, 96, 108]
        );
        assert!(request.ends_with(wpa::RSNE));
        f[45] = 2;
        assert!(!beacon(&wrap(&f), (channel.into(), -55))
            .unwrap()
            .rates
            .contains(&2));
        f[45] = 0x82;
        assert!(beacon(&wrap(&f), (channel.into(), -55)).is_none());
    }
}

#[test]
fn scan_passes_share_selection_but_reset_completion_and_filter_late_traffic() {
    let mut high = over_air(&high_beacon(149), 40);
    high[8 + 22] = 149;
    let low = over_air(&lab_beacon(LOCAL, b"test"), 72);
    let mut done = [0; 16];
    done[6] = 1;
    for low_present in [false, true] {
        let mut rx = wire::Events::default();
        rx.survey = survey::Survey::for_network(b"test");
        rx.begin_scan(Band::Low, &ChannelPlan::fixture()).unwrap();
        assert!(rx.begin_scan(Band::High, &ChannelPlan::fixture()).is_err());
        rx.page(&high).unwrap();
        assert!(rx.survey.result.is_none());
        if low_present {
            rx.page(&low).unwrap();
        }
        rx.page(&packet(0xf, &done)).unwrap();
        rx.begin_scan(Band::High, &ChannelPlan::fixture()).unwrap();
        assert!(!rx.complete);
        rx.page(&low).unwrap();
        rx.page(&high).unwrap();
        rx.page(&packet(0xf, &done)).unwrap();
        assert!(rx.complete);
        let mut lines = Vec::new();
        let ap = rx
            .survey
            .finish(&mut |s, _| lines.push(s.to_owned()))
            .unwrap();
        assert_eq!((ap.channel, ap.dbm), (149, -40));
        assert!(lines
            .iter()
            .any(|s| s.contains("channel=149 RSSI=-40 dBm requested=yes")));
        assert!(lines[1].contains(if low_present {
            "both 2.4 GHz and 5 GHz"
        } else {
            "5 GHz only"
        }));
    }
}

#[path = "iwl8260/protected_data.rs"]
mod protected_data;

#[test]
fn one_shot_upload_requires_clean_build_and_valid_credential() {
    use zeroize::Zeroizing;
    let seal = |input: &[u8]| vault::Vault::seal(input, Zeroizing::new([7; 32]));
    let build = "a".repeat(40);
    for len in [31, 65] {
        assert!(seal(&vec![b'x'; len]).is_err());
    }
    let mut bad = vec![b'x'; 32];
    bad[19] = b'\r';
    assert!(seal(&bad).is_err());
    for len in [32, 43, 64] {
        let mut credential = vec![b'x'; len];
        credential[1] = b'_';
        credential[3] = b'-';
        let new = || seal(&credential).unwrap();
        assert!(new().post("dirty", b"x").is_err());
        assert!(new().post(&build, &credential).is_err());
        assert!(new().post(&build, &[]).is_err());
        assert!(new().post(&build, &vec![b'x'; 61441]).is_err());
        let body = vec![b'f'; 61440];
        let mut session = retry::Session::default();
        session.vault = Some(new());
        let req = session.vault.take().unwrap().post(&build, &body).unwrap();
        assert!(session.vault.is_none());
        assert!(req.len() <= 65536);
        let cut = req.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        assert!(req[..cut].ends_with(&credential));
        assert!(req[cut + 4..] == body);
        let header = std::str::from_utf8(&req[..cut]).unwrap();
        assert!(header.contains("Content-Length: 61440\r\n"));
        assert!(header.contains(&format!("X-Kui-Build: {build}\r\n")));
    }
}

#[test]
fn lab_record_is_fixed_size_and_rejects_missing_or_modified_data() {
    use log_record::{present, provision, unlock, MISSING, SIZE};
    assert_eq!(MISSING, "lab-log: ERROR no stored token, upload skipped");
    assert_eq!(present(&[]), Ok(false));
    assert_eq!(present(&[0; SIZE]), Ok(false));
    assert!(present(&[0; SIZE - 1]).is_err());
    assert!(present(&[1; SIZE + 1]).is_err());
    let phrase = b"synthetic unlock phrase";
    let credential = [b'x'; 43];
    let mut record = provision(&credential, phrase, [7; 16]).unwrap();
    assert_eq!(record.len(), 104);
    assert_eq!(present(&record), Ok(true));
    let mut damaged = record;
    damaged[0] ^= 1;
    assert!(present(&damaged).is_err());
    assert!(!record.windows(credential.len()).any(|w| w == credential));
    assert!(unlock(&record, phrase).is_some_and(|p| *p == credential));
    record[55] ^= 1;
    assert!(unlock(&record, phrase).is_none());
}

#[test]
fn https_wait_shares_the_session_deadline_even_across_tsc_wrap() {
    let start = u64::MAX - 20_000;
    let deadline = timing::HttpsDeadline {
        start,
        ticks_per_us: 2400,
        limit_us: 15_000_000,
    };
    let at = |us: u64| start.wrapping_add(us * 2400);
    assert_eq!(deadline.tx_wait(at(0)), Ok((400_000, "CCMP TX timeout")));
    assert_eq!(
        deadline.tx_wait(at(14_990_000)),
        Ok((10_000, "HTTPS boot deadline"))
    );
    assert_eq!(
        deadline.tx_wait(at(14_999_999)),
        Ok((1, "HTTPS boot deadline"))
    );
    assert_eq!(
        deadline.elapsed_us(at(15_000_000)),
        Err("HTTPS boot deadline")
    );
    assert!(deadline.tx_wait(at(15_000_001)).is_err());
}

#[test]
fn lab_http_requires_final_status_and_complete_headers() {
    let head = |s: &str| {
        let mut bytes = s.bytes();
        reply::response(|| bytes.next(), None)
    };
    let early = "HTTP/1.1 103 Early Hints\r\nLink: </file>\r\n\r\n";
    let accepted = "HTTP/1.1 201 Created\r\nContent-Length: 9\r\n\r\n";
    assert_eq!(head(accepted), Some(201));
    assert_eq!(
        head(&format!("{early}HTTP/1.1 100 Continue\r\n\r\n{accepted}")),
        Some(201)
    );
    assert_eq!(head("HTTP/1.0 204 No Content\r\n\r\n"), Some(204));
    assert_eq!(head(&format!("{}{accepted}", early.repeat(300))), None);
    for bad in [
        early,
        "HTTP/1.1 101 Switching Protocols\r\n\r\nHTTP/1.1 201 OK\r\n\r\n",
        "HTTP/1.1 201 Created\r\n",
        "HTTP/1.1 201 Created\r\nX: a\r\n",
        "HTTP/1.1 201 Created\r\nmalformed\r\n\r\n",
        "HTTP/1.1 201 Created\r\nContent-Length: 7\r\nTransfer-Encoding: chunked\r\n\r\n",
        "HTTP/1.1 201 Created\r\nContent-Length: 7\r\nContent-Length: 7\r\n\r\n",
        "HTTP/1.1 201 Created\n\n",
        "HTTP/1.1 2010 Invalid\r\n\r\n",
    ] {
        assert_eq!(head(bad), None);
    }
}

#[test]
fn lab_response_never_displays_arbitrary_headers_or_body() {
    fn show(code: u16, message: &str) -> String {
        let response = format!("HTTP/1.1 {code} Fixture\r\n{message}");
        let mut bytes = response.bytes();
        let mut out = [0xff; 256];
        assert_eq!(reply::response(|| bytes.next(), Some(&mut out)), Some(code));
        reply::diagnostic(code, &"d".repeat(40), &out).into()
    }
    let hidden = "[response unavailable or redacted]";
    let error = r#"{"error":401}"#;
    assert_eq!(
        show(401, &format!("Content-Length: 13\r\n\r\n{error}")),
        error
    );
    assert_eq!(
        show(401, &format!("Content-Length: 20\r\n\r\n{error}")),
        hidden
    );
    assert_eq!(show(401, &format!("\r\n{error}")), hidden);
    assert_eq!(show(401, &format!("\r\n{error}\r")), hidden);
    assert_eq!(show(401, &format!("\r\n{error}\nprivate")), error);
    assert_eq!(show(401, &format!("\r\n{error}\r\nprivate")), error);
    assert_eq!(show(401, "\r\nBearer private\n"), hidden);
    assert_eq!(show(401, &format!("\r\n{error}private\n")), hidden);
    assert_eq!(show(403, &format!("\r\n{error}\n")), hidden);
    let chunks = "Transfer-Encoding: chunked\r\n\r\n4\r\n{\"er\r\n9\r\nror\":401}";
    for tail in ["", "\r\n", "\r\n0\r\n", "\r\n1\r\n", "\r\nxyz\r\n"] {
        assert_eq!(show(401, &format!("{chunks}{tail}")), hidden);
    }
    assert_eq!(show(401, &format!("{chunks}\r\n0\r\n\r\n")), error);
    assert_eq!(
        show(401, &format!("{chunks}\r\n0\r\nX: private\r\n\r\n")),
        error
    );
    let stamp = "2026-12-15T12:00:00.123Z";
    let success = format!(r#"{{"timestamp":"{stamp}","build":"{}"}}"#, "d".repeat(40));
    assert_eq!(show(201, "\r\n"), hidden);
    assert_eq!(show(201, &format!("\r\n{success}\n")), success);
    assert_eq!(
        show(
            201,
            &format!("\r\n{}\n", success.replace(stamp, "not-a-time"))
        ),
        hidden
    );
    assert_eq!(
        show(
            201,
            &format!("\r\n{}\n", success.replace(&"d".repeat(40), "private"))
        ),
        hidden
    );
}

#[test]
fn lab_json_requires_a_complete_bounded_body() {
    for (wire, ok) in [
        ("Content-Length: 2\r\n\r\n{}", true),
        (
            "Transfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1\r\n}\r\n0\r\n\r\n",
            true,
        ),
        ("Transfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n", false),
        ("Content-Length: 3\r\n\r\n{}", false),
        ("Content-Length: 3\r\n\r\n{} ", false),
        ("\r\n{}", false),
    ] {
        let mut buf = [0; 2];
        let mut used = 42;
        let input = format!("HTTP/1.1 200 OK\r\n{wire}");
        let mut input = input.bytes();
        let status = reply::json(|| input.next(), &mut buf, &mut used);
        assert_eq!(status, ok.then_some(200));
        assert_eq!(used, if ok { 2 } else { 0 });
        if ok {
            assert_eq!(&buf, b"{}");
        }
    }
}

#[test]
fn monid_and_pages_vaults_are_not_interchangeable() {
    let key = [b'Z'; 512];
    let phrase = b"test prompt only";
    let mut data = log_record::provision_monid(&key, phrase, [7; 16]).unwrap();
    assert!(log_record::present(&data).is_err());
    let vault = log_record::MonidKey::derive(&data, phrase).unwrap();
    assert!(vault.open(&data).unwrap().as_slice() == key);
    data[112] ^= 1;
    assert!(vault.open(&data).is_none());
}

#[test]
fn one_network_retry_only_after_contained_teardown() {
    use retry::Outcome::*;
    for fail_twice in [false, true] {
        let mut count = 0;
        let result = retry::run(true, |session| {
            assert!(session.is_some());
            count += 1;
            Ok(if count == 1 || fail_twice {
                NetworkFailed("DHCP ACK timeout")
            } else {
                Complete
            })
        });
        assert_eq!(count, 2);
        assert_eq!(result.is_err(), fail_twice);
    }
}

#[test]
fn gateway_http_bounds_the_stream_and_requires_complete_relay_json_transport() {
    #[derive(Default)]
    struct Body(u16, Vec<u8>);
    impl reply::Sink for Body {
        fn status(&mut self, code: u16) {
            self.0 = code;
        }
        fn byte(&mut self, b: u8) -> Option<bool> {
            self.1.push(b);
            Some(false)
        }
    }
    fn read(raw: &str) -> Option<Body> {
        let mut body = Body::default();
        let mut it = raw.bytes();
        reply::stream(|| it.next(), &mut body)?;
        Some(body)
    }
    let ok=read("HTTP/1.1 103 Early\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1\r\n}\r\n0\r\n\r\n").unwrap();
    assert_eq!(ok.0, 200);
    assert_eq!(ok.1, b"{}");
    for code in [204, 401, 404, 409, 429, 503] {
        let reply = read(&format!("HTTP/1.1 {code} Status\r\n\r\nignored")).unwrap();
        assert_eq!(reply.0, code);
        assert!(reply.1.is_empty());
    }
    for body in [
        "Content-Length: 3\r\n\r\n{}",
        "Transfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n",
        "Transfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n{}",
    ] {
        assert!(read(&format!("HTTP/1.1 200 OK\r\n{body}")).is_none());
    }
    assert!(read(&format!(
        "HTTP/1.1 200 OK\r\nContent-Length: 65536\r\n\r\n{}",
        "x".repeat(65536)
    ))
    .is_none());
}

#[test]
fn auth_timeout_retries_once_and_keeps_q5_in_order() {
    let ap = beacon(&wrap(&advertisement(AP)), (6, -50)).unwrap();
    let mut events = wire::Events::default();
    let timeout = "matching response timeout";
    let completion = |slot| {
        let mut data = [0; 44];
        data[0] = 1;
        data[36] = 1;
        let mut p = packet(0x1c, &data);
        p[7] = 5;
        p[6] = slot;
        p
    };
    events.begin_exchange(Exchange::new(Step::Auth, LOCAL, &ap));
    assert!(!events.retry_auth(Step::Auth, timeout));
    events.page(&completion(0)).unwrap();
    assert_eq!(events.timeout_detail(), "no frame arrived");
    let wrong = response(0xb0, [0, 0, 1, 0, 0, 0]);
    events.page(&over_air(&wrong, 50)).unwrap();
    assert_eq!(events.timeout_detail(), "frame arrived but did not match");
    assert!(!events.retry_auth(Step::Auth, "TX completion timeout"));
    assert!(!events.retry_auth(Step::Assoc, timeout));
    assert!(events.retry_auth(Step::Auth, timeout));
    events.begin_exchange(Exchange::new(Step::Auth, LOCAL, &ap));
    assert_eq!(events.exchange_frames, 0);
    events.page(&completion(0)).unwrap();
    assert_eq!(events.exchange.as_ref().unwrap().tx, None);
    events.page(&completion(1)).unwrap();
    assert_eq!(events.exchange.as_ref().unwrap().tx, Some(1));
    assert!(!events.retry_auth(Step::Auth, timeout));
    let auth = response(0xb0, [0, 0, 2, 0, 0, 0]);
    events.page(&over_air(&auth, 50)).unwrap();
    assert_eq!(
        events.exchange.as_ref().unwrap().response.unwrap().status,
        0
    );
    events.begin_exchange(Exchange::new(Step::Assoc, LOCAL, &ap));
    events.page(&completion(2)).unwrap();
    assert_eq!(events.exchange.as_ref().unwrap().tx, Some(1));
    assert_eq!(events.queue_slot(5), 6);
    assert_eq!(events.queue_slot(255), 0);
}

#[test]
fn desktop_survey_distinguishes_open_locked_and_compatible_beacons() {
    use survey::Security;
    let mut scan = survey::Survey::default();
    let mut open = advertisement(AP);
    let mut locked = advertisement(LOCAL);
    locked[34] |= 16;
    locked[39] = 1;
    scan.observe(&wrap(&open), 6, -71, 1, &ChannelPlan::fixture());
    scan.observe(&wrap(&locked), 6, -57, 1, &ChannelPlan::fixture());
    scan.observe(
        &wrap(&lab_beacon([2, 3, 4, 5, 6, 7], &[4, 5])),
        6,
        -41,
        1,
        &ChannelPlan::fixture(),
    );
    // An invalid FCS must not replace the real reading.
    open[38] = 9;
    let mut bad = wrap(&open);
    bad.truncate(bad.len() - 4);
    scan.observe(&bad, 6, -20, 1, &ChannelPlan::fixture());
    let rows = scan.snapshot();
    assert_eq!(rows.len(), 3);
    assert!(rows[0].security == Security::Wpa2 && rows[0].dbm == -41);
    assert!(rows[1].security == Security::Locked);
    assert!(rows[2].security == Security::Open);
}

#[test]
fn desktop_join_requires_fresh_exact_bssid_band_and_channel() {
    let frame = lab_beacon(AP, &[1, 2, 3]);
    let mut other = frame.clone();
    let ds = other.windows(3).position(|ie| ie == [3, 1, 6]).unwrap();
    other[ds + 2] = 11;
    let mut scan = survey::Survey::for_network(&[1, 2, 3]).select(Some(survey::Identity {
        band: Band::Low,
        channel: 6,
        bssid: AP,
    }));
    scan.observe(&wrap(&other), 11, -65, 2, &ChannelPlan::fixture());
    scan.observe(
        &wrap(&lab_beacon(LOCAL, &[1, 2, 3])),
        6,
        -20,
        2,
        &ChannelPlan::fixture(),
    );
    assert!(scan.result.is_none());
    scan.observe(&wrap(&frame), 6, -65, 3, &ChannelPlan::fixture());
    let ap = scan.result.unwrap();
    let joined = survey::Row::associated(&ap);
    assert_eq!(joined.name.as_slice(), &[1, 2, 3]);
    assert_eq!((joined.identity.channel, joined.dbm, ap.gp2), (6, -65, 3));
}

#[test]
fn lab_join_rechecks_both_bands_for_a_stronger_eligible_ap() {
    let mut scan = survey::Survey::for_network(b"test");
    scan.observe(
        &wrap(&lab_beacon(LOCAL, b"test")),
        6,
        -70,
        1,
        &ChannelPlan::fixture(),
    );
    scan.observe(&wrap(&high_beacon(40)), 40, -51, 2, &ChannelPlan::fixture());
    assert_eq!(scan.result.unwrap().channel, 40);
}

#[test]
fn flr_delay_accepts_a_late_wakeup_but_rejects_a_stalled_counter() {
    let mut reads = [0, 0, 99_999, 101_500].into_iter();
    assert_eq!(timing::delay(100_000, 1, || reads.next().unwrap()), Ok(()));
    assert!(reads.next().is_none());
    assert_eq!(timing::delay(1, 1, || 0), Err("TSC stalled"));
}

#[test]
fn q0_reply_only_captures_requested_slot_and_preserves_async_neighbors() {
    let mut rx = wire::Events::default();
    assert!(rx.expect_reply(0x17, 1).is_err());
    rx.expect_reply(0x88, 7).unwrap();
    rx.pending = Some((0x88, 7));
    let response = |slot, data: &[u8]| {
        let mut p = packet(0x88, data);
        p[6] = slot;
        p[7] = 0;
        p
    };
    let mut page = response(6, &[99; 8]);
    page.extend(packet(4, &[]));
    page.extend(response(7, &[5; 8]));
    page.extend(packet(0x6b, &[1, 0, 2, 0, 5, 6]));
    rx.page(&page).unwrap();
    assert!(rx.init_done && rx.pending.is_none());
    assert_eq!(rx.reply.take().unwrap(), [5; 8]);
    assert_eq!(rx.calibration.len(), 1);
    rx.expect_reply(0x88, 8).unwrap();
    rx.pending = Some((0x88, 8));
    assert!(rx.page(&response(8, &[0; 2057])).is_err());
    assert!(rx.reply.is_none());
}

#[test]
fn phy_context_shared_only_within_authorized_pass_and_invalidated_on_change() {
    let mut rx = wire::Events::default();
    let plan = ChannelPlan::fixture();
    rx.begin_scan(Band::Low, &plan).unwrap();
    let mut first = over_air(&advertisement(AP), 50);
    first[12..16].copy_from_slice(&123u32.to_le_bytes());
    rx.page(&first).unwrap();
    let bare = packet(0xc1, &wrap(&lab_beacon(LOCAL, b"two")));
    rx.page(&bare).unwrap();
    assert_eq!(rx.survey.snapshot().len(), 2);
    assert_eq!(rx.survey.result.as_ref().unwrap().gp2, 123);
    for ch in [40, 14, 0] {
        let mut wrong = first[..128].to_vec();
        wrong[30] = ch;
        rx.page(&wrong).unwrap();
        rx.page(&packet(0xc1, &wrap(&lab_beacon(AP, b"bad"))))
            .unwrap();
        assert_eq!(rx.survey.snapshot().len(), 2);
    }
    rx.page(&first).unwrap();
    rx.page(&packet(0xc0, &first[8..8 + 67])).unwrap(); // decodable prefix, incomplete PHY
    rx.page(&packet(0xc1, &wrap(&lab_beacon(AP, b"bad"))))
        .unwrap();
    assert_eq!(rx.survey.snapshot().len(), 2);
    rx.page(&packet(0xc9, &[])).unwrap();
    assert!(rx.scanning);
}

fn chub(group: u8) -> Vec<u8> {
    let mut p = packet(0xc9, &[0x42, 0x41, 5, 0]);
    p[5] = group;
    p
}

#[test]
fn chub_does_not_cancel_passive_scan_or_clear_its_phy() {
    for group in [0, 1] {
        let mut rx = wire::Events::default();
        let notice = chub(group);
        rx.page(&notice).unwrap();
        rx.begin_scan(Band::Low, &ChannelPlan::fixture()).unwrap();
        let frame = over_air(&advertisement(AP), 50);
        rx.page(&frame[..128]).unwrap();
        rx.page(&notice).unwrap();
        rx.page(&frame[128..]).unwrap();
        assert_eq!(rx.survey.result.as_ref().unwrap().bssid, AP);
        let mut done = [0; 16];
        done[6] = 1;
        rx.page(&packet(0xf, &done)).unwrap();
        rx.page(&notice).unwrap();
        assert!(rx.complete && !rx.scanning);
    }
}

#[test]
fn chub_and_mcc_reply_share_a_page_in_either_order() {
    for group in [0, 1] {
        for first in [true, false] {
            let mut rx = wire::Events::default();
            rx.expect_reply(0xc8, 7).unwrap();
            rx.pending = Some((0xc8, 7));
            let mut response = packet(0xc8, &[0x23; 20]);
            response[6..8].copy_from_slice(&[7, 0]);
            let notice = chub(group);
            let page = if first {
                [notice, response]
            } else {
                [response, notice]
            };
            rx.page(&page.concat()).unwrap();
            assert_eq!(rx.reply.take().unwrap(), [0x23; 20]);
            assert!(rx.pending.is_none());
            assert!(rx.needs_profile());
            assert!(rx.check_policy().is_ok());
            assert!(rx.check_tx().is_err());
        }
    }
}

fn lar_board() -> regulatory::BoardProfile {
    regulatory::BoardProfile::read(0x00330000, &mut |_| {}, |cmd| {
        let offset = u16::from_le_bytes([cmd[4], cmd[5]]) as usize;
        let section = match cmd[2] {
            1 => 0xe39u32.to_le_bytes().to_vec(),
            3 => {
                let mut flags = vec![0; 2576];
                flags[..102].copy_from_slice(&0x109u16.to_le_bytes().repeat(51));
                flags[2574] = 1;
                flags
            }
            12 => vec![0, 0, 0, 0, 7, 0, 0, 0],
            _ => unreachable!(),
        };
        let payload = &section[offset..section.len().min(offset + 2048)];
        let mut r = vec![0; 8];
        r[..2].copy_from_slice(&cmd[4..6]);
        r[2..4].copy_from_slice(&(payload.len() as u16).to_le_bytes());
        r.extend_from_slice(payload);
        Ok(r)
    })
    .unwrap()
}

// Latitude trace: two source-5 hints, straddling GET_CURRENT. The
// firmware's actual grant is the source-7 world profile, not the hint.
#[test]
fn chub_prejoin_refresh_obeys_channel_8_even_with_trailing_notices() {
    let board = lar_board();
    let mut frame = advertisement(AP);
    *frame.last_mut().unwrap() = 8;
    for order in 0..3 {
        for allowed in [true, false] {
            let mut rx = wire::Events::default();
            let mut ap = beacon(&wrap(&frame), (8, -58)).unwrap();
            ap.authorize(&ChannelPlan::fixture()).unwrap();
            let mut notice = packet(0xc9, &[0x47, 0x45, 5, 0]);
            notice[3] = 0xb8;
            rx.page(&notice).unwrap();
            let mut lines = Vec::new();
            rx.log_chub(&mut |s| lines.push(s.to_owned()));
            assert!(rx.needs_profile());
            rx.expect_reply(0xc8, 7).unwrap();
            rx.pending = Some((0xc8, 7));
            let mut profile = vec![0; 16 + 51 * 4];
            profile[7] = 7;
            profile[12] = 51;
            let slot = 16 + 7 * 4;
            let rule = if allowed { 0x109u32 } else { 1 };
            profile[slot..slot + 4].copy_from_slice(&rule.to_le_bytes());
            let mut reply = packet(0xc8, &profile);
            reply[6..8].copy_from_slice(&[7, 0]);
            match order {
                0 => rx.page(&[notice.clone(), reply].concat()).unwrap(),
                1 => rx.page(&[reply, notice.clone()].concat()).unwrap(),
                _ => rx.page(&reply).unwrap(),
            }
            let plan = rx.finish_join_refresh(&board, false).unwrap();
            if order == 2 {
                rx.page(&notice).unwrap();
            }
            rx.log_chub(&mut |s| lines.push(s.to_owned()));
            assert_eq!(
                lines,
                ["wifi: CHUB id=00c9 flags=b8000000 len=4 mcc=4547 source=5 n=1"; 2]
            );
            let result = rx.arm_station(&mut ap, &plan);
            if !allowed {
                assert_eq!(result, Err("channel not permitted for association"));
                assert!(rx.check_tx().is_err());
                assert!(ap.tx(LOCAL, Step::Auth, 0x1000).is_err());
                continue;
            }
            result.unwrap();
            rx.page(&notice).unwrap(); // same hint on a PHY setup page
            rx.check_policy().unwrap();
            rx.begin_exchange(Exchange::new(Step::Auth, LOCAL, &ap));
            rx.check_tx().unwrap();
            ap.tx(LOCAL, Step::Auth, 0x1000).unwrap();
            rx.page(&notice).unwrap(); // no permanent exemption once auth starts
            assert!(rx.check_tx().is_err());
        }
    }
}

#[test]
fn chub_bad_refresh_or_changed_hint_never_arms_the_cached_plan() {
    let board = lar_board();
    for replacement in [chub(1), packet(0xc9, &[])] {
        let mut rx = wire::Events::default();
        let mut ap = beacon(&wrap(&high_beacon(40)), (40, -45)).unwrap();
        let cached = ChannelPlan::fixture();
        let hint = packet(0xc9, &[0x47, 0x45, 5, 0]);
        rx.page(&hint).unwrap();
        rx.expect_reply(0xc8, 3).unwrap();
        rx.pending = Some((0xc8, 3));
        assert!(rx.finish_join_refresh(&board, false).is_err());
        let mut profile = vec![0; 16 + 16 * 4];
        profile[12] = 16;
        profile[16 + 15 * 4..].copy_from_slice(&0x109u32.to_le_bytes());
        for status in [2, 0] {
            profile[0] = status;
            let mut reply = packet(0xc8, &profile);
            reply[6..8].copy_from_slice(&[3, 0]);
            rx.page(&reply).unwrap();
            let result = rx.finish_join_refresh(&board, false);
            if status == 2 {
                assert!(result.is_err());
                assert!(rx.needs_profile());
                assert!(rx.arm_station(&mut ap, &cached).is_err());
                rx.expect_reply(0xc8, 3).unwrap();
                rx.pending = Some((0xc8, 3));
            } else {
                rx.arm_station(&mut ap, &result.unwrap()).unwrap();
                rx.page(&replacement).unwrap();
                rx.page(&hint).unwrap(); // cannot clear an intervening change
                assert!(rx.check_policy().is_err());
                assert!(rx.check_tx().is_err());
            }
        }
    }
}

#[test]
fn chub_logs_only_bounded_metadata_and_never_grants_tx() {
    let mut rx = wire::Events::default();
    let mut msg = chub(1);
    msg[3] = 0x40;
    rx.page(&msg).unwrap();
    rx.page(&msg).unwrap();
    let mut lines = Vec::new();
    rx.log_chub(&mut |s| lines.push(s.to_owned()));
    rx.log_chub(&mut |s| lines.push(s.to_owned()));
    assert_eq!(
        lines,
        ["wifi: CHUB id=01c9 flags=40000000 len=4 mcc=4142 source=5 n=2"]
    );
    assert!(rx.needs_profile());
    for data in [&[][..], &[0x41, 0x42], b"unexpected payload"] {
        rx.page(&packet(0xc9, data)).unwrap();
        rx.log_chub(&mut |s| {
            assert_eq!(
                s,
                format!(
                    "wifi: CHUB id=00c9 flags=00000000 len={} mcc=? source=? n=1",
                    data.len()
                )
            )
        });
    }
    let plan = ChannelPlan::fixture();
    let mut ap = beacon(&wrap(&high_beacon(40)), (40, -45)).unwrap();
    assert!(rx.arm_station(&mut ap, &plan).is_err());

    // A new query supersedes older hints. Its reply still must be consumed
    // and the chosen primary re-authorized against the validated plan.
    rx.expect_reply(0xc8, 1).unwrap();
    rx.pending = Some((0xc8, 1));
    assert!(rx.arm_station(&mut ap, &plan).is_err());
    let board = lar_board();
    let mut profile = vec![0; 16 + 16 * 4];
    profile[4..6].copy_from_slice(b"00");
    profile[12] = 16;
    profile[16 + 15 * 4] = 1; // channel 40 is now listen-only
    let mut reply = packet(0xc8, &profile);
    reply[6..8].copy_from_slice(&[1, 0]);
    rx.page(&reply).unwrap();
    assert!(rx.arm_station(&mut ap, &plan).is_err());
    let restricted = rx.finish_join_refresh(&board, false).unwrap();
    assert!(!restricted.get(40).unwrap().may_join);
    assert!(rx.arm_station(&mut ap, &restricted).is_err());
    assert!(rx.check_tx().is_err());
    profile[16 + 15 * 4..].copy_from_slice(&0x109u32.to_le_bytes());
    let allowed = board.plan(Some(&profile), false).unwrap();
    rx.arm_station(&mut ap, &allowed).unwrap();
    rx.check_tx().unwrap();
    rx.page(&chub(0)).unwrap();
    assert!(rx.check_tx().is_err());
    assert!(rx.check_policy().is_err());
    assert!(rx.expect_reply(0xc8, 2).is_err());
}

#[test]
fn selected_high_band_row_cannot_redirect_to_stronger_same_name() {
    let plan = ChannelPlan::fixture();
    let mut survey = survey::Survey::default();
    survey.observe(&wrap(&high_beacon(40)), 40, -72, 1, &plan);
    let exact = survey.snapshot()[0].identity;
    let mut join = survey::Survey::for_network(b"test").select(Some(exact));
    join.observe(&wrap(&lab_beacon(LOCAL, b"test")), 6, -20, 2, &plan);
    join.observe(&wrap(&high_beacon(149)), 149, -21, 3, &plan);
    assert!(join.result.is_none());
    join.observe(&wrap(&high_beacon(40)), 40, -73, 4, &plan);
    let ap = join.finish(&mut |_, _| {}).unwrap();
    assert_eq!((ap.channel, ap.band, ap.gp2), (40, Band::High, 4));
}
