//! Read-only FAT32 imports. Only volumes marked KUIIMPORT and
//! advertised read-only by the transport qualify. Never issue writes here.
use super::*;
use alloc::{format, string::String, vec::Vec};

type Entries = Vec<(String, Option<Vec<u8>>)>;
static IMPORTS: Mutex<Entries> = Mutex::new(Vec::new());
pub(super) fn stage(disk: &mut Disk) {
    if !IMPORTS.lock().is_empty() {
        return;
    }
    for (start, count) in partition::candidates(disk).unwrap_or_default() {
        let Some(mut volume) = Volume::open(disk, start, count) else {
            continue;
        };
        let Some(entries) = volume.walk() else { return };
        crate::serial_println!("[fat32] /media entries={}", entries.len());
        *IMPORTS.lock() = entries;
        return;
    }
}
pub fn imports() -> Entries {
    core::mem::take(&mut *IMPORTS.lock())
}
#[path = "../../storage/fat32.rs"]
mod storage;
use storage::{Directory, ReadSector, Reader, Sector};

// Imports have no write or flush capability, including on GPT partitions
// beyond the 32-bit LBA range of a USB mass-storage command.
impl ReadSector for Disk {
    fn read_sector(&mut self, lba: u64, out: &mut Sector) -> storage::Result<()> {
        self.io(lba, Request::Read(out))
            .then_some(())
            .ok_or("FAT32 read failed")
    }
}

struct Volume<'a> {
    reader: Reader<'a, Disk>,
}

impl<'a> Volume<'a> {
    fn open(disk: &'a mut Disk, start: u64, count: u64) -> Option<Self> {
        let mut boot = [0; 512];
        disk.read_sector(start, &mut boot).ok()?;
        if &boot[71..82] != b"KUIIMPORT  " {
            return None;
        }
        Some(Self {
            reader: Reader::open(disk, start, count, &boot, 24576).ok()?,
        })
    }

    fn walk(&mut self) -> Option<Entries> {
        let mut pending = alloc::vec![(String::from("/media"), self.reader.root)];
        let mut seen = alloc::vec![self.reader.root];
        let mut entries = Vec::new();
        let mut left = 4usize * 1024 * 1024;
        while let Some((base, cluster)) = pending.pop() {
            let policy = Directory {
                max_sectors: 32768 / 512,
                max_name_bytes: 64,
                strict: true,
            };
            for item in self.reader.entries::<5>(cluster, policy).ok()? {
                let path = format!("{base}/{}", item.name);
                if path.len() > 255
                    || entries.len() >= 64
                    || entries.iter().any(|(p, _)| p == &path)
                {
                    return None;
                }
                let c = item.cluster;
                let data = if item.directory {
                    if seen.contains(&c) {
                        return None;
                    }
                    seen.push(c);
                    pending.push((path.clone(), c));
                    None
                } else {
                    let n = item.size as usize;
                    if n > 1024 * 1024 {
                        return None;
                    }
                    left = left.checked_sub(n)?;
                    Some(self.reader.read(c, n).ok()?)
                };
                entries.push((path, data));
            }
        }
        Some(entries)
    }
}
