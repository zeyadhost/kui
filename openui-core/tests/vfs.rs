#[path = "../../kernel/src/vfs.rs"]
mod vfs;
use vfs::*;

const FILE: File = File {
    name: "x.log",
    bytes: b"abc",
};
const PATH: &[u8] = b"/data/x.log";

#[test]
fn namespace_and_descriptor_limits() {
    assert_eq!(Files::new(None).open(PATH, 0), Err(-2));
    let mut f = Files::new(Some(FILE));
    for path in [
        b"/data/other.log".as_slice(),
        b"x.log",
        b"/data/../x.log",
        b"/data//x.log",
    ] {
        assert_eq!(f.open(path, 0), Err(-2));
    }
    for flags in [1, 2, 64, 512, 1024] {
        assert_eq!(f.open(PATH, flags), Err(-30));
    }
    for fd in 3..16 {
        assert_eq!(f.open(PATH, 0), Ok(fd));
    }
    assert_eq!(f.open(PATH, 0), Err(-24));
    assert!(f.can_write(1));
    assert_eq!(f.close(1), Ok(0));
    assert_eq!(f.close(1), Err(EBADF));
    assert_eq!(f.open(PATH, 0), Ok(1));
    assert!(!f.can_write(1));
    assert_eq!(f.close(u64::MAX), Err(EBADF));
}

#[test]
fn offsets_are_independent_and_bad_copies_do_not_consume_bytes() {
    let mut f = Files::new(Some(FILE));
    let mut input = b"stdin".as_slice();
    assert_eq!(f.open(PATH, 0), Ok(3));
    assert_eq!(f.open(PATH, 0), Ok(4));
    assert_eq!(f.read(3, 2, &mut input, |_| false), Err(EFAULT));
    assert_eq!(f.read(3, 2, &mut input, |s| s == b"ab"), Ok(2));
    assert_eq!(f.seek(3, i64::MAX, 1), Err(EINVAL));
    assert_eq!(f.seek(3, -4, 2), Err(EINVAL));
    assert_eq!(f.seek(3, 0, 1), Ok(2));
    assert_eq!(f.seek(4, 0, 1), Ok(0));
    assert_eq!(f.seek(3, 10, 0), Ok(10));
    assert_eq!(f.read(3, 9, &mut input, |_| panic!()), Ok(0));
    assert_eq!(f.seek(3, -1, 2), Ok(2));
    assert_eq!(f.read(3, u64::MAX, &mut input, |s| s == b"c"), Ok(1));
    assert_eq!(f.read(0, 2, &mut input, |s| s == b"st"), Ok(2));
    assert_eq!(input, b"din");
    assert_eq!(f.seek(0, 0, 0), Err(-29));
    assert_eq!(f.read(2, 1, &mut input, |_| true), Err(EBADF));
    assert!(PATH.len() < PATH_MAX);
}

#[test]
fn pipe_fds_share_the_file_table_and_require_two_free_slots() {
    let mut table = Files::new(Some(FILE));
    let mut pool = pipe::Pipes::new();
    let (r, w) = pool.pair(false).unwrap();
    assert_eq!(table.free_pair(), Ok([3, 4]));
    table.attach(3, r);
    table.attach(4, w);
    assert_eq!(table.pipe_end(3), Some(r));
    assert_eq!(table.ends().collect::<Vec<_>>(), vec![r, w]);
    assert_eq!(table.seek(3, 0, 0), Err(-29));
    for i in 5..15 {
        assert_eq!(table.open(PATH, 0), Ok(i));
    }
    assert_eq!(table.free_pair(), Err(-24));
    table.close(3).unwrap();
    pool.close(r);
    assert_eq!(table.free_pair(), Ok([3, 15]));
    assert_eq!(table.ends().count(), 1);
}
