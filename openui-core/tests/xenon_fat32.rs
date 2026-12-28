extern crate alloc;
#[path = "../../kernel/src/arch/xenon/fat32.rs"]
mod fat32;
#[path = "../../kernel/src/arch/xenon/usb_browser.rs"]
mod usb_browser;
use fat32::{Media, Sector, Volume};
use std::collections::BTreeMap;

struct Image(BTreeMap<u32, Sector>);
impl Media for Image {
    fn sectors(&self) -> u32 {
        70001
    }
    fn read(&mut self, n: u32, out: &mut Sector) -> fat32::Result<()> {
        assert!(n < self.sectors());
        *out = *self.0.get(&n).ok_or("unreadable sector")?;
        Ok(())
    }
}
fn put(b: &mut [u8], offset: usize, value: u32) {
    b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn image() -> Image {
    let mut b = [0; 512];
    b[11..18].copy_from_slice(&[0, 2, 1, 32, 0, 1, 0]);
    put(&mut b, 32, 70000);
    put(&mut b, 36, 550);
    put(&mut b, 44, 2);
    b[510..].copy_from_slice(&[85, 170]);
    let mut table = [0; 512];
    for (cluster, next) in [
        (2, 7),
        (7, 0xfffffff),
        (3, 0xfffffff),
        (4, 9),
        (9, 0xfffffff),
    ] {
        put(&mut table, cluster * 4, next);
    }
    let mut root = [0; 512];
    for r in root.chunks_exact_mut(32) {
        r[0] = 0xe5;
    }
    let mut tail = [0; 512];
    tail[..11].copy_from_slice(b"DOCS       ");
    tail[11] = 16;
    tail[26] = 3;
    let mut folder = [0; 512];
    folder[..11].copy_from_slice(b"TEST    TXT");
    folder[26] = 4;
    put(&mut folder, 28, 517);
    folder[32..43].copy_from_slice(b"EMPTY   TXT");
    Image(BTreeMap::from([
        (0, b),
        (32, table),
        (582, root),
        (587, tail),
        (583, folder),
        (584, [b'A'; 512]),
        (589, [b'Z'; 512]),
    ]))
}
#[test]
fn fragmented_directory_and_file_stop_at_declared_length() {
    let mut disk = image();
    let mut fs = Volume::mount(&mut disk).unwrap();
    let entries = fs.list("/").unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "docs");
    let data = fs.read_file("/DoCs/TEST.txt").unwrap();
    assert_eq!(data.len(), 517);
    assert_eq!(&data[511..], b"AZZZZZ");
    assert!(fs.read_file("/docs/empty.txt").unwrap().is_empty());
    assert!(fs.list("/docs/test.txt").is_err());
    assert!(fs.read_file("/docs").is_err());
    assert!(fs.read_file("/missing").is_err());
}
#[test]
fn rejects_cycles_free_bad_truncated_or_unreadable_clusters() {
    for next in [0, 1, 4, 0xffffff7, 0xfffffff, 71000] {
        let mut disk = image();
        put(disk.0.get_mut(&32).unwrap(), 16, next);
        assert!(Volume::mount(&mut disk)
            .unwrap()
            .read_file("/docs/test.txt")
            .is_err());
    }
    let mut disk = image();
    disk.0.remove(&589);
    assert_eq!(
        Volume::mount(&mut disk)
            .unwrap()
            .read_file("/docs/test.txt")
            .unwrap_err(),
        "unreadable sector"
    );
    put(disk.0.get_mut(&32).unwrap(), 28, 2);
    assert!(Volume::mount(&mut disk).unwrap().list("/").is_err());
}
#[test]
fn mbr_ranges_and_fat_geometry_are_bounded() {
    let mut disk = Image(image().0.into_iter().map(|(k, v)| (k + 1, v)).collect());
    let mut m = [0; 512];
    m[510..].copy_from_slice(&[85, 170]);
    m[450] = 12;
    put(&mut m, 454, 1);
    put(&mut m, 458, 70000);
    disk.0.insert(0, m);
    assert_eq!(
        Volume::mount(&mut disk)
            .unwrap()
            .list("/docs")
            .unwrap()
            .len(),
        2
    );
    for (at, value) in [(454, u32::MAX), (458, 70001), (458, 0), (458, 69999)] {
        let mut bad = m;
        put(&mut bad, at, value);
        disk.0.insert(0, bad);
        assert!(Volume::mount(&mut disk).is_err());
    }
    for (at, value) in [
        (32, u32::MAX),
        (36, 1),
        (36, u32::MAX),
        (44, 1),
        (44, 70000),
        (40, 0x81),
    ] {
        let mut disk = image();
        put(disk.0.get_mut(&0).unwrap(), at, value);
        assert!(Volume::mount(&mut disk).is_err());
    }
}

#[test]
fn terminal_navigation_errors_and_paging() {
    let mut output = vec![];
    let mut browser = usb_browser::Browser::new(None);
    assert_eq!(browser.prompt(), "xenon $ ");
    assert!(browser.command("ls", 40, &mut output).is_err());
    let mut disk = image();
    let data = disk.0.get_mut(&584).unwrap();
    data[..220].copy_from_slice("x\n".repeat(110).as_bytes());
    let mut browser = usb_browser::Browser::new(Some(Box::new(disk)));
    assert_eq!(browser.prompt(), "boot:/ $ ");
    for cmd in ["cd ../../docs", "pwd"] {
        browser.command(cmd, 40, &mut output).unwrap();
    }
    assert!(browser.command("cd missing", 40, &mut output).is_err());
    browser.command("pwd", 40, &mut output).unwrap();
    assert_eq!(browser.prompt(), "boot:/docs $ ");
    assert_eq!(output, ["/docs", "/docs", "/docs"]);
    output.clear();
    browser.command("cat test.txt", 40, &mut output).unwrap();
    assert_eq!(output.len(), 101);
    assert_eq!(output.last().unwrap(), "Type more to continue");
    output.clear();
    browser.command("more", 40, &mut output).unwrap();
    assert_eq!(output.iter().filter(|l| *l == "x").count(), 10);
    assert_eq!(output[10..].concat(), format!("{}ZZZZZ", "A".repeat(292)));
    assert!(browser.command("more", 40, &mut output).is_err());
    browser.command("cd ..", 40, &mut output).unwrap();
    assert_eq!(output.last().unwrap(), "/");
}

#[test]
fn refuse_oversize_and_binary_files_without_partial_output() {
    for (len, first) in [(65537, b'A'), (512, 0), (512, 0xff)] {
        let mut disk = image();
        put(disk.0.get_mut(&583).unwrap(), 28, len);
        disk.0.get_mut(&584).unwrap()[0] = first;
        let mut browser = usb_browser::Browser::new(Some(Box::new(disk)));
        let mut output = vec![];
        assert!(browser
            .command("cat /docs/test.txt", 40, &mut output)
            .is_err());
        assert!(output.is_empty());
    }
}

mod writes {
    use super::*;
    use fat32::write::{Action, Data};
    const BASE: u32 = 262144;
    const ROOT: u32 = BASE + 2080;
    #[derive(Clone, Default)]
    struct Disk {
        pages: BTreeMap<u32, Sector>,
        steps: usize,
        stop: Option<usize>,
    }
    impl Disk {
        fn fresh() -> Self {
            let mut d = Self::default();
            let mut m = [0; 512];
            m[510..].copy_from_slice(&[85, 170]);
            m[446] = 128;
            m[450] = 12;
            m[466] = 12;
            for (off, n) in [(454, 2048), (458, BASE - 2048), (470, BASE), (474, 131072)] {
                put(&mut m, off, n);
            }
            d.pages.insert(0, m);
            let mut b = [0; 512];
            b[11..17].copy_from_slice(&[0, 2, 1, 64, 0, 2]);
            for (off, n) in [
                (28, BASE),
                (32, 131072),
                (36, 1008),
                (44, 2),
                (48, 0x60001),
                (67, 77),
            ] {
                put(&mut b, off, n);
            }
            b[71..82].copy_from_slice(b"KUI_DATA   ");
            b[510..].copy_from_slice(&[85, 170]);
            let mut marker = [0; 512];
            marker[..8].copy_from_slice(b"KUIDATA1");
            put(&mut marker, 8, 77);
            d.pages.insert(BASE + 8, marker);
            let mut root = [0; 512];
            root[..12].copy_from_slice(b"KUI_DATA   \x08");
            d.pages.insert(ROOT, root);
            let mut info = [0; 512];
            for (off, n) in [
                (0, 0x41615252),
                (484, 0x61417272),
                (488, 128976),
                (492, 18),
                (508, 0xaa550000),
            ] {
                put(&mut info, off, n);
            }
            let mut table = [0; 512];
            put(&mut table, 0, 0xffffff8);
            put(&mut table, 4, 0xfffffff);
            for c in 2..=17 {
                put(
                    &mut table,
                    c * 4,
                    if c == 17 { 0xfffffff } else { c as u32 + 1 },
                );
            }
            for i in 0..2 {
                d.pages.insert(BASE + 6 * i, b);
                d.pages.insert(BASE + 1 + 6 * i, info);
                d.pages.insert(BASE + 64 + 1008 * i, table);
            }
            d
        }
        fn step(&mut self) -> fat32::Result<()> {
            if self.stop == Some(self.steps) {
                return Err("power cut");
            }
            self.steps += 1;
            Ok(())
        }
        fn run(&mut self, name: &str, action: Action) -> fat32::Result<()> {
            Data::open(self, false)?.plan(name, action)?.commit(self)
        }
        fn load(&mut self, name: &str) -> Option<Vec<u8>> {
            let mut data = Data::open(self, true).unwrap();
            let mut volume = Volume::mount(&mut data).unwrap();
            let files = volume.list("/").unwrap();
            files
                .iter()
                .find(|f| f.name == name)
                .map(|_| volume.read_file(&format!("/{name}")).unwrap())
        }
        fn check(&mut self) {
            assert_eq!(self.pages[&(BASE + 64)], self.pages[&(BASE + 1072)]);
            assert_eq!(self.pages[&(BASE + 1)], self.pages[&(BASE + 7)]);
            assert_eq!(
                self.pages.get(&(BASE + 9)).copied().unwrap_or([0; 512]),
                [0; 512]
            );
            let mut data = Data::open(self, false).unwrap();
            assert!(data.plan("verify", Action::Create).is_ok());
        }
    }
    impl Media for Disk {
        fn sectors(&self) -> u32 {
            BASE + 131072
        }
        fn read(&mut self, n: u32, out: &mut Sector) -> fat32::Result<()> {
            assert!(n < self.sectors());
            *out = self.pages.get(&n).copied().unwrap_or([0; 512]);
            Ok(())
        }
        fn write(&mut self, n: u32, data: &Sector) -> fat32::Result<()> {
            assert!((BASE..self.sectors()).contains(&n));
            self.step()?;
            self.pages.insert(n, *data);
            Ok(())
        }
        fn flush(&mut self) -> fat32::Result<()> {
            self.step()
        }
    }

    #[test]
    fn power_cut_at_every_write_and_flush_recovers_one_complete_version() {
        let mut disk = Disk::fresh();
        disk.run("keep", Action::Write(b"unchanged")).unwrap();
        disk.run("old", Action::Write(&[3; 777])).unwrap();
        let original = Some(vec![3; 777]);
        let renamed = "New name crossing directory slots.txt";
        let mut cuts = 0;
        for op in 0..5 {
            let apply = |d: &mut Disk| match op {
                0 => d.run("new", Action::Create),
                1 => d.run("old", Action::Write(&[8; 1537])),
                2 => d.run("old", Action::Rename(renamed)),
                3 => d.run("old", Action::Delete),
                _ => d.run("new", Action::Write(&[9; 1025])),
            };
            let mut complete = disk.clone();
            apply(&mut complete).unwrap();
            let state = |d: &mut Disk| (d.load("old"), d.load("new"), d.load(renamed));
            let before = state(&mut disk);
            let after = state(&mut complete);
            assert_eq!(before, (original.clone(), None, None));
            assert_ne!(before, after);
            for step in disk.steps..complete.steps {
                let mut copy = disk.clone();
                copy.stop = Some(step);
                assert!(apply(&mut copy).is_err());
                copy.stop = None;
                let got = state(&mut copy);
                assert!(got == before || got == after, "op {op}, step {step}");
                assert_eq!(copy.load("keep").unwrap(), b"unchanged");
                copy.check();
                cuts += 1;
            }
        }
        eprintln!("verified {cuts} interrupted write/flush points");
    }

    #[test]
    fn corrupt_log_wrong_volume_divergent_mirrors_and_stale_plans_fail_closed() {
        let mut disk = Disk::fresh();
        for (page, byte) in [
            (0, 470),
            (BASE + 8, 8),
            (BASE + 6, 28),
            (BASE + 9, 0),
            (BASE + 1072, 56),
            (BASE + 1, 484),
        ] {
            let mut bad = disk.clone();
            bad.pages.entry(page).or_insert([0; 512])[byte] ^= 1;
            let original = bad.pages.clone();
            assert!(Data::open(&mut bad, true)
                .and_then(|mut d| d.plan("x", Action::Create))
                .is_err());
            assert_eq!(bad.pages, original);
            assert_eq!(bad.steps, 0);
        }
        disk.run("log", Action::Write(b"version 1")).unwrap();
        let stale = Data::open(&mut disk, false)
            .unwrap()
            .plan("log", Action::Delete)
            .unwrap();
        disk.run("log", Action::Write(b"version 2")).unwrap();
        assert!(stale.commit(&mut disk).is_err());
        assert_eq!(disk.load("log").unwrap(), b"version 2");
        for step in 1..32 {
            let mut bad = disk.clone();
            bad.stop = Some(bad.steps + step);
            if bad.run("log", Action::Delete).is_err() && bad.pages[&(BASE + 9)][0] != 0 {
                bad.stop = None;
                assert!(Data::open(&mut bad, false).is_err());
                bad.pages.get_mut(&(BASE + 16)).unwrap()[1] ^= 1;
                let snapshot = bad.pages.clone();
                assert!(Data::open(&mut bad, true).is_err());
                assert_eq!(bad.pages, snapshot);
                return;
            }
        }
        panic!("never observed committed header");
    }

    #[test]
    fn replay_can_itself_be_interrupted_and_torn_metadata_is_rejected() {
        let mut d = Disk::fresh();
        d.run("memo", Action::Write(b"old")).unwrap();
        // Find the first durable redo header, before any destination changes.
        let mut saved = None;
        for step in 0..30 {
            let mut cut = d.clone();
            cut.stop = Some(cut.steps + step);
            if cut.run("memo", Action::Write(&[1; 1024])).is_err() && cut.pages[&(BASE + 9)][0] != 0
            {
                cut.stop = None;
                saved = Some(cut);
                break;
            }
        }
        let saved = saved.unwrap();
        let mut recovered = saved.clone();
        Data::open(&mut recovered, true).unwrap();
        for step in saved.steps..recovered.steps {
            let mut cut = saved.clone();
            cut.stop = Some(step);
            assert!(Data::open(&mut cut, true).is_err());
            cut.stop = None;
            assert_eq!(cut.load("memo").unwrap(), vec![1; 1024]);
            cut.check();
        }
        for page in [BASE + 9, BASE + 64, ROOT] {
            let mut damaged = saved.clone();
            damaged.pages.get_mut(&page).unwrap()[99] ^= 1;
            let steps = damaged.steps;
            assert!(Data::open(&mut damaged, true).is_err());
            assert_eq!(damaged.steps, steps);
        }
    }

    #[test]
    fn readonly_unmarked_and_unflushable_media_never_receive_a_write() {
        let mut browser = usb_browser::Browser::new(Some(Box::new(image())));
        assert!(browser.command("use data", 80, &mut vec![]).is_err());
        assert!(browser.command("create test", 80, &mut vec![]).is_err());
        let mut d = Disk::fresh();
        d.stop = Some(0);
        let before = d.pages.clone();
        assert!(d.run("test", Action::Write(b"value")).is_err());
        assert_eq!(d.pages, before);
        d.stop = None;
        d.run("test", Action::Write(b"value")).unwrap();
        d.pages.get_mut(&ROOT).unwrap()[32 + 11] |= 1;
        let before = d.pages.clone();
        assert!(d.run("test", Action::Delete).is_err());
        assert_eq!(d.pages, before);
    }

    #[test]
    fn full_and_crosslinked_volumes_do_not_lose_files() {
        let mut d = Disk::fresh();
        d.run("a", Action::Write(b"one")).unwrap();
        d.run("b", Action::Write(b"two")).unwrap();
        assert_eq!(&d.pages[&ROOT][32 + 22..32 + 26], &[0, 0, 0x21, 0]);
        let mut bad = d.clone();
        bad.pages.get_mut(&ROOT).unwrap()[64 + 26] = 18;
        assert!(bad.run("a", Action::Delete).is_err());
        assert_eq!(bad.steps, d.steps);
        for page in [BASE + 1, BASE + 7] {
            put(d.pages.get_mut(&page).unwrap(), 488, 0);
        }
        assert!(d.run("a", Action::Write(&[42; 513])).is_err());
        assert_eq!(d.load("a").unwrap(), b"one");
        assert_eq!(d.load("b").unwrap(), b"two");
    }

    #[test]
    fn maximum_file_and_names_across_sectors() {
        let mut d = Disk::fresh();
        for i in 0..14 {
            d.run(&format!("file{i}"), Action::Create).unwrap();
        }
        let name = "a".repeat(80);
        let data = vec![53; 65536];
        d.run(&name, Action::Write(&data)).unwrap();
        assert_eq!(d.load(&name).unwrap(), data);
        assert!(d.run("new", Action::Write(&[0; 65537])).is_err());
        assert!(d.run(&name, Action::Rename("FILE2")).is_err());
        d.run(&name, Action::Rename("short.txt")).unwrap();
        assert_eq!(d.load("short.txt").unwrap(), data);
        assert!(d.load(&name).is_none());
        d.run("short.txt", Action::Delete).unwrap();
        assert!(d.load("short.txt").is_none());
        d.check();
    }

    #[test]
    fn shell_requires_explicit_selection_and_immediate_confirmation() {
        let mut b = usb_browser::Browser::new(Some(Box::new(Disk::fresh())));
        let mut out = vec![];
        for cmd in ["create x", "write x y", "rm x", "rename a b", "confirm"] {
            assert!(b.command(cmd, 80, &mut out).is_err());
        }
        b.command("use data", 80, &mut out).unwrap();
        assert_eq!(b.prompt(), "data:/ $ ");
        b.command("write \"My file.txt\" hello", 80, &mut out)
            .unwrap();
        for cmd in [
            "create ../a",
            "create con.txt",
            "create bad?",
            "create \"My FILE.txt\"",
            "create kui00001.txt",
            "rm \"My file.txt\" extra",
        ] {
            assert!(b.command(cmd, 80, &mut out).is_err(), "{cmd}");
        }
        b.command("write kui00001.txt changed", 80, &mut out)
            .unwrap();
        assert!(out.iter().any(|s| s == "Replace My file.txt (5 bytes)?"));
        b.command("cancel", 80, &mut out).unwrap();
        assert!(b.command("confirm", 80, &mut out).is_err());
        b.command("rm kui00001.txt", 80, &mut out).unwrap();
        assert!(out.iter().any(|s| s == "Delete My file.txt (5 bytes)?"));
        b.command("cat My file.txt", 80, &mut out).unwrap();
        assert_eq!(out.last().unwrap(), "hello");
        assert!(b.command("confirm", 80, &mut out).is_err());
        b.command("rm kui00001.txt", 80, &mut out).unwrap();
        b.cancel();
        assert!(b.command("confirm", 80, &mut out).is_err());
        b.command("rm kui00001.txt", 80, &mut out).unwrap();
        b.command("confirm", 80, &mut out).unwrap();
        assert!(b.command("cat My file.txt", 80, &mut out).is_err());
    }
}

#[test]
fn shared_reader_preserves_wide_partition_offsets_and_import_limits() {
    use fat32::storage::{Directory, ReadSector, Reader};
    const START: u64 = u32::MAX as u64 + 17;
    struct Partition(Image);
    impl ReadSector for Partition {
        fn read_sector(&mut self, lba: u64, out: &mut Sector) -> fat32::Result<()> {
            assert!((START..START + 70000).contains(&lba));
            self.0.read((lba - START) as u32, out)
        }
    }
    let disk = image();
    let boot = disk.0[&0];
    let mut disk = Partition(disk);
    let policy = |max_sectors| Directory {
        max_sectors,
        max_name_bytes: 64,
        strict: true,
    };
    assert!(Reader::open(&mut disk, START, 69999, &boot, 64).is_err());
    assert!(Reader::open(&mut disk, u64::MAX - 1, 70000, &boot, 64).is_err());
    let mut reader = Reader::open(&mut disk, START, 70000, &boot, 64).unwrap();
    assert!(reader.entries::<5>(reader.root, policy(1)).is_err());
    let entries = reader.entries::<5>(reader.root, policy(2)).unwrap();
    assert_eq!(entries[0].name, "docs");
    let files = reader.entries::<5>(entries[0].cluster, policy(1)).unwrap();
    let bytes = reader
        .read(files[0].cluster, files[0].size as usize)
        .unwrap();
    assert_eq!(&bytes[511..], b"AZZZZZ");
}

#[test]
fn imports_reject_corrupt_names_that_the_interactive_browser_skips() {
    use fat32::storage::{Directory, Reader};
    let mut disk = image();
    disk.0.get_mut(&583).unwrap()[0] = b'/';
    let list = Volume::mount(&mut disk).unwrap().list("/docs").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "empty.txt");
    let boot = disk.0[&0];
    let mut reader = Reader::open(&mut disk as &mut dyn Media, 0, 70000, &boot, 64).unwrap();
    let policy = Directory {
        max_sectors: 64,
        max_name_bytes: 64,
        strict: true,
    };
    assert!(reader.entries::<5>(3, policy).is_err());
}

#[test]
fn selected_second_fat_takes_precedence_over_a_damaged_first_copy() {
    let Image(mut raw) = image();
    let mut boot = raw.remove(&0).unwrap();
    boot[16] = 2;
    boot[40] = 0x81; // Mirroring disabled, second FAT active.
    let mut relocated = Image(
        raw.into_iter()
            .map(|(lba, bytes)| (lba + 550, bytes))
            .collect(),
    );
    relocated.0.insert(0, boot);
    relocated.0.insert(32, [0; 512]);
    let bytes = Volume::mount(&mut relocated)
        .unwrap()
        .read_file("/docs/test.txt")
        .unwrap();
    assert_eq!(&bytes[511..], b"AZZZZZ");
    relocated.0.get_mut(&0).unwrap()[40] = 0x80;
    assert!(Volume::mount(&mut relocated).unwrap().list("/").is_err());
}
