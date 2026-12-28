//! Sparse in-memory FAT32 disk shared by the host and PowerPC guest checks.
use super::{
    fat32::{self, Media, Sector},
    Browser,
};
use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, vec};
use core::cell::Cell;

const BOOT: u32 = 2048;
const DATA: u32 = 262144;
const ROOT: u32 = 2080;

#[derive(Default)]
pub struct Probe {
    pub writes: Cell<usize>,
    pub fail_flush: Cell<bool>,
    pub fail_after_header: Cell<bool>,
}

struct Disk {
    pages: BTreeMap<u32, Sector>,
    probe: Rc<Probe>,
}

impl Media for Disk {
    fn sectors(&self) -> u32 {
        DATA + 131072
    }
    fn read(&mut self, n: u32, out: &mut Sector) -> fat32::Result<()> {
        assert!(n < self.sectors());
        *out = self.pages.get(&n).copied().unwrap_or([0; 512]);
        Ok(())
    }
    fn write(&mut self, n: u32, data: &Sector) -> fat32::Result<()> {
        assert!((DATA..self.sectors()).contains(&n));
        self.probe.writes.set(self.probe.writes.get() + 1);
        self.pages.insert(n, *data);
        if n == DATA + 9 && &data[..8] == b"KUIREDO1" && self.probe.fail_after_header.get() {
            self.probe.fail_flush.set(true);
        }
        Ok(())
    }
    fn flush(&mut self) -> fat32::Result<()> {
        if self.probe.fail_flush.get() {
            return Err("flush failed");
        }
        Ok(())
    }
}

fn put(b: &mut Sector, at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

// Sparse two-partition image with /docs/test.bin on boot and a fresh KUI_DATA.
pub fn fixture() -> (Browser, Rc<Probe>) {
    let mut pages = BTreeMap::new();
    let mut mbr = [0; 512];
    mbr[510..].copy_from_slice(&[85, 170]);
    mbr[446] = 128;
    mbr[450] = 12;
    mbr[466] = 12;
    for (at, n) in [(454, BOOT), (458, DATA - BOOT), (470, DATA), (474, 131072)] {
        put(&mut mbr, at, n);
    }
    pages.insert(0, mbr);
    let mut b = [0; 512];
    b[11..17].copy_from_slice(&[0, 2, 1, 64, 0, 2]);
    for (at, n) in [
        (28, DATA),
        (32, 131072),
        (36, 1008),
        (44, 2),
        (48, 0x60001),
        (67, 77),
    ] {
        put(&mut b, at, n);
    }
    b[71..82].copy_from_slice(b"KUI_DATA   ");
    b[510..].copy_from_slice(&[85, 170]);
    pages.insert(DATA, b);
    pages.insert(DATA + 6, b);
    let mut marker = [0; 512];
    marker[..8].copy_from_slice(b"KUIDATA1");
    put(&mut marker, 8, 77);
    pages.insert(DATA + 8, marker);
    let mut root = [0; 512];
    root[..12].copy_from_slice(b"KUI_DATA   \x08");
    pages.insert(DATA + ROOT, root);
    let mut info = [0; 512];
    for (at, n) in [
        (0, 0x41615252),
        (484, 0x61417272),
        (488, 128976),
        (492, 18),
        (508, 0xaa550000),
    ] {
        put(&mut info, at, n);
    }
    pages.insert(DATA + 1, info);
    pages.insert(DATA + 7, info);
    let mut fat = [0; 512];
    put(&mut fat, 0, 0xffffff8);
    put(&mut fat, 4, 0xfffffff);
    for c in 2..=17 {
        put(
            &mut fat,
            c * 4,
            if c == 17 { 0xfffffff } else { c as u32 + 1 },
        );
    }
    pages.insert(DATA + 64, fat);
    pages.insert(DATA + 1072, fat);

    put(&mut b, 28, BOOT);
    b[71..82].copy_from_slice(b"BOOT       ");
    pages.insert(BOOT, b);
    for c in 2..=4 {
        put(&mut fat, c * 4, 0xfffffff);
    }
    pages.insert(BOOT + 64, fat);
    root[..12].copy_from_slice(b"DOCS       \x10");
    root[26] = 3;
    pages.insert(BOOT + ROOT, root);
    let mut folder = [0; 512];
    folder[..11].copy_from_slice(b"TEST    BIN");
    folder[26] = 4;
    put(&mut folder, 28, 5);
    pages.insert(BOOT + ROOT + 1, folder);
    let mut file = [0; 512];
    file[..5].copy_from_slice(b"ab\0\xffz");
    pages.insert(BOOT + ROOT + 2, file);
    let probe = Rc::new(Probe::default());
    let disk = Disk {
        pages,
        probe: probe.clone(),
    };
    (Browser::new(Some(Box::new(disk))), probe)
}

pub fn select(browser: &mut Browser, command: &str) {
    browser.command(command, 80, &mut vec![]).unwrap();
}
