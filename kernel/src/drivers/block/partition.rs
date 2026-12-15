//! Partition spans for read-only imports and removable lab media. Never dispatch a read outside a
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
    let lab = purpose != Purpose::Import;
    let inventory = purpose == Purpose::Inventory;
    let mut first = [0; 512];
    if disk.sectors == 0 || !disk.io(0, Request::Read(&mut first)) || first[510..] != [0x55, 0xaa] {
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
                && u32le(&first, 36) != 0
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
        return gpt(disk, lab, inventory);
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

fn disjoint(spans: &mut [Span]) -> Option<()> {
    spans.sort_unstable();
    spans
        .windows(2)
        .all(|w| w[0].0 + w[0].1 <= w[1].0)
        .then_some(())
}

fn gpt(disk: &mut Disk, lab: bool, inventory: bool) -> Option<Vec<Span>> {
    let mut header = [0; 512];
    if disk.sectors < 3
        || !disk.io(1, Request::Read(&mut header))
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
