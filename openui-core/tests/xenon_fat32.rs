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
    assert!(browser.command("ls", 40, &mut output).is_err());
    let mut disk = image();
    let data = disk.0.get_mut(&584).unwrap();
    data[..220].copy_from_slice("x\n".repeat(110).as_bytes());
    let mut browser = usb_browser::Browser::new(Some(Box::new(disk)));
    for cmd in ["cd ../../docs", "pwd"] {
        browser.command(cmd, 40, &mut output).unwrap();
    }
    assert!(browser.command("cd missing", 40, &mut output).is_err());
    browser.command("pwd", 40, &mut output).unwrap();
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
