//! Exercise the same loader used by the Xenon kernel without a cross compiler.
extern crate alloc;
#[path = "../../kernel/src/arch/xenon/user/image.rs"]
mod image;
use image::{Image, BASE, EXEC, PAGE, SP};

fn put(b: &mut [u8], at: usize, v: usize) {
    b[at..at + 8].copy_from_slice(&v.to_be_bytes());
}

fn executable() -> Vec<u8> {
    let mut b = vec![0; 176 + 8];
    b[..7].copy_from_slice(b"\x7fELF\x02\x02\x01");
    b[16..24].copy_from_slice(&[0, 2, 0, 21, 0, 0, 0, 1]);
    put(&mut b, 24, BASE);
    put(&mut b, 32, 64);
    b[48..58].copy_from_slice(&[0, 0, 0, 2, 0, 64, 0, 56, 0, 2]);
    for (at, mode, addr, offset) in [(64, 5, BASE, 176), (120, 6, BASE + PAGE, 180)] {
        b[at + 3] = 1;
        b[at + 7] = mode;
        put(&mut b, at + 8, offset);
        put(&mut b, at + 16, addr);
        put(&mut b, at + 32, 4);
        put(&mut b, at + 40, PAGE);
        put(&mut b, at + 48, 4);
    }
    b[176..].copy_from_slice(b"codedata");
    b
}

#[test]
fn private_zero_fill_permissions_and_guard() {
    let mut a = Image::load(&executable()).unwrap();
    let mut b = Image::load(&executable()).unwrap();
    assert_eq!(a.entry, BASE);
    assert_eq!(a.flags[0] & EXEC, EXEC);
    assert_eq!(a.memory().as_ptr() as usize % PAGE, 0);
    assert_eq!(a.buffer(BASE, 4, false).unwrap(), b"code");
    assert_eq!(a.buffer(BASE + PAGE, 6, false).unwrap(), b"data\0\0");
    a.buffer(BASE + PAGE, 4, true).unwrap().fill(1);
    assert_eq!(b.buffer(BASE + PAGE, 4, false).unwrap(), b"data");
    assert!(a.buffer(SP, 64, true).unwrap().iter().all(|&b| b == 0));
    for (p, n, write) in [
        (BASE, 1, true),
        (BASE + PAGE - 1, 2, true),
        (BASE - 1, 1, false),
        (BASE + 2 * PAGE - 1, 2, false),
        (SP + 64 - 16 * PAGE - 1, 2, true),
        (SP, 65, false),
        (usize::MAX, 100, true),
        (BASE + PAGE, usize::MAX, false),
    ] {
        assert_eq!(a.buffer(p, n, write), Err(-14));
    }
}

#[test]
fn rejects_malformed_or_unsafe_images() {
    let elf = executable();
    for n in 0..elf.len() {
        assert!(Image::load(&elf[..n]).is_err());
    }
    for (at, v) in [
        (4, 1),
        (5, 1),
        (6, 0),
        (17, 3),
        (19, 20),
        (51, 1),
        (53, 32),
        (55, 64),
        (57, 17),
        (67, 2),
        (67, 3),
        (71, 7),
        (127, 7),
        (127, 1),
    ] {
        let mut b = elf.clone();
        b[at] = v;
        assert!(Image::load(&b).is_err(), "offset {at}");
    }
    for (at, v) in [
        (24, BASE + 1),
        (24, BASE + 4),
        (24, BASE + PAGE),
        (32, usize::MAX),
        (72, usize::MAX),
        (80, BASE - 4),
        (96, PAGE + 1),
        (104, usize::MAX),
        (112, 3),
        (136, BASE),
        (136, BASE + PAGE - 4),
        (136, SP + 64 - 17 * PAGE),
        (136, usize::MAX),
        (168, 4096),
    ] {
        let mut b = elf.clone();
        put(&mut b, at, v);
        assert!(Image::load(&b).is_err(), "offset {at}, value {v}");
    }
}

#[test]
fn syscall_strings_check_each_page_and_stop_before_the_guard() {
    let mut image = Image::load(&executable()).unwrap();
    let end = BASE + 2 * PAGE;
    image
        .buffer(end - 4, 4, true)
        .unwrap()
        .copy_from_slice(b"ok!\0");
    assert_eq!(image.c_string(end - 4, 3), Ok("ok!"));
    assert_eq!(image.c_string(end - 4, 2), Err(-36));
    image.buffer(end - 1, 1, true).unwrap()[0] = 1;
    assert_eq!(image.c_string(end - 4, 10), Err(-14));
    assert_eq!(image.c_string(usize::MAX, 10), Err(-14));
    assert_eq!(image.c_string(BASE - 1, 10), Err(-14));
}
