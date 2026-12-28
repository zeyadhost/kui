//! Process file I/O through the real Xenon browser and FAT32 journal.
extern crate alloc;
#[path = "../../kernel/src/arch/xenon/fat32.rs"]
mod fat32;
#[path = "../../kernel/src/arch/xenon/usb_browser.rs"]
mod usb_browser;
#[path = "../../kernel/src/arch/xenon/user"]
mod user {
    mod files;
    pub use files::Files;
}

#[path = "../../kernel/src/arch/xenon/user/check/disk.rs"]
mod disk;
use disk::{fixture, select};
use fat32::MAX_FILE;
use usb_browser::Browser;
use user::Files;

const CREATE: u64 = 0xc1;
#[test]
fn boot_is_read_only_and_each_open_has_a_private_cursor() {
    let (mut b, probe) = fixture();
    let mut f = Files::default();
    assert_eq!(f.open(&mut b, "new", CREATE), Err(-30));
    assert_eq!(f.open(&mut b, "docs", 0), Err(-21));
    assert_eq!(f.open(&mut b, "missing", 0), Err(-2));
    select(&mut b, "cd docs");
    assert_eq!(f.open(&mut b, "test.bin", 0), Ok(3));
    assert_eq!(f.open(&mut b, "/DOCS/TEST.BIN", 0), Ok(4));
    assert_eq!(f.write(3, b"x"), Err(-9));
    assert_eq!(f.read(3, &mut []), Ok(0));
    let mut dst = [1; 5];
    assert_eq!(f.read(3, &mut dst[..2]), Ok(2));
    assert_eq!(&dst[..2], b"ab");
    select(&mut b, "use data");
    assert_eq!(f.read(3, &mut dst), Ok(3));
    assert_eq!(&dst, b"\0\xffz\x01\x01");
    assert_eq!(f.read(3, &mut dst), Ok(0));
    assert_eq!(f.read(4, &mut dst), Ok(5));
    assert_eq!(&dst, b"ab\0\xffz");
    assert_eq!(f.close(&mut b, 3), Ok(0));
    assert_eq!(f.read(3, &mut dst), Err(-9));
    assert_eq!(probe.writes.get(), 0);
}

#[test]
fn descriptor_bounds_and_reuse_are_per_process() {
    let (mut b, _) = fixture();
    let mut f = Files::default();
    for fd in [0, 1, 2, 3, 11, u64::MAX] {
        assert_eq!(f.read(fd, &mut []), Err(-9));
        assert_eq!(f.write(fd, &[]), Err(-9));
        assert_eq!(f.close(&mut b, fd), Err(-9));
    }
    for i in 3..=10 {
        assert_eq!(f.open(&mut b, "docs/test.bin", 0), Ok(i));
    }
    assert_eq!(f.open(&mut b, "docs/test.bin", 0), Err(-24));
    assert_eq!(Files::default().open(&mut b, "docs/test.bin", 0), Ok(3));
    assert_eq!(f.close(&mut b, 7), Ok(0));
    assert_eq!(f.open(&mut b, "docs/test.bin", 0), Ok(7));
}

#[test]
fn only_exclusive_root_creates_are_accepted_and_visible_after_close() {
    let (mut b, probe) = fixture();
    select(&mut b, "use data");
    assert_eq!(b.prompt(), "data:/ $ ");
    let mut f = Files::default();
    for flags in [1, 2, 0x41, 0xc0, 0x241, u64::MAX] {
        assert_eq!(f.open(&mut b, "x", flags), Err(-22));
    }
    for name in [
        "",
        "a/b",
        "../x",
        "//x",
        "x\\y",
        "bad?",
        "a\0x",
        "con.txt",
        "kui_data",
        &"x".repeat(81),
    ] {
        assert_eq!(f.open(&mut b, name, CREATE), Err(-22), "{name:?}");
    }
    assert_eq!(f.open(&mut b, &"x".repeat(1025), 0), Err(-36));
    let name = "My Output.bin";
    assert_eq!(f.open(&mut b, "/My Output.bin", CREATE), Ok(3));
    assert_eq!(f.open(&mut b, "my output.BIN", CREATE), Err(-17));
    assert_eq!(f.read(3, &mut [0]), Err(-9));
    let data = vec![0xfe; MAX_FILE];
    for chunk in data.chunks(4096) {
        assert_eq!(f.write(3, chunk), Ok(4096));
    }
    assert_eq!(f.open(&mut b, name, 0), Err(-2));
    assert_eq!(probe.writes.get(), 0);
    assert_eq!(f.close(&mut b, 3), Ok(0));
    assert!(probe.writes.get() > 0);
    assert_eq!(f.open(&mut b, name, CREATE), Err(-17));
    assert_eq!(f.open(&mut b, "KUI00001.BIN", CREATE), Err(-17));
    assert_eq!(f.open(&mut b, name, 0), Ok(3));
    let mut read = vec![0; MAX_FILE];
    assert_eq!(f.read(3, &mut read), Ok(MAX_FILE as i64));
    assert_eq!(read, data);
    assert_eq!(f.open(&mut b, "empty", CREATE), Ok(4));
    assert_eq!(f.close(&mut b, 4), Ok(0));
    assert!(b.read_file("empty").unwrap().is_empty());
}

#[test]
fn dropping_overflow_or_failed_close_cannot_publish_a_prefix() {
    let (mut b, probe) = fixture();
    select(&mut b, "use data");
    for failure in ["drop", "overflow", "flush", "switch"] {
        let mut f = Files::default();
        assert_eq!(f.open(&mut b, "new", CREATE), Ok(3));
        assert_eq!(f.write(3, b"prefix"), Ok(6));
        match failure {
            "drop" => drop(f),
            "overflow" => {
                assert_eq!(f.write(3, &vec![1; MAX_FILE]), Err(-27));
                assert_eq!(f.write(3, b"x"), Err(-27));
                assert_eq!(f.close(&mut b, 3), Err(-27));
            }
            "flush" => {
                probe.fail_flush.set(true);
                assert_eq!(f.close(&mut b, 3), Err(-5));
                probe.fail_flush.set(false);
                assert_eq!(f.close(&mut b, 3), Err(-9));
            }
            _ => {
                select(&mut b, "use boot");
                assert_eq!(f.close(&mut b, 3), Err(-30));
                select(&mut b, "use data");
            }
        }
        assert_eq!(probe.writes.get(), 0);
        assert_eq!(b.read_file("new"), Err("File or folder not found"));
    }
}

#[test]
fn racing_create_never_replaces_the_winner_or_prompts_for_confirmation() {
    let (mut b, probe) = fixture();
    select(&mut b, "use data");
    let mut first = Files::default();
    let mut second = Files::default();
    assert_eq!(first.open(&mut b, "winner", CREATE), Ok(3));
    assert_eq!(second.open(&mut b, "WINNER", CREATE), Ok(3));
    assert_eq!(first.write(3, b"keep"), Ok(4));
    assert_eq!(second.write(3, b"replace"), Ok(7));
    assert_eq!(first.close(&mut b, 3), Ok(0));
    let writes = probe.writes.get();
    assert_eq!(second.close(&mut b, 3), Err(-17));
    assert!(b.command("confirm", 80, &mut vec![]).is_err());
    assert_eq!(probe.writes.get(), writes);
    assert_eq!(b.read_file("winner").unwrap(), b"keep");
}

#[test]
fn late_close_error_leaves_recovery_to_explicit_volume_selection() {
    let (mut b, probe) = fixture();
    select(&mut b, "use data");
    let mut f = Files::default();
    assert_eq!(f.open(&mut b, "recover", CREATE), Ok(3));
    let contents = [0x5a; 1025];
    assert_eq!(f.write(3, &contents), Ok(1025));
    probe.fail_after_header.set(true);
    assert_eq!(f.close(&mut b, 3), Err(-5));
    assert_eq!(f.close(&mut b, 3), Err(-9));
    probe.fail_flush.set(false);
    let writes = probe.writes.get();
    b.cancel(); // Cancelling terminal confirmation cannot clear a durable redo.

    assert_eq!(f.open(&mut b, "recover", 0), Err(-5));
    assert_eq!(f.open(&mut b, "other", CREATE), Err(-5));
    assert_eq!(probe.writes.get(), writes);
    select(&mut b, "use data");
    assert_eq!(b.read_file("recover").unwrap(), contents);
}
