//! A writable home needs both GPT copies to agree. Never recover, relocate or
//! repair a table here. Compare the entire validated layout before each batch.
use super::super::partition::{disjoint, u32le, u64le};
use super::{Controller, Request, MARKER, MIN_SECTORS, PAGE, SECTOR};
use crate::home::crc;
use alloc::{boxed::Box, vec, vec::Vec};

type Sector = [u8; SECTOR];
const INVALID: &str = "invalid NVMe home layout";
pub(super) const MULTIPLE: &str = "multiple tagged NVMe homes";
const IO: &str = "NVMe home read failed";

pub(super) struct Binding {
    pub start: u64,
    pub sectors: u64,
    marker: Box<Sector>,
    gpt: Option<Box<Gpt>>,
}

struct Gpt {
    mbr: Sector,
    primary: Sector,
    backup: Sector,
    entries: Vec<u8>, // complete sectors, including trailing padding
    scratch: Vec<u8>,
}

fn used(entries: &[u8]) -> impl Iterator<Item = &[u8]> {
    entries.chunks_exact(128).filter(|e| e[..16] != [0; 16])
}

impl Binding {
    // No heap allocation, sorting or CRC work on the syscall stack. Require
    // byte equality with the validated copies, then check the original marker
    // and reject a new tag on any other partition. Never follow a changed LBA.
    pub(super) fn valid(&mut self, c: &mut Controller, size: u64) -> bool {
        let mut sector = [0; SECTOR];
        if let Some(gpt) = &mut self.gpt {
            for (lba, expected) in [(0, &gpt.mbr), (1, &gpt.primary), (size - 1, &gpt.backup)] {
                if !c.submit(lba, Request::Read(&mut sector)) || &sector != expected {
                    return false;
                }
            }
            for h in [&gpt.primary, &gpt.backup] {
                let start = u64le(h, 72);
                for (i, expected) in gpt.entries.chunks(PAGE).enumerate() {
                    let buf = &mut gpt.scratch[..expected.len()];
                    if !c.submit(start + (i * PAGE / SECTOR) as u64, Request::Read(buf))
                        || buf != expected
                    {
                        return false;
                    }
                }
            }
            for e in used(&gpt.entries[..u32le(&gpt.primary, 80) as usize * 128]) {
                let lba = u64le(e, 32);
                if lba != self.start
                    && (!c.submit(lba, Request::Read(&mut sector)) || sector.starts_with(MARKER))
                {
                    return false;
                }
            }
        } else {
            for lba in [1, size - 1] {
                if !c.submit(lba, Request::Read(&mut sector)) || &sector[..8] == b"EFI PART" {
                    return false;
                }
            }
        }
        c.submit(self.start, Request::Read(&mut sector)) && sector == *self.marker
    }
}

fn header(h: &mut Sector, here: u64, other: u64) -> bool {
    let expected = u32le(h, 16);
    h[16..20].fill(0);
    let valid = &h[..8] == b"EFI PART"
        && u32le(h, 8) == 0x10000
        && u32le(h, 12) == 92
        && crc(&h[..92], &[]) == expected
        && u32le(h, 20) == 0
        && u64le(h, 24) == here
        && u64le(h, 32) == other
        && h[56..72] != [0; 16]
        && u32le(h, 84) == 128
        && h[92..].iter().all(|&b| b == 0);
    h[16..20].copy_from_slice(&expected.to_le_bytes());
    valid
}

pub(super) fn discover(c: &mut Controller, size: u64) -> Result<Option<Binding>, &'static str> {
    if size < MIN_SECTORS {
        return Ok(None);
    }
    // Only the raw namespace reader can access table sectors. No writes pass
    // through this interface. Bound every transfer to the single DMA page.
    let mut read = |start: u64, buf: &mut [u8]| {
        if start >= size || (buf.len() / SECTOR) as u64 > size - start {
            return Err(INVALID);
        }
        for (i, chunk) in buf.chunks_mut(PAGE).enumerate() {
            if !c.submit(start + (i * PAGE / SECTOR) as u64, Request::Read(chunk)) {
                return Err(IO);
            }
        }
        Ok(())
    };
    let mut mbr = [0; SECTOR];
    read(0, &mut mbr)?;
    let protective = mbr[446..510].chunks_exact(16).any(|slot| slot[4] == 0xee);
    let last = size - 1;
    if !protective {
        // Copying a raw image over the beginning of a GPT disk can leave
        // only the backup header. Never bind that disk as a whole home.
        let mut sector = [0; SECTOR];
        for lba in [1, last] {
            read(lba, &mut sector)?;
            if &sector[..8] == b"EFI PART" {
                return Err(INVALID);
            }
        }
        return Ok(mbr.starts_with(MARKER).then(|| Binding {
            start: 0,
            sectors: size,
            marker: Box::new(mbr),
            gpt: None,
        }));
    }
    if mbr.starts_with(MARKER) {
        return Err(INVALID);
    }
    if mbr[510..] != [0x55, 0xaa]
        || mbr[446] != 0
        || mbr[450] != 0xee
        || u32le(&mbr, 454) != 1
        || u32le(&mbr, 458) != last.min(u32::MAX as u64) as u32
        || mbr[462..510] != [0; 48]
    {
        return Err(INVALID);
    }
    let mut a = [0; SECTOR];
    let mut b = [0; SECTOR];
    read(1, &mut a)?;
    read(last, &mut b)?;
    if !header(&mut a, 1, last)
        || !header(&mut b, last, 1)
        || a[40..72] != b[40..72]
        || a[80..92] != b[80..92]
    {
        return Err(INVALID);
    }
    let low = u64le(&a, 40);
    let high = u64le(&a, 48);
    let primary = u64le(&a, 72);
    let backup = u64le(&b, 72);
    let count = u32le(&a, 80) as usize;
    // As in the USB parser, cap the table at 256 entries. GPT reserves
    // at least 16 KiB for each array even when fewer slots are described.
    let blocks = count.div_ceil(4) as u64;
    if !(1..=256).contains(&count)
        || low > high
        || low < 34
        || high >= last - 32
        || primary < 2
        || primary.checked_add(blocks).is_none_or(|end| end > low)
        || backup <= high
        || backup > last - blocks
    {
        return Err(INVALID);
    }
    let mut entries = vec![0; blocks as usize * SECTOR];
    let mut mirror = vec![0; entries.len()];
    read(primary, &mut entries)?;
    read(backup, &mut mirror)?;
    let len = count * 128;
    if entries != mirror || crc(&entries[..len], &[]) != u32le(&a, 88) {
        return Err(INVALID);
    }
    let mut spans = Vec::new();
    let mut ids = Vec::new();
    for slot in used(&entries[..len]) {
        let start = u64le(slot, 32);
        let end = u64le(slot, 40);
        let id = &slot[16..32];
        if start < low || end > high || end < start || id == [0; 16] || ids.contains(&id) {
            return Err(INVALID);
        }
        ids.push(id);
        spans.push((start, end - start + 1));
    }
    disjoint(&mut spans).ok_or(INVALID)?;

    let mut found = None;
    for slot in used(&entries[..len]) {
        let start = u64le(slot, 32);
        let sectors = u64le(slot, 40) - start + 1;
        let mut tag = [0; SECTOR];
        read(start, &mut tag)?;
        if !tag.starts_with(MARKER) {
            continue;
        }
        // A tagged ESP or a protected partition is an error, never a target.
        const ESP: u128 = 0x3bc93ec9a0004bba_11d2f81fc12a7328;
        if sectors < MIN_SECTORS
            || slot[..16] == ESP.to_le_bytes()
            || u64le(slot, 48) & (1 | (1 << 60) | (1 << 62)) != 0
        {
            return Err(INVALID);
        }
        if found.is_some() {
            return Err(MULTIPLE);
        }
        found = Some((start, sectors, Box::new(tag)));
    }
    Ok(found.map(|(start, sectors, marker)| Binding {
        start,
        sectors,
        marker,
        gpt: Some(Box::new(Gpt {
            mbr,
            primary: a,
            backup: b,
            entries,
            scratch: vec![0; PAGE],
        })),
    }))
}
