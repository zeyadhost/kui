#[path="../../kernel/src/home.rs"]
mod home;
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
    for fd in 3..64 {
        assert_eq!(f.open(PATH, 0), Ok(fd));
    }
    assert_eq!(f.open(PATH, 0), Err(-24));
    assert!(f.is_stdin());
    assert_eq!(f.close(0), Ok(0));
    assert!(!f.is_stdin());
    assert_eq!(f.open(PATH, 0), Ok(0));
    assert!(!f.is_stdin());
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
    for i in 5..63 {
        assert_eq!(table.open(PATH, 0), Ok(i));
    }
    assert_eq!(table.free_pair(), Err(-24));
    table.close(3).unwrap();
    pool.close(r);
    assert_eq!(table.free_pair(), Ok([3, 63]));
    assert_eq!(table.ends().count(), 1);
}

#[test]
fn duplicates_share_offsets_but_not_close_on_exec_flags() {
    let mut files = Files::new(Some(FILE));
    assert_eq!(files.open(PATH, 0x80000), Ok(3));
    assert_eq!(files.duplicate(3, None, false), Ok(4));
    assert_eq!(files.exec_mask(), 1 << 3);
    let mut child = files.clone();
    assert_eq!(child.granted().unwrap().name, FILE.name);
    assert_eq!(child.seek(4, 1, 0), Ok(1));
    assert_eq!(files.seek(3, 0, 1), Ok(1));
    assert_eq!(child.duplicate(4, Some(3), false), Ok(3));
    assert_eq!(child.exec_mask(), 0);
    assert_eq!(files.exec_mask(), 1 << 3);
    assert_eq!(files.duplicate(2, Some(1), true), Ok(1));
    assert_eq!(files.stdio(1), Some(2));
    assert_eq!(files.duplicate(1, Some(1), false), Ok(1));
    assert_eq!(files.exec_mask(), (1 << 3) | (1 << 1));
    assert_eq!(files.duplicate(15, Some(1), false), Err(EBADF));
    assert_eq!(files.stdio(1), Some(2));
}

#[test]
fn local_datagrams_preserve_boundaries_and_both_endpoint_references() {
    let mut files = Files::new(None);
    let mut pipes = pipe::Pipes::new();
    let (r, w) = pipes.pair(false).unwrap();
    let (rx, tx) = pipes.pair(false).unwrap();
    pipes.records(r);
    pipes.records(rx);
    files.socket(3, r, tx);
    files.socket(4, rx, w);
    assert_eq!(files.io_end(3, false), Some(r));
    assert_eq!(files.io_end(3, true), Some(tx));
    assert_eq!(files.ends().count(), 4);
    pipes.retain(w);
    pipes.close(w);
    assert_eq!(pipes.write(w, 4095, |_| panic!()), Err(-90));
    assert_eq!(pipes.write(w, 0, |_| panic!()), Ok(0));
    assert_eq!(pipes.read(r, 8, |_| panic!()), Ok(0));
    for size in [4080, 7] {
        assert_eq!(
            pipes.write(w, size, |b| {
                b.fill(size as u8);
                true
            }),
            Ok(size as i64)
        );
    }
    assert_eq!(pipes.read(r, 3, |_| false), Err(EFAULT));
    assert_eq!(pipes.read(r, 3, |b| b == [4080u16 as u8; 3]), Ok(3));
    assert_eq!(pipes.write(w, 4000, |_| true), Ok(4000));
    assert_eq!(pipes.read(r, 8, |b| b == [7; 7]), Ok(7));
    assert_eq!(pipes.read(r, 4096, |_| true), Ok(4000));
    assert_eq!(pipes.read(r, 1, |_| panic!()), Err(pipe::EAGAIN));
    pipes.close(w);
    assert_eq!(pipes.read(r, 1, |_| panic!()), Ok(0));
}
