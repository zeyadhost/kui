//! Partition spans for read-only imports and removable lab media. Never dispatch a read outside a
//! validated span. A protective MBR must lead to a valid primary GPT.
use super::{Disk, Request};
use alloc::{vec, vec::Vec};

pub(super) type Span = (u64, u64); // starting sector, sector count

pub(super) fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
pub(super) fn u64le(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

pub(super) fn candidates(disk: &mut Disk) -> Option<Vec<Span>> {
    spans(disk, Purpose::Import)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Purpose {
    Import,
    #[cfg(feature = "wifi-probe")]
    Log,
    Inventory,
}

pub(super) fn spans(disk: &mut Disk, purpose: Purpose) -> Option<Vec<Span>> {
    let mut first = [0; 512];
    if disk.sectors == 0 || !disk.io(0, Request::Read(&mut first)) {
        return None;
    }
    parse(disk, purpose, &first, None)
}

// Report the exact sectors used for selection before any write. A later
// transport failure can make even a valid MBR impossible to read again.
#[cfg(feature = "wifi-probe")]
pub(super) fn lab_spans(disk: &mut Disk, report: &mut dyn FnMut(&str)) -> Option<Vec<Span>> {
    use alloc::format;
    let mut first = [0; 512];
    let mut second = [0; 512];
    if disk.sectors == 0 || !disk.io(0, Request::Read(&mut first)) {
        report("LBA 0 unreadable, signature and entries unavailable, LBA 1 not attempted");
        return None;
    }
    report(&format!(
        "LBA 0 signature[510..512]={:02x} {:02x} 0x55AA={}",
        first[510],
        first[511],
        first[510..] == [0x55, 0xaa]
    ));
    for (i, e) in first[446..510].chunks_exact(16).enumerate() {
        report(&format!(
            "MBR #{} boot=0x{:02x} type=0x{:02x} start={} sectors={}",
            i + 1,
            e[0],
            e[4],
            u32le(e, 8),
            u32le(e, 12)
        ));
    }
    if disk.sectors < 2 || !disk.io(1, Request::Read(&mut second)) {
        report("LBA 1 unreadable, EFI PART unknown");
        return None;
    }
    report(&format!("LBA 1 EFI PART={}", &second[..8] == b"EFI PART"));
    let found = parse(disk, Purpose::Log, &first, Some(&second));
    match &found {
        None if disk.failed => report("partition table I/O failed"),
        None => report("partition table invalid"),
        Some(v) if v.is_empty() => report("no eligible partition spans"),
        _ => {}
    }
    found
}

fn parse(
    disk: &mut Disk,
    purpose: Purpose,
    first: &[u8; 512],
    second: Option<&[u8; 512]>,
) -> Option<Vec<Span>> {
    let lab = purpose != Purpose::Import;
    let inventory = purpose == Purpose::Inventory;
    if first[510..] != [0x55, 0xaa] {
        return None;
    }
    if inventory && &first[3..11] == b"EXFAT   " {
        return Some(vec![(0, disk.sectors)]);
    }
    if first[11..13] == [0, 2]
        && (if lab {
            // A partitionless FAT32 stick has a BPB instead of an MBR.
            matches!(first[0], 0xeb | 0xe9)
                && first[16] != 0
                && first[17..19] == [0, 0]
                && first[22..24] == [0, 0]
                && u32le(first, 36) != 0
        } else {
            &first[71..82] == b"KUIIMPORT  "
        })
    {
        return Some(vec![(0, disk.sectors)]);
    }
    let entries = first[446..510].chunks_exact(16).filter(|e| e[4] != 0);
    if entries.clone().any(|e| e[4] == 0xee) {
        if lab && entries.count() != 1 {
            return None;
        } // hybrid partition table
        return gpt(disk, lab, inventory, second);
    }
    let mut spans = Vec::new();
    let mut all = Vec::new();
    for entry in entries {
        let eligible = matches!(entry[4], 0x0b | 0x0c) || (!lab && matches!(entry[4], 0x1b | 0x1c));
        if !eligible && !lab {
            continue;
        }
        let start = u64::from(u32le(entry, 8));
        let count = u64::from(u32le(entry, 12));
        if start == 0 || count == 0 || start + count > disk.sectors {
            return None;
        }
        all.push((start, count));
        if eligible || inventory {
            spans.push((start, count));
        }
    }
    if lab {
        disjoint(&mut all)?;
    }
    Some(spans)
}

pub(super) fn disjoint(spans: &mut [Span]) -> Option<()> {
    spans.sort_unstable();
    spans
        .windows(2)
        .all(|w| w[0].0 + w[0].1 <= w[1].0)
        .then_some(())
}

fn gpt(
    disk: &mut Disk,
    lab: bool,
    inventory: bool,
    second: Option<&[u8; 512]>,
) -> Option<Vec<Span>> {
    let mut header = second.copied().unwrap_or([0; 512]);
    if disk.sectors < 3
        || (second.is_none() && !disk.io(1, Request::Read(&mut header)))
        || &header[..8] != b"EFI PART"
        || u64le(&header, 24) != 1
        // A lab image may occupy only the prefix of a larger USB stick.
        || u64le(&header, 32) >= disk.sectors
        || (!lab && u64le(&header, 32) != disk.sectors - 1)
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
        || high >= u64le(&header, 32)
        || (lab && high.checked_add(count.div_ceil(4) as u64)? >= u64le(&header, 32))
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
    let mut all = Vec::new();
    for slot in bytes.chunks_exact(128) {
        if slot[..16] == [0; 16] {
            continue;
        }
        let start = u64le(slot, 32);
        let end = u64le(slot, 40);
        if start < low || end > high || end < start {
            return None;
        }
        all.push((start, end - start + 1));
        // FAT32 has no exclusive GPT type. Permit Basic Data and the
        // removable ESP made by make-lab-usb.py, then check the FAT root.
        const BASIC: u128 = 0xc79926b7b668c087_4433b9e5ebd0a0a2;
        const ESP: u128 = 0x3bc93ec9a0004bba_11d2f81fc12a7328;
        let guid = u128::from_le_bytes(slot[..16].try_into().unwrap());
        if lab && !inventory && !matches!(guid, BASIC | ESP) {
            continue;
        }
        // Do not write GPT read-only, hidden or platform-reserved volumes.
        if !lab || inventory || u64le(slot, 48) & ((1 << 60) | (1 << 62) | 1) == 0 {
            spans.push((start, end - start + 1));
        }
    }
    if lab {
        disjoint(&mut all)?;
    }
    Some(spans)
}
