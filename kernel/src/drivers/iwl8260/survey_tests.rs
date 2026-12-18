// SPDX-License-Identifier: MIT
use super::super::{lab_beacon, wrap};
use super::*;

#[test]
fn crowded_scan_keeps_weak_and_same_name_access_points() {
    let mut survey = Survey::default();
    for id in 1..=20 {
        let frame = wrap(&lab_beacon([2, 0, 0, 0, 0, id], &[id / 2 + 65]));
        survey.observe(&frame, 6, -30 - i16::from(id), 1, &ChannelPlan::fixture());
        survey.observe(&frame, 6, -80, 2, &ChannelPlan::fixture());
    }
    let rows = survey.snapshot();
    assert_eq!(rows.len(), 20);
    assert_eq!(rows[19].dbm, -50);
}

fn summary(survey: &Survey) -> String {
    let mut output = String::new();
    survey.report(&mut |line, local| {
        assert!(local.is_none());
        output.push_str(line);
        output.push('\n');
    });
    output
}

#[test]
fn hidden_beacons_are_placeholders_and_cannot_override_visible_identity() {
    let mut survey = Survey::for_network(b"private-test");
    let plan = ChannelPlan::fixture();
    let id = [2, 0, 0, 0, 0, 1];
    let hidden = wrap(&lab_beacon(id, &[0; 32]));
    survey.observe(&hidden, 6, -30, 1, &plan);
    survey.observe(&wrap(&lab_beacon(id, b"")), 6, -20, 1, &plan);
    assert!(survey.result.is_none());
    assert_eq!(survey.rows.len(), 1);
    assert!(survey.rows[0].name.is_empty() && survey.rows[0].security == Security::Hidden);
    let visible = wrap(&lab_beacon(id, b"private-test"));
    survey.observe(&visible, 6, -65, 2, &plan);
    survey.observe(&hidden, 6, -20, 3, &plan);
    survey.observe(&visible, 7, -10, 4, &plan);
    survey.observe(&visible[..visible.len() - 1], 6, -5, 5, &plan);
    assert_eq!(survey.rows.len(), 1);
    assert_eq!(survey.rows[0].name.as_slice(), b"private-test");
    assert_eq!(survey.rows[0].dbm, -65);
    assert_eq!(survey.result.as_ref().unwrap().gp2, 2);
    let text = summary(&survey);
    assert!(text.contains("beacons=6 invalid/off-channel=2 unique BSS=1 saturated=no"));
    assert!(!text.contains("private-test"));
}

#[test]
fn saturated_scan_keeps_exact_selection_and_reports_a_lower_bound() {
    let selected = Identity {
        band: Band::Low,
        channel: 6,
        bssid: [2, 0, 0, 0, 0, 0],
    };
    let mut survey = Survey::for_network(b"private-test").select(Some(selected));
    let plan = ChannelPlan::fixture();
    for n in 1..=ROWS + 1 {
        let id = [2, 0, 0, 0, 0, n as u8];
        survey.observe(&wrap(&lab_beacon(id, b"private-test")), 6, -40, 1, &plan);
    }
    assert!(survey.result.is_none());
    survey.observe(
        &wrap(&lab_beacon(selected.bssid, b"private-test")),
        6,
        -87,
        2,
        &plan,
    );
    survey.observe(
        &wrap(&lab_beacon([2, 0, 0, 0, 0, 200], b"private-test")),
        6,
        -20,
        3,
        &plan,
    );
    assert_eq!(survey.rows.len(), ROWS);
    assert!(survey.rows.iter().any(|r| r.identity == selected));
    assert!(summary(&survey).contains("unique BSS=64+ saturated=yes"));
    assert_eq!(survey.result.unwrap().bssid, selected.bssid);
}

fn rsn_scan(akms: &[u8], caps: u8) -> Survey {
    let mut frame = lab_beacon([2, 0, 0, 0, 0, 1], b"private-test");
    let offset = frame.len() - super::super::wpa::RSNE.len();
    frame.truncate(offset + 16);
    frame[offset + 1] = 16 + akms.len() as u8 * 4;
    frame[offset + 14] = akms.len() as u8;
    for &akm in akms {
        frame.extend([0, 15, 172, akm]);
    }
    frame.extend([caps, 0]);
    let mut survey = Survey::for_network(b"private-test");
    survey.observe(&wrap(&frame), 6, -50, 1, &ChannelPlan::fixture());
    survey
}

#[test]
fn unsupported_profiles_remain_visible_and_only_optional_pmf_psk_can_join() {
    for (akm, caps, reason) in [
        (&[8][..], 0xc0, Security::Sae),
        (&[8, 2], 0xc0, Security::PmfRequired),
        (&[2], 0xc0, Security::PmfRequired),
        (&[1], 0, Security::Enterprise),
        (&[42], 0, Security::Locked),
        (&[], 0, Security::InvalidRsn),
    ] {
        let survey = rsn_scan(akm, caps);
        assert!(survey.result.is_none());
        assert!(survey.rows[0].security == reason);
    }
    let sae = rsn_scan(&[8], 0xc0);
    assert_eq!(sae.rows[0].authentication(), Some("WPA3-SAE"));
    assert_eq!(sae.rows[0].protection(), "Required (MFPR)");
    let mixed = rsn_scan(&[8, 2], 0x80);
    assert!(mixed.rows[0].transition() && mixed.rows[0].security == Security::Wpa2);
    assert_eq!(mixed.rows[0].protection(), "Optional (MFPC)");
    assert!(mixed.result.is_some());
    assert!(summary(&mixed).contains("SAE=1 transition=1 MFPR=0 MFPC=1"));
}
