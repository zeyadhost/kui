extern crate alloc;

#[path = "../../kernel/src/drivers/lab_log/record.rs"]
mod record;
#[path = "../../kernel/src/drivers/lab_log/volume.rs"]
mod volume;

use record::Record;
use std::cell::{Cell, RefCell};
use volume::{find, Media, Result, SLOT};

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
struct Usb {
    bytes: RefCell<Vec<u8>>,
    writes: Cell<usize>,
    fail_flush: Cell<bool>,
    corrupt_at: Cell<Option<usize>>,
}
impl Usb {
    fn new() -> Self {
        let mut b = vec![0; LOG + 16 * SLOT + 4096];
        b[PART + 71..PART + 82].copy_from_slice(b"KUI-LOG    ");
        b[PART + 11..PART + 17].copy_from_slice(&[0, 2, 1, 32, 0, 2]);
        b[PART + 21] = 0xf8;
        b[PART + 32..PART + 36].copy_from_slice(&131072u32.to_le_bytes());
        b[PART + 36..PART + 40].copy_from_slice(&1009u32.to_le_bytes());
        b[PART + 44] = 2;
        b[PART + 510..PART + 512].copy_from_slice(&[0x55, 0xaa]);
        for base in [FAT, FAT + SIZE] {
            b[base..base + 8].copy_from_slice(&[0xf8, 255, 255, 15, 255, 255, 255, 15]);
            for c in 2..=2050 {
                let next = if c == 2 || c == 2050 {
                    0x0fff_ffff
                } else {
                    c as u32 + 1
                };
                b[base + 4 * c..base + 4 * c + 4].copy_from_slice(&next.to_le_bytes());
            }
        }
        b[ROOT..ROOT + 12].copy_from_slice(b"KUI-LOG    \x08");
        b[ROOT + 32..ROOT + 44].copy_from_slice(b"KUIBOOT LOG ");
        b[ROOT + 58] = 3;
        b[ROOT + 60..ROOT + 64].copy_from_slice(&(16 * SLOT as u32).to_le_bytes());
        Self {
            bytes: RefCell::new(b),
            writes: Cell::new(0),
            fail_flush: Cell::new(false),
            corrupt_at: Cell::new(None),
        }
    }
    fn blank() -> Self {
        let usb = Self::new();
        {
            let mut b = usb.bytes.borrow_mut();
            b[ROOT + 32..ROOT + 64].fill(0);
            for base in [FAT, FAT + SIZE] {
                b[base + 12..base + SIZE].fill(0);
            }
        }
        usb
    }
    fn save(&self) -> Result<usize> {
        find(self, 2048, 131072)?
            .ok_or("absent")?
            .append(|seq| vec![seq as u8; 513])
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
        assert!(start >= FAT && data.len() <= SLOT);
        let mut b = self.bytes.borrow_mut();
        b[start..start + data.len()].copy_from_slice(data);
        if self.corrupt_at.get() == Some(start) {
            b[start + 12] ^= 1;
        }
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
fn stale_boot_label_unrelated_file_dirty_mirrors_and_bad_chains_never_write() {
    let usb = Usb::new();
    assert!(find(&usb, 2048, 131071).unwrap().is_none());
    for pos in [
        ROOT,
        ROOT + 43,
        ROOT + 58,
        ROOT + 62,
        FAT + 12,
        FAT + SIZE + 4000,
    ] {
        usb.bytes.borrow_mut()[pos] ^= 1;
        assert!(usb.save().is_err());
        usb.bytes.borrow_mut()[pos] ^= 1;
    }
    for base in [FAT, FAT + SIZE] {
        usb.bytes.borrow_mut()[base + 7] = 7;
    }
    assert!(usb.save().unwrap_err().contains("unclean"));
    assert_eq!(usb.writes.get(), 0);
}

#[test]
fn create_fragmented_file_then_append_without_touching_metadata_or_neighbour() {
    let usb = Usb::blank();
    for base in [FAT, FAT + SIZE] {
        usb.bytes.borrow_mut()[base + 16..base + 20].copy_from_slice(&0x0fffffffu32.to_le_bytes());
    }
    usb.bytes.borrow_mut()[LOG..].fill(42);
    assert_eq!(usb.save(), Ok(513));
    let before = usb.bytes.borrow().clone();
    assert_eq!(&before[ROOT + 32..ROOT + 44], b"KUIBOOT LOG ");
    assert_eq!(&before[FAT..FAT + SIZE], &before[FAT + SIZE..ROOT]);
    assert_eq!(&before[LOG..LOG + 512], &[1; 512]);
    assert_eq!(&before[LOG + 512..LOG + 1024], &[42; 512]);
    assert_eq!(before[LOG + 1024], 1);
    assert_eq!(before[LOG + 1025], 0);
    assert_eq!(usb.save(), Ok(513));
    let start = LOG + SLOT + 512;
    let after = usb.bytes.borrow();
    assert_eq!(after[..start], before[..start]);
    assert_eq!(after[start], 2);
    assert_eq!(after[start + 513..], before[start + 513..]);
}

#[test]
fn no_free_clusters_or_flush_failure_never_publish_a_file() {
    let usb = Usb::blank();
    usb.bytes.borrow_mut()[FAT + 12..FAT + SIZE].fill(255);
    usb.bytes.borrow_mut()[FAT + SIZE + 12..ROOT].fill(255);
    assert!(usb.save().unwrap_err().contains("space"));
    assert_eq!(usb.writes.get(), 0);
    let usb = Usb::blank();
    usb.fail_flush.set(true);
    assert_eq!(usb.save(), Err("flush"));
    assert_eq!(usb.bytes.borrow()[ROOT + 32], 0);
}

#[test]
fn stale_directory_tail_is_not_exposed_by_file_creation() {
    let usb = Usb::blank();
    usb.bytes.borrow_mut()[ROOT + 64..ROOT + 75].copy_from_slice(b"STALE   TXT");
    assert!(usb.save().is_err());
    assert_eq!(usb.writes.get(), 0);
}

#[test]
fn ordinary_four_kib_clusters_support_repeated_appends() {
    let usb = Usb::blank();
    let mut b = usb.bytes.borrow_mut();
    b[PART + 13] = 8;
    b[PART + 32..PART + 36].copy_from_slice(&800000u32.to_le_bytes());
    drop(b);
    for seq in 1..=2 {
        let file = find(&usb, 2048, 800000).unwrap().unwrap();
        assert_eq!(file.append(|n| vec![n as u8; SLOT]), Ok(SLOT));
        assert_eq!(
            usb.bytes.borrow()[ROOT + 4096 + (seq - 1) * SLOT],
            seq as u8
        );
    }
}

#[test]
fn failed_flush_torn_records_and_full_file_never_reuse_a_slot() {
    let usb = Usb::new();
    usb.fail_flush.set(true);
    assert_eq!(usb.save(), Err("flush"));
    usb.fail_flush.set(false);
    usb.bytes.borrow_mut()[LOG + SLOT + 4096] = 97;
    assert_eq!(usb.save(), Ok(513));
    let mut b = usb.bytes.borrow_mut();
    assert_eq!(b[LOG], 1);
    assert_eq!(b[LOG + SLOT + 4096], 97);
    assert_eq!(b[LOG + 2 * SLOT], 3);
    b[LOG + 3 * SLOT..].fill(1);
    drop(b);
    assert!(usb.save().unwrap_err().contains("full"));
    assert_eq!(usb.writes.get(), 2);
}

#[test]
fn inventory_reports_the_actual_root_label_and_never_writes() {
    let usb = Usb::new();
    assert_eq!(
        volume::describe(&usb, 2048, 131072).unwrap(),
        r#"FAT32 label="KUI-LOG" (label matches)"#
    );
    // The BPB still says KUI-LOG. The root entry controls selection.
    for (raw, displayed) in [
        (b"KUI_LOG    ", "KUI_LOG"),
        (b"kui-log    ", "kui-log"),
        (b"\n\r\x1b\"\\      ", "?????"),
    ] {
        usb.bytes.borrow_mut()[ROOT..ROOT + 11].copy_from_slice(raw);
        assert!(find(&usb, 2048, 131072).unwrap().is_none());
        assert_eq!(
            volume::describe(&usb, 2048, 131072).unwrap(),
            format!(r#"FAT32 label="{displayed}" (label mismatch)"#)
        );
    }
    assert_eq!(usb.writes.get(), 0);
}

#[test]
fn inventory_rejects_exfat_root_outside_its_partition() {
    let usb = Usb::new();
    {
        let mut b = usb.bytes.borrow_mut();
        b[PART + 3..PART + 11].copy_from_slice(b"EXFAT   ");
        b[PART + 108] = 9;
        b[PART + 96..PART + 100].copy_from_slice(&u32::MAX.to_le_bytes());
    }
    assert_eq!(
        volume::describe(&usb, 2048, 131072),
        Err("exFAT root out of bounds")
    );
    assert_eq!(usb.writes.get(), 0);
}

#[test]
fn silent_corruption_does_not_report_success_or_publish_a_bad_chain() {
    let usb = Usb::blank();
    usb.corrupt_at.set(Some(FAT + SIZE));
    assert_eq!(usb.save(), Err("FAT32 copies disagree"));
    assert_eq!(usb.bytes.borrow()[ROOT + 32], 0);
    let usb = Usb::blank();
    usb.corrupt_at.set(Some(ROOT));
    assert_eq!(usb.save(), Err("FAT32 directory readback failed"));
    assert_eq!(usb.bytes.borrow()[LOG], 0);
}

// Read the published short entry and follow the on-image FAT one cluster at
// a time. Do not use the writer's geometry, cluster walker or range helpers.
fn read_root_log(image: &[u8], start: usize) -> Vec<u8> {
    let b = &image[start..];
    let half = |at| u16::from_le_bytes([b[at], b[at + 1]]) as usize;
    let word = |at| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let bytes = half(11);
    let cluster_size = bytes * usize::from(b[13]);
    let fat = half(14) * bytes;
    let data = fat + usize::from(b[16]) * word(36) * bytes;
    let cluster = |n: usize| &b[data + (n - 2) * cluster_size..][..cluster_size];
    let dir = cluster(word(44));
    let entry = dir
        .chunks_exact(32)
        .take_while(|item| item[0] != 0)
        .find(|item| &item[..11] == b"KUIBOOT LOG")
        .unwrap();
    let size = u32::from_le_bytes(entry[28..32].try_into().unwrap()) as usize;
    assert_eq!(size, 1 << 20);
    let mut next = u32::from_le_bytes([entry[26], entry[27], entry[20], entry[21]]) as usize;
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        out.extend_from_slice(cluster(next));
        next = word(fat + 4 * next) & 0x0fff_ffff;
    }
    assert!(next >= 0x0fff_fff8);
    out.truncate(size);
    out
}

#[test]
fn independent_reader_finds_new_and_existing_records_across_fragmentation() {
    let usb = Usb::blank();
    for base in [FAT, FAT + SIZE] {
        usb.bytes.borrow_mut()[base + 16..base + 20].copy_from_slice(&0x0fff_ffffu32.to_le_bytes());
    }
    let mut expected = vec![0u8; 1 << 20];
    for (idx, n) in [3725, 65536].into_iter().enumerate() {
        let record: Vec<u8> = (0..n).map(|i| (i % 251 + 1) as u8).collect();
        expected[idx * 65536..idx * 65536 + n].copy_from_slice(&record);
        let file = find(&usb, 2048, 131072).unwrap().unwrap();
        assert_eq!(
            file.append(|seq| {
                assert_eq!(seq, idx + 1);
                record
            }),
            Ok(n)
        );
        assert_eq!(read_root_log(&usb.bytes.borrow(), PART), expected);
    }
}

// Model a device that acknowledges the data write but loses the directory,
// changes both FAT copies, or writes beyond the requested record on flush.
struct LostOnFlush(Usb, usize);
impl Media for LostOnFlush {
    fn read(&self, lba: u64, b: &mut [u8]) -> Result<()> {
        self.0.read(lba, b)
    }
    fn write(&self, lba: u64, b: &[u8]) -> Result<()> {
        self.0.write(lba, b)
    }
    fn flush(&self) -> Result<()> {
        self.0.flush()?;
        let mut bytes = self.0.bytes.borrow_mut();
        bytes[self.1] ^= 1;
        if self.1 == FAT + 12 {
            bytes[self.1 + SIZE] ^= 1;
        }
        Ok(())
    }
}

#[test]
fn acknowledged_writes_must_reopen_by_name_and_recheck_the_whole_slot() {
    for offset in [ROOT + 32, FAT + 12, LOG, LOG + SLOT - 1] {
        let usb = LostOnFlush(Usb::new(), offset);
        let file = find(&usb, 2048, 131072).unwrap().unwrap();
        assert!(
            file.append(|_| vec![42; 3725]).is_err(),
            "lost byte {offset}"
        );
        assert_eq!(usb.0.writes.get(), 1);
    }
}

#[test]
fn damaged_declared_backup_boot_sector_prevents_writes() {
    let usb = Usb::new();
    usb.bytes.borrow_mut()[PART + 50] = 6;
    assert!(usb.save().is_err());
    assert_eq!(usb.writes.get(), 0);
}
