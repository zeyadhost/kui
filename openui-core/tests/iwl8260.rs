extern crate alloc;
#[path = "../../kernel/src/drivers/iwl8260/firmware.rs"]
mod firmware;
#[path = "../../kernel/src/drivers/iwl8260/wire.rs"]
mod wire;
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
    let req = wire::scan();
    assert_eq!(req.len(), 1684);
    assert_eq!(req[45], 11);
    assert_eq!(word(&req, 12), Ok(0x202c));
    let cfg = wire::config([1; 6]);
    assert_eq!(word(&cfg, 0).unwrap() >> 26, 11);
    for i in 0..11 {
        assert_eq!(
            &req[48 + i * 8..56 + i * 8],
            &[0, 0, 0, 0, cfg[36 + i], 1, 0, 0]
        );
        assert_eq!(cfg[36 + i], 1 + i as u8);
    }
    assert_eq!(req[466], 1);
    assert_eq!(req[136..].iter().filter(|v| **v != 0).count(), 1);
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
#[test]
fn valid_beacon_only_after_scan_and_phy() {
    let mut rx = wire::Events::default();
    let mut phy = [0; 68];
    phy[22] = 6;
    phy[28..31].copy_from_slice(&[80, 55, 0]);
    let mut frame = vec![0; 40];
    frame[0] = 40;
    frame[4] = 0x80;
    frame[20..26].copy_from_slice(&[2, 3, 4, 5, 6, 7]);
    frame.extend([0, 2, b'x', b'\n', 3, 0, 0, 0]);
    let mut pair = packet(0xc0, &phy);
    pair.extend(packet(0xc1, &frame));
    rx.page(&pair).unwrap();
    assert!(rx.result.is_none());
    rx.scanning = true;
    rx.page(&pair).unwrap();
    let found = rx.result.unwrap();
    assert_eq!(
        (found.ssid.as_str(), found.bssid, found.channel, found.dbm),
        ("x?", [2, 3, 4, 5, 6, 7], 6, -55)
    );
    frame[44] = 2;
    assert!(wire::beacon(&frame, (6, -55)).is_none());
    frame[44] = 3;
    frame[41] = 33;
    assert!(wire::beacon(&frame, (6, -55)).is_none());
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
