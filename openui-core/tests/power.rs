#[path = "../../kernel/src/drivers/power/s5.rs"]
mod s5;

use s5::{Registers, WakeEvents};

#[derive(Default)]
struct Trace {
    bytes: Vec<(u16, u8)>,
    words: Vec<(u16, u16)>,
}

impl Registers for Trace {
    fn read8(&mut self, port: u16) -> u8 {
        port as u8
    }
    fn write8(&mut self, port: u16, value: u8) {
        self.bytes.push((port, value));
    }
    fn read16(&mut self, _: u16) -> u16 {
        // SCI enabled, stale sleep bits and write-only global lock release.
        0x3c05
    }
    fn write16(&mut self, port: u16, value: u16) {
        self.words.push((port, value));
    }
}

fn latitude() -> [u8; 244] {
    let mut fadt = [0; 244];
    fadt[88] = 4;
    fadt[92] = 32;
    fadt[93] = 24;
    for (legacy, gas, width, access, base) in [
        (56, 148, 32, 2, 0x1800_u32),
        (80, 220, 0, 1, 0x1860),
        (84, 232, 192, 1, 0x1810),
    ] {
        fadt[legacy..legacy + 4].copy_from_slice(&base.to_le_bytes());
        fadt[gas..gas + 4].copy_from_slice(&[1, width, 0, access]);
        fadt[gas + 4..gas + 8].copy_from_slice(&base.to_le_bytes());
    }
    fadt
}

#[test]
fn latitude_s5_masks_both_gpe_banks_and_restores_them_on_failure() {
    let fadt = latitude();
    for table in [&fadt[..], &fadt[..116]] {
        let events = WakeEvents::from_fadt(table, [Some(0x1804), None], Some(0xb2)).unwrap();
        let mut io = Trace::default();
        let saved = events.enter(&mut io, 0x1804, None, (7, 0));
        assert_eq!(
            io.words,
            [
                (0x1800, 0x8000),
                (0x1800, 0xc700),
                (0x1804, 0x1c01),
                (0x1804, 0x3c01)
            ]
        );
        let enables = (0x1870..0x1880).chain(0x181c..0x1828);
        let status = (0x1860..0x1870).chain(0x1810..0x181c);
        assert!(io.bytes.iter().copied().eq(enables
            .clone()
            .map(|p| (p, 0))
            .chain(status.map(|p| (p, 255)))));
        events.restore(&mut io, saved);
        assert!(io.bytes[56..]
            .iter()
            .copied()
            .eq(enables.map(|p| (p, p as u8))));
    }
}

#[test]
fn programs_both_sleep_types_before_enabling_and_skips_unsupported_blocks() {
    let mut fadt = latitude();
    fadt[220] = 0; // System memory, never fall back to the legacy port.
    fadt[232 + 4..232 + 6].copy_from_slice(&0xfff8u16.to_le_bytes()); // wraps
    let events = WakeEvents::from_fadt(&fadt, [Some(0x1804), Some(0x1806)], None).unwrap();
    let mut io = Trace::default();
    events.enter(&mut io, 0x1804, Some(0x1806), (7, 2));
    assert!(io.bytes.is_empty());
    assert_eq!(
        &io.words[2..],
        &[
            (0x1804, 0x1c01),
            (0x1806, 0x0801),
            (0x1804, 0x3c01),
            (0x1806, 0x2801)
        ]
    );
}

#[test]
fn refuses_overlapping_event_control_and_reset_registers() {
    let mut fadt = latitude();
    let controls = [Some(0x1804), None];
    assert!(WakeEvents::from_fadt(&fadt, controls, Some(0x187f)).is_none());
    assert!(WakeEvents::from_fadt(&fadt, controls, Some(0x1805)).is_none());
    assert!(WakeEvents::from_fadt(&fadt, [Some(0x1804), Some(0x1805)], None).is_none());
    assert!(WakeEvents::from_fadt(&fadt, [Some(u16::MAX), None], None).is_none());
    assert!(WakeEvents::from_fadt(&fadt, [Some(0x1810), None], None).is_none());
    fadt[236..238].copy_from_slice(&0x1868u16.to_le_bytes());
    assert!(WakeEvents::from_fadt(&fadt, controls, None).is_none());
    assert!(WakeEvents::from_fadt(&fadt[..92], controls, None).is_none());
}
