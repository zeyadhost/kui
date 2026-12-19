extern crate alloc;

#[path = "../kernel/src/bin_volume.rs"]
mod bin_volume;

use bin_volume::MAX_EXECUTABLE_BYTES;

fn octal(field: &mut [u8], value: usize) {
    let text = format!("{:01$o}\0", value, field.len() - 1);
    field.copy_from_slice(text.as_bytes());
}

fn entry(name: &str, data: &[u8], kind: u8, link: &str) -> Vec<u8> {
    let mut header = [0; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    octal(&mut header[100..108], 0o555);
    octal(&mut header[124..136], data.len());
    header[148..156].fill(b' ');
    header[156] = kind;
    header[157..157 + link.len()].copy_from_slice(link.as_bytes());
    header[257..263].copy_from_slice(b"ustar\0");
    let sum = header[..148]
        .iter()
        .chain(&header[156..])
        .map(|&v| v as usize)
        .sum::<usize>()
        + 8 * 32;
    header[148..156].copy_from_slice(format!("{:06o}\0 ", sum).as_bytes());
    let mut out = header.to_vec();
    out.extend_from_slice(data);
    out.resize(512 + data.len().next_multiple_of(512), 0);
    out
}

fn tar(entries: Vec<Vec<u8>>) -> &'static [u8] {
    let mut bytes = entries.concat();
    bytes.resize(bytes.len() + 1024, 0);
    Box::leak(bytes.into_boxed_slice())
}

fn elf(size: usize) -> Vec<u8> {
    let mut data = vec![0; size];
    data[..6].copy_from_slice(b"\x7fELF\x02\x01");
    data
}

#[test]
fn accepts_the_static_python_size_ceiling() {
    let archive = tar(vec![entry("python3", &elf(MAX_EXECUTABLE_BYTES), b'0', "")]);
    let files = bin_volume::mount(archive).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].1.len(), MAX_EXECUTABLE_BYTES);
}

#[test]
fn rejects_oversized_and_non_elf_regular_entries() {
    for (name, data) in [
        ("oversized", elf(MAX_EXECUTABLE_BYTES + 1)),
        ("not-elf", vec![0; 64]),
    ] {
        let archive = tar(vec![entry(name, &data, b'0', "")]);
        assert!(bin_volume::mount(archive).is_none(), "{}", name);
    }
}

#[test]
fn hard_links_share_the_earlier_executable_bytes() {
    let archive = tar(vec![
        entry("busybox", &elf(4096), b'0', ""),
        entry("sh", &[], b'1', "busybox"),
    ]);
    let files = bin_volume::mount(archive).unwrap();
    assert_eq!(files.len(), 2);
    assert!(std::ptr::eq(files[0].1.as_ptr(), files[1].1.as_ptr()));
}
