//! Partition spans for read-only imports. Never dispatch a read outside a
//! validated span. A protective MBR must lead to a valid primary GPT.
use super::{Disk, Request};
use alloc::{vec, vec::Vec};

pub(super) type Span = (u64, u64); // starting sector, sector count

fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64le(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

pub(super) fn candidates(disk: &mut Disk) -> Option<Vec<Span>> {
    let mut first = [0; 512];
    if disk.sectors == 0 || !disk.io(0, Request::Read(&mut first)) || first[510..] != [0x55, 0xaa] {
        return None;
    }
    if &first[71..82] == b"KUIIMPORT  " && first[11..13] == [0, 2] {
        return Some(vec![(0, disk.sectors)]);
    }
    let mut spans = Vec::new();
    for entry in first[446..510].chunks_exact(16) {
        match entry[4] {
            0xee => return gpt(disk),
            0x0b | 0x0c | 0x1b | 0x1c => (),
            _ => continue,
        }
        let start = u64::from(u32le(entry, 8));
        let count = u64::from(u32le(entry, 12));
        if start == 0 || count == 0 || start + count > disk.sectors {
            return None;
        }
        spans.push((start, count));
    }
    Some(spans)
}

fn gpt(disk: &mut Disk) -> Option<Vec<Span>> {
    let mut header = [0; 512];
    if disk.sectors < 3
        || !disk.io(1, Request::Read(&mut header))
        || &header[..8] != b"EFI PART"
        || u64le(&header, 24) != 1
        || u64le(&header, 32) != disk.sectors - 1
    {
        return None;
    }
    let len = u32le(&header, 12) as usize;
    let crc = u32le(&header, 16);
    header[16..20].fill(0);
    if !(92..=512).contains(&len) || crate::home::crc(&header[..len], &[]) != crc {
        return None;
    }
    let low = u64le(&header, 40);
    let high = u64le(&header, 48);
    let table = u64le(&header, 72);
    let count = u32le(&header, 80) as usize;
    // Bound boot-time allocation and work even on malformed images.
    if u32le(&header, 84) != 128
        || !(1..=256).contains(&count)
        || low > high
        || high >= disk.sectors - 1
        || table < 2
        || table.checked_add(count.div_ceil(4) as u64)? > low
    {
        return None;
    }
    let mut bytes = vec![0; count.div_ceil(4) * 512];
    for (i, b) in bytes.chunks_exact_mut(512).enumerate() {
        if !disk.io(table + i as u64, Request::Read(b)) {
            return None;
        }
    }
    bytes.truncate(count * 128);
    if crate::home::crc(&bytes, &[]) != u32le(&header, 88) {
        return None;
    }
    let mut spans = Vec::new();
    for slot in bytes.chunks_exact(128) {
        if slot[..16] == [0; 16] {
            continue;
        }
        let start = u64le(slot, 32);
        let end = u64le(slot, 40);
        if start < low || end > high || end < start {
            return None;
        }
        spans.push((start, end - start + 1));
    }
    Some(spans)
}
