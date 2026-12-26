//! Full Wi-Fi networking tests over the shared simulated Marvell radio and AP/router.
#![allow(dead_code)]
extern crate alloc;

#[path = "../../kernel/src/arch/xenon/crypto.rs"]
mod crypto;
#[path = "../../kernel/src/arch/xenon/wpa2.rs"]
mod wpa2;
#[path = "../../kernel/src/arch/xenon/net.rs"]
mod net;
#[path = "../../kernel/src/arch/xenon/http.rs"]
mod http;
#[path = "../../kernel/src/arch/xenon/usb_desc.rs"]
mod usb_desc;
#[path = "../../kernel/src/arch/xenon/wifi.rs"]
mod wifi;
#[path = "../../kernel/src/arch/xenon/wifi_net.rs"]
mod wifi_net;
#[path = "wifi_sim/mod.rs"]
mod wifi_sim;

use wifi_net::WifiNetManager;
use wifi_sim::{
    cmd_frame, sample_ap_entry, sample_lab_openui_http, wrap_ip, wrap_rxpd_snap,
    rsn_ie_body, SimMarvell, OPEN_BSSID, OPEN_SSID, OUR_MAC, SECRET_PASS, WPA_BSSID, WPA_SSID,
};

fn run_steps(mgr: &mut WifiNetManager, sim: &mut SimMarvell, steps: usize, step_ms: u64) {
    for _ in 0..steps {
        sim.now_ms += step_ms;
        mgr.poll(sim, sim.now_ms);
    }
}

#[test]
fn marvell_join_key_and_framing_unit_contracts() {
    // Build synthetic AP records.
    let mut e_wpa = Vec::new();
    // Reuse parse_scan_response on a synthetic scan response.
    let e1 = sample_ap_entry(11, WPA_BSSID, 38, WPA_SSID, true);
    let e2 = sample_ap_entry(6, OPEN_BSSID, 42, OPEN_SSID, false);
    let mut body = Vec::new();
    let total = e1.len() + e2.len();
    body.extend_from_slice(&(total as u16).to_le_bytes());
    body.push(2);
    body.extend_from_slice(&e1);
    body.extend_from_slice(&e2);
    let resp = cmd_frame(3, 0x0006, 0, &body);
    wifi::parse_scan_response(&resp, &mut e_wpa);
    assert_eq!(e_wpa.len(), 2);
    let wpa_ap = e_wpa.iter().find(|a| a.bssid == WPA_BSSID).unwrap();
    let open_ap = e_wpa.iter().find(|a| a.bssid == OPEN_BSSID).unwrap();
    assert_eq!(wifi::security_mode(wpa_ap), WifiSecurityMode::Wpa2Psk);
    assert_eq!(wifi::security_mode(open_ap), WifiSecurityMode::Open);

    // Assoc command checks.
    let mut buf = [0u8; 512];
    let n = wifi::build_assoc_command(&mut buf, 5, wpa_ap).unwrap();
    assert_eq!(u16::from_le_bytes([buf[4], buf[5]]), wifi::CMD_80211_ASSOCIATE);
    assert_eq!(&buf[12..18], &WPA_BSSID);
    assert_eq!(u16::from_le_bytes([buf[8], buf[9]]), 5);
    assert_eq!(u16::from_le_bytes([buf[6], buf[7]]) as usize, n - 4);
    let rb = rsn_ie_body();
    assert_eq!(rb.len(), 20);
    assert!(buf.windows(rb.len()).any(|w| w == rb));
    // 20-byte RSN body includes RSN Capabilities = 0x0000; full IE for M2 is [0x30, 20] + body.
    assert_eq!(&rb[18..], &[0x00, 0x00]);
    let full_rsn = wifi::wpa2_rsn_ie_full();
    assert_eq!(full_rsn.len(), 22);
    assert_eq!(&full_rsn[..2], &[0x30, 20]);
    // Proven 88W8786U ASSOC TLV sequence: SSID(0), DS(3,len=1), CF(4,len=6), RATES(1,AP∩bg), AUTH(0x011f), RSN(48,len=20).
    {
        let mut p = 12 + 13; // start of SSID TLV after USB hdr(12) + fixed(13)
        let mut types = Vec::new();
        while p + 4 <= n {
            let t = u16::from_le_bytes([buf[p], buf[p+1]]);
            let l = u16::from_le_bytes([buf[p+2], buf[p+3]]) as usize;
            assert!(p + 4 + l <= n, "TLV overruns command end");
            types.push((t, l));
            if t == 3 {
                assert_eq!(l, 1, "DS_PARAM TLV len must be 1 (mwifiex_ds_param_set)");
                assert_eq!(buf[p+4], wpa_ap.channel);
            } else if t == 4 {
                assert_eq!(l, 6, "CF TLV len must be 6 (mwifiex_cf_param_set)");
                assert_eq!(&buf[p+4..p+4+6], &[0u8; 6]);
            } else if t == 1 {
                let r = &buf[p+4..p+4+l];
                assert!(!r.is_empty());
                assert!(r.iter().all(|&b| [0x02,0x04,0x0b,0x16,0x0c,0x12,0x18,0x24,0x30,0x48,0x60,0x6c].contains(&(b & 0x7f))));
            }
            p += 4 + l;
        }
        assert_eq!(p, n, "TLVs must exactly fill command body");
        let seq_t: Vec<u16> = types.iter().map(|&(t, _)| t).collect();
        assert_eq!(seq_t, vec![0, 3, 4, 1, 0x011f, 48], "unexpected ASSOC TLV sequence");
        assert_eq!(types[1].1, 1);
        assert_eq!(types[2].1, 6);
        assert_eq!(types[5].1, 20, "RSN TLV len must be 20");
    }

    let mut ibuf = [0u8; 64];
    let n_rc = wifi::build_reconfigure_tx_buf(&mut ibuf, 10, 2048).unwrap();
    assert_eq!(n_rc, 20);
    assert_eq!(u16::from_le_bytes([ibuf[6], ibuf[7]]), 16);
    assert_eq!(u16::from_le_bytes([ibuf[12], ibuf[13]]), 1);
    assert_eq!(u16::from_le_bytes([ibuf[14], ibuf[15]]), 2048);
    let n_mc = wifi::build_mac_control(&mut ibuf, 11, wifi::DEFAULT_MAC_FILTER).unwrap();
    assert_eq!(n_mc, 16);
    assert_eq!(u16::from_le_bytes([ibuf[6], ibuf[7]]), 12);
    assert_eq!(u32::from_le_bytes([ibuf[12], ibuf[13], ibuf[14], ibuf[15]]), 0x10013);

    // Key material V1 & V2 byte layout lengths and key offsets.
    let tk: [u8; 16] = core::array::from_fn(|i| i as u8 + 0x20);
    let nv2 = wifi::build_key_material(&mut buf, 6, true, true, &WPA_BSSID, 0, &tk).unwrap();
    assert_eq!(nv2, 70);
    assert_eq!(&buf[18..24], &WPA_BSSID);
    assert_eq!(&buf[38..54], &tk);
    let nv1 = wifi::build_key_material(&mut buf, 6, false, true, &WPA_BSSID, 0, &tk).unwrap();
    assert_eq!(nv1, 40);
    assert_eq!(&buf[24..40], &tk);
    assert!(wifi::build_key_material(&mut buf, 6, false, true, &WPA_BSSID, 0, &[1, 2, 3]).is_none());

    // txpd/rxpd roundtrip with SNAP RX header and VLAN strip.
    let eth = wrap_ip([1,2,3,4,5,6], OUR_MAC, [10,0,0,2], [10,0,0,1], 1, &[8,0,0,0,0,1,0,1]);
    let mut txb = [0u8; 2048];
    let tn = wifi::build_data_tx(&eth, &mut txb, 0).unwrap();
    let off_expected = if (20 + eth.len()) % 64 == 0 { 24 } else { 20 };
    assert_eq!(tn, off_expected + eth.len());
    assert_ne!(tn % 512, 0);
    assert_eq!(u16::from_le_bytes([txb[4], txb[5]]), off_expected as u16);
    assert_eq!(&txb[off_expected..tn], &eth[..]);
    // Explicit pad boundary: len 492 makes (20+492)%64 == 0 -> offset 24 and total 516 (not 64/512 multiple).
    let eth492 = vec![0x42u8; 492];
    let t492 = wifi::build_data_tx(&eth492, &mut txb, 0).unwrap();
    assert_eq!(t492, 24 + 492);
    assert_eq!(u16::from_le_bytes([txb[4], txb[5]]), 24);

    let rxb = wrap_rxpd_snap(&eth, &OPEN_BSSID);
    let mut decoded = Vec::new();
    assert!(wifi::parse_data_rx(&rxb, &mut decoded));
    assert_eq!(decoded, eth, "SNAP RX conversion must recover exact Ethernet II frame");

    // VLAN-tagged SNAP input strips VLAN tag cleanly.
    let mut tagged = eth[..12].to_vec();
    tagged.extend_from_slice(&[0x81, 0x00, 0x00, 0x64]);
    tagged.extend_from_slice(&eth[12..]);
    let rxb2 = wrap_rxpd_snap(&tagged, &OPEN_BSSID);
    assert!(wifi::parse_data_rx(&rxb2, &mut decoded));
    assert_eq!(decoded, eth);

    // key_api_major parser TLV at offset 75.
    let mut hw = vec![0u8; 75 + 4 + 8];
    hw[..4].copy_from_slice(&wifi::USB_TYPE_CMD.to_le_bytes());
    hw[4..6].copy_from_slice(&0x8003u16.to_le_bytes());
    let total_size = (hw.len() - 4) as u16;
    hw[6..8].copy_from_slice(&total_size.to_le_bytes());
    // TLV_TYPE_API_REV (0x01C7), len = 4 (api_id 2 bytes + major + minor)? struct is hdr4 + api_id2 + major1 + minor1 = 8 bytes total -> len = 4!
    hw[75..77].copy_from_slice(&0x01c7u16.to_le_bytes());
    hw[77..79].copy_from_slice(&4u16.to_le_bytes());
    hw[79..81].copy_from_slice(&1u16.to_le_bytes()); // KEY_API_VER_ID = 1
    hw[81] = 2; // major_ver = 2
    hw[82] = 1; // minor_ver = 1
    assert_eq!(wifi::key_api_major_from_hw_spec(&hw), 2);
    assert_eq!(wifi::key_api_major_from_hw_spec(&hw[..75]), 0);
}

use wifi::WifiSecurityMode;

#[test]
fn wpa2_scan_connect_key_install_dhcp_ping_and_http_openui_over_dns_and_ip() {
    let mut sim = SimMarvell::new();
    let mut mgr = WifiNetManager::new(OUR_MAC, 1, 0x81, 2, 0x82, 2, Vec::new(), 0);

    // Non-blocking live scan finds both APs.
    mgr.start_scan(0).unwrap();
    run_steps(&mut mgr, &mut sim, 60, 10);
    assert_eq!(mgr.networks().len(), 2, "scan should find both lab networks");
    let wpa_idx = mgr.networks().iter().position(|a| a.bssid == WPA_BSSID).unwrap();

    // Connect to WPA2 network.
    mgr.connect(wpa_idx, "", SECRET_PASS, sim.now_ms, 0x1234_5678).unwrap();
    let mut bound = false;
    for _ in 0..3000 {
        sim.now_ms += 10;
        { let t_now = sim.now_ms; mgr.poll(&mut sim, t_now); }
        if mgr.status().ip_bound {
            bound = true;
            break;
        }
    }
    let st = mgr.status();
    assert!(bound, "WPA2 connect+DHCP failed: status={} detail={} logs={:?}", st.phase, st.detail, mgr.log_lines);
    assert!(st.l2_connected && st.authorized);
    assert_eq!(st.ip_text, "192.168.50.50");
    assert!(sim.m4_ok, "AP verified M4 MIC");
    assert!(sim.ptk_match_ok, "PTK installed in radio matched handshake PTK");
    assert!(sim.gtk_match_ok, "GTK installed in radio matched handshake GTK");
    assert_eq!(sim.keys_installed, 2);
    let m4_ms = sim.m4_seen_ms.expect("M4 must be recorded");
    let ptk_ms = sim.first_ptk_cmd_ms.expect("PTK install command must be sent");
    assert!(ptk_ms >= m4_ms + 30, "PTK must be installed >=30ms after M4 so M4 goes unencrypted (got {}ms)", ptk_ms.saturating_sub(m4_ms));

    // Auto gateway ping runs after DHCP bind; poll until ping_note reports reply.
    run_steps(&mut mgr, &mut sim, 100, 10);
    assert!(mgr.status().gateway_ping_ms.is_some(), "auto gateway ping failed: {}", mgr.status().ping_note);

    // Manual ping also works.
    mgr.ping_gateway(sim.now_ms, &mut sim).unwrap();
    run_steps(&mut mgr, &mut sim, 50, 10);
    assert!(mgr.status().ping_note.contains("replied"), "manual ping failed: {}", mgr.status().ping_note);

    // Fetch OpenUI over IPv4 literal URL.
    mgr.start_fetch("http://192.168.50.1:8080/openui", sim.now_ms, &mut sim).unwrap();
    let mut got = None;
    for _ in 0..3000 {
        sim.now_ms += 10;
        { let t_now = sim.now_ms; mgr.poll(&mut sim, t_now); }
        if let Some(pair) = mgr.take_fetched_oui() {
            got = Some(pair);
            break;
        }
    }
    let (title, src) = got.unwrap_or_else(|| panic!("HTTP OpenUI fetch by IP failed: note={}", mgr.status().fetch_note));
    assert!(title.contains("Wi-Fi OpenUI"));
    assert_eq!(src.as_bytes(), &sample_lab_openui_http()[sample_lab_openui_http().windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4..]);

    // Verify fetched source parses as OpenUI AST.
    let mut parser = openui_core::StreamingParser::new();
    parser.push_chunk(&src).unwrap();
    parser.finish().unwrap();
    assert!(parser.program.statements.len() >= 20);

    // Fetch again by DNS hostname ("openui.lab") to exercise DNS over Wi-Fi + TCP + HTTP.
    mgr.start_fetch("http://openui.lab:8080/openui", sim.now_ms, &mut sim).unwrap();
    let mut got_dns = None;
    for _ in 0..3000 {
        sim.now_ms += 10;
        { let t_now = sim.now_ms; mgr.poll(&mut sim, t_now); }
        if let Some(pair) = mgr.take_fetched_oui() {
            got_dns = Some(pair);
            break;
        }
    }
    assert!(got_dns.is_some(), "HTTP fetch by DNS hostname failed: note={}", mgr.status().fetch_note);

    // Clean disconnect resets link and IP.
    { let t_now = sim.now_ms; mgr.disconnect(&mut sim, t_now); }
    assert!(!mgr.status().l2_connected && !mgr.status().ip_bound);
}

#[test]
fn wrong_password_times_out_cleanly_then_open_network_join_works_and_link_loss_event_resets() {
    let mut sim = SimMarvell::new();
    let mut mgr = WifiNetManager::new(OUR_MAC, 1, 0x81, 2, 0x82, 0, Vec::new(), 0); // key api v1 path!
    mgr.start_scan(0).unwrap();
    run_steps(&mut mgr, &mut sim, 60, 10);
    let wpa_idx = mgr.networks().iter().position(|a| a.bssid == WPA_BSSID).unwrap();
    let open_idx = mgr.networks().iter().position(|a| a.bssid == OPEN_BSSID).unwrap();

    // Wrong password: AP drops M2 MIC, supplicant retries M2 and times out cleanly.
    mgr.connect(wpa_idx, "", "wrong-password-999", sim.now_ms, 77).unwrap();
    for _ in 0..2500 {
        sim.now_ms += 10;
        { let t_now = sim.now_ms; mgr.poll(&mut sim, t_now); }
        if !mgr.status().busy && mgr.status().phase == "Idle" {
            break;
        }
    }
    assert!(!mgr.status().busy, "wrong-password connect should stop retrying");
    assert!(!mgr.status().l2_connected && !mgr.status().ip_bound);
    assert!(!sim.m4_ok, "wrong password must never complete M4");

    // Immediately connect to open network with V1 key API manager still healthy.
    mgr.connect(open_idx, "", "", sim.now_ms, 78).unwrap();
    let mut bound = false;
    for _ in 0..1500 {
        sim.now_ms += 10;
        { let t_now = sim.now_ms; mgr.poll(&mut sim, t_now); }
        if mgr.status().ip_bound {
            bound = true;
            break;
        }
    }
    assert!(bound, "open network join after failed WPA2 failed: {}", mgr.status().detail);
    assert_eq!(mgr.status().ip_text, "192.168.50.50");

    // Inject link-loss firmware event (DEAUTHENTICATED from AP) on cmd/event pipe -> manager resets link & IP.
    let mut ev = Vec::new();
    ev.extend_from_slice(&wifi::USB_TYPE_EVENT.to_le_bytes());
    ev.extend_from_slice(&wifi::EVENT_DEAUTHENTICATED.to_le_bytes());
    ev.extend_from_slice(&[6, 0]); // reason code 6
    sim.inject_cmd_frame(ev);
    run_steps(&mut mgr, &mut sim, 20, 10);
    assert!(!mgr.status().l2_connected, "link-loss event should drop L2 link");
    assert!(!mgr.status().ip_bound, "link-loss event should drop IP lease");
}

#[test]
fn event_link_lost_with_nonmatching_bssid_is_ignored_per_nxp_rule() {
    let mut sim = SimMarvell::new();
    let mut mgr = WifiNetManager::new(OUR_MAC, 1, 0x81, 2, 0x82, 0, Vec::new(), 0);
    mgr.start_scan(0).unwrap();
    run_steps(&mut mgr, &mut sim, 60, 10);
    let wpa_idx = mgr.networks().iter().position(|a| a.bssid == WPA_BSSID).unwrap();

    mgr.connect(wpa_idx, "", SECRET_PASS, sim.now_ms, 99).unwrap();
    let mut m2_seen = false;
    for _ in 0..400 {
        sim.now_ms += 10;
        { let t = sim.now_ms; mgr.poll(&mut sim, t); }
        if mgr.log_lines.iter().any(|l| l.contains("M2 USB ok")) {
            m2_seen = true;
            break;
        }
    }
    assert!(m2_seen, "expected WPA2 M2 to be sent over USB");

    // Event_Link_Lost { reason: 0, bssid: 00:00:00:00:00:00 } — zero BSSID != attempted AP BSSID:
    // NXP MLAN skips this event; Wi-Fi link and WPA2 handshake must stay alive.
    let mut ev = Vec::new();
    ev.extend_from_slice(&wifi::USB_TYPE_EVENT.to_le_bytes());
    ev.extend_from_slice(&wifi::EVENT_LINK_LOST.to_le_bytes());
    ev.extend_from_slice(&0u16.to_le_bytes());
    ev.extend_from_slice(&[0u8; 6]);
    sim.inject_cmd_frame(ev);

    let mut bound = false;
    for _ in 0..1500 {
        sim.now_ms += 10;
        { let t = sim.now_ms; mgr.poll(&mut sim, t); }
        assert!(mgr.status().l2_connected, "zero-BSSID link-lost must not drop link");
        if mgr.status().ip_bound {
            bound = true;
            break;
        }
    }
    assert!(bound, "WPA2+DHCP must finish after skipped link-lost: {}", mgr.status().detail);

    // Same event but embedded BSSID == current AP BSSID -> link lost honored.
    let mut ev2 = Vec::new();
    ev2.extend_from_slice(&wifi::USB_TYPE_EVENT.to_le_bytes());
    ev2.extend_from_slice(&wifi::EVENT_LINK_LOST.to_le_bytes());
    ev2.extend_from_slice(&0u16.to_le_bytes());
    ev2.extend_from_slice(&WPA_BSSID);
    sim.inject_cmd_frame(ev2);
    run_steps(&mut mgr, &mut sim, 20, 10);
    assert!(!mgr.status().l2_connected, "matching-BSSID link-lost must drop link");
}
