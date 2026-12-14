extern crate alloc;

#[path = "../../kernel/src/drivers/lab_log/record.rs"]
mod record;
#[path = "../../kernel/src/drivers/lab_log/volume.rs"]
mod volume;

use record::Record;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use volume::{append, Media, Result, SLOT};

#[test]
fn redact_before_buffering_and_keep_the_diagnostics() {
    let mut log = Record::default();
    let keep = [
        "wifi: 8086:24f3 01:00.0 rev=3a BAR0=0x7c100000",
        "wifi: INIT ALIVE cafe LMAC=36.c8e8e144 SCD=00817080",
        "wifi: TE ADD reply status=0 type=0 uid=2017 mac_ctx=0",
        "wifi: TE notify gp2=13f4715 session=5 uid=2017 mac_ctx=0 action=0x1 status=1",
        "wifi: assoc RX status=0 AID=1",
        "wifi: EAPOL M3 MIC verified",
        "wifi: stopped: M3 MIC failed",
        "wifi: EAPOL M3 data=RSNE+GTK",
        "wifi: IF=00089000 GP=0004000d RESET=00000000 INT=00000000",
        "wifi: probe stopped, DMA off",
    ];
    for msg in keep {
        log.line(msg);
    }
    for msg in [
        "wifi: SSID=private name BSSID=02:00:00:00:00:01",
        "wifi: passphrase=private phrase",
        "i219: MAC 02:00:00:00:00:02",
        "[net] online 02-00-00-00-00-03",
        "wifi: station=020000000004",
        "wifi: rx_nonce=private",
        "wifi: SNonce=private",
        "wifi: ANonce=private",
        "wifi: private\nmultiline",
        "wifi: EAPOL M3 data=RSNE+GTK password=private",
    ] {
        log.line(msg);
    }
    let s = String::from_utf8(log.finish(3, "test-sha", true, None)).unwrap();
    assert!(s.starts_with("--- kui boot 3 build=test-sha entry=kui (8260 wpa2) ---\n"));
    assert!(keep.iter().all(|line| s.contains(line)));
    assert_eq!(s.matches("[redacted]").count(), 10);
    assert!(!s.contains("private"));
}

#[test]
fn cap_includes_header_and_truncation_marker() {
    let mut log = Record::default();
    for _ in 0..6000 {
        log.line("wifi: test banner");
    }
    let bytes = log.finish(16, &"a".repeat(40), false, Some(u64::MAX));
    assert!(bytes.len() <= SLOT);
    assert!(bytes.ends_with(b"[boot log truncated]\n"));
}

const PART: usize = 2048 * 512;
const FAT: usize = PART + 32 * 512;
const SIZE: usize = 1009 * 512;
const ROOT: usize = FAT + 2 * SIZE;
const LOG: usize = ROOT + 512;
const DISK: [u8; 16] = [9; 16];
const GUID: [u8; 16] = [8; 16];

struct Usb {
    bytes: RefCell<Vec<u8>>,
    writes: Cell<usize>,
    fail_flush: Cell<bool>,
}
impl Usb {
    fn new() -> Self {
        let mut b = vec![0; LOG + 16 * SLOT];
        b[512..520].copy_from_slice(b"EFI PART");
        b[568..584].copy_from_slice(&DISK);
        b[1040..1056].copy_from_slice(&GUID);
        b[1056..1064].copy_from_slice(&2048u64.to_le_bytes());
        b[1064..1072].copy_from_slice(&133119u64.to_le_bytes());
        b[PART + 71..PART + 82].copy_from_slice(b"KUI-LOG    ");
        b[PART + 11..PART + 17].copy_from_slice(&[0, 2, 1, 32, 0, 2]);
        b[PART + 32..PART + 36].copy_from_slice(&131072u32.to_le_bytes());
        b[PART + 36..PART + 40].copy_from_slice(&1009u32.to_le_bytes());
        b[PART + 44] = 2;
        b[PART + 510..PART + 512].copy_from_slice(&[0x55, 0xaa]);
        for base in [FAT, FAT + SIZE] {
            for c in 2..=2050 {
                let next = if c == 2 || c == 2050 {
                    0x0fff_ffff
                } else {
                    c as u32 + 1
                };
                b[base + 4 * c..base + 4 * c + 4].copy_from_slice(&next.to_le_bytes());
            }
        }
        b[ROOT + 32..ROOT + 44].copy_from_slice(b"KUIBOOT LOG ");
        b[ROOT + 58] = 3;
        b[ROOT + 60..ROOT + 64].copy_from_slice(&(16 * SLOT as u32).to_le_bytes());
        Self {
            bytes: RefCell::new(b),
            writes: Cell::new(0),
            fail_flush: Cell::new(false),
        }
    }
    fn pin(&self) -> String {
        let b = self.bytes.borrow();
        let hash = Sha256::new()
            .chain_update(&b[..34 * 512])
            .chain_update(&b[PART..LOG])
            .finalize();
        format!("{hash:x}")
    }
    fn save(&self, pin: &str) -> Result<usize> {
        append(self, &DISK, &GUID, pin.as_bytes(), |seq| {
            Ok(vec![seq as u8; 513])
        })
    }
}
impl Media for Usb {
    fn read(&self, lba: u64, data: &mut [u8]) -> Result<()> {
        let start = lba as usize * 512;
        data.copy_from_slice(&self.bytes.borrow()[start..start + data.len()]);
        Ok(())
    }
    fn write(&self, lba: u64, data: &[u8]) -> Result<()> {
        let start = lba as usize * 512;
        assert!(start >= LOG && (start - LOG) % SLOT == 0 && data.len() <= SLOT);
        let mut b = self.bytes.borrow_mut();
        assert!(b[start..start + SLOT].iter().all(|&n| n == 0));
        b[start..start + data.len()].copy_from_slice(data);
        self.writes.set(self.writes.get() + 1);
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        if self.fail_flush.get() {
            Err("flush")
        } else {
            Ok(())
        }
    }
}

#[test]
fn wrong_boot_identity_layout_or_chain_fails_before_write() {
    let usb = Usb::new();
    let pin = usb.pin();
    for (disk, part) in [(GUID, GUID), (DISK, DISK)] {
        assert!(append(&usb, &disk, &part, pin.as_bytes(), |_| unreachable!()).is_err());
    }
    for pos in [PART + 71, ROOT + 43, ROOT + 58, FAT + 12, FAT + SIZE + 4000] {
        usb.bytes.borrow_mut()[pos] ^= 1;
        assert!(usb.save(&usb.pin()).is_err());
        usb.bytes.borrow_mut()[pos] ^= 1;
    }
    usb.bytes.borrow_mut()[ROOT + 95] ^= 1;
    assert!(usb.save(&pin).is_err());
    assert_eq!(usb.writes.get(), 0);
}

#[test]
fn failed_flush_torn_records_and_full_file_never_reuse_a_slot() {
    let usb = Usb::new();
    let pin = usb.pin();
    usb.fail_flush.set(true);
    assert_eq!(usb.save(&pin), Err("flush"));
    usb.fail_flush.set(false);
    usb.bytes.borrow_mut()[LOG + SLOT + 4096] = 97;
    assert_eq!(usb.save(&pin), Ok(513));
    let mut b = usb.bytes.borrow_mut();
    assert_eq!(b[LOG], 1);
    assert_eq!(b[LOG + SLOT + 4096], 97);
    assert_eq!(b[LOG + 2 * SLOT], 3);
    b[LOG + 3 * SLOT..].fill(1);
    drop(b);
    assert!(usb.save(&pin).unwrap_err().contains("full"));
    assert_eq!(usb.writes.get(), 2);
}
