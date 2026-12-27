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
#[path = "fat_names.rs"]
mod names;
use names::{short_name, word, LongName};

fn dword(b: &[u8], n: usize) -> u32 {
    u32::from_le_bytes(b[n..n + 4].try_into().unwrap())
}
struct Volume<'a> {
    disk: &'a mut Disk,
    root: u32,
    fat: u64,
    first: u64,
    clusters: u64,
    size: u64,
    budget: usize,
}
impl<'a> Volume<'a> {
    fn open(disk: &'a mut Disk, start: u64, count: u64) -> Option<Self> {
        let mut b = [0; 512];
        if !disk.io(start, Request::Read(&mut b))
            || &b[71..82] != b"KUIIMPORT  "
            || b[510..] != [0x55, 0xaa]
            || word(&b, 11) != 512
            || !b[13].is_power_of_two()
            || !matches!(b[16], 1 | 2)
            || word(&b, 17) != 0
            || word(&b, 22) != 0
        {
            return None;
        }
        let size = u64::from(b[13]);
        let sectors = u64::from(dword(&b, 32));
        let fat = u64::from(word(&b, 14));
        let len = u64::from(dword(&b, 36));
        let first = fat + len * u64::from(b[16]);
        let clusters = sectors.checked_sub(first)? / size;
        if sectors > count || fat == 0 || clusters < 65525 || clusters + 2 > len * 128 {
            return None;
        }
        Some(Self {
            disk,
            root: dword(&b, 44),
            fat: start + fat,
            first: start + first,
            clusters,
            size,
            budget: 24576,
        })
    }
    fn sector(&mut self, n: u64) -> Option<[u8; 512]> {
        self.budget = self.budget.checked_sub(1)?;
        let mut b = [0; 512];
        self.disk.io(n, Request::Read(&mut b)).then_some(b)
    }
    fn read(&mut self, mut cluster: u32, length: Option<usize>) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        if let Some(n) = length {
            data.try_reserve_exact(n).ok()?;
        }
        if length == Some(0) {
            return Some(data);
        }
        loop {
            let n = u64::from(cluster);
            if n < 2 || n >= self.clusters + 2 {
                return None;
            }
            for i in 0..self.size {
                let b = self.sector(self.first + (n - 2) * self.size + i)?;
                if let Some(len) = length {
                    data.extend_from_slice(&b[..(len - data.len()).min(512)]);
                    if data.len() == len {
                        return Some(data);
                    }
                } else {
                    if data.len() >= 32768 {
                        return None;
                    }
                    data.extend_from_slice(&b);
                    if b.chunks_exact(32).any(|e| e[0] == 0) {
                        return Some(data);
                    }
                }
            }
            let table = self.sector(self.fat + n / 128)?;
            cluster = dword(&table, (n as usize % 128) * 4) & 0x0fff_ffff;
            if cluster >= 0x0fff_fff8 {
                return length.is_none().then_some(data);
            }
        }
    }
    fn walk(&mut self) -> Option<Entries> {
        let mut pending = alloc::vec![(String::from("/media"), self.root)];
        let mut seen = alloc::vec![self.root];
        let mut entries = Vec::new();
        let mut left = 4usize * 1024 * 1024;
        while let Some((base, cluster)) = pending.pop() {
            let mut long = LongName::<5>::default();
            for item in self.read(cluster, None)?.chunks_exact(32) {
                if item[0] == 0 {
                    break;
                }
                if item[11] == 0x0f {
                    long.part(item);
                    continue;
                }
                let prefix = core::mem::take(&mut long);
                if matches!(item[0], 0xe5 | b'.') || item[11] & 8 != 0 {
                    continue;
                }
                let name = prefix.finish(item).filter(|s| s.len() <= 64).or_else(|| short_name(item))?;
                let path = format!("{base}/{name}");
                if path.len() > 255
                    || entries.len() >= 64
                    || entries.iter().any(|(p, _)| p == &path)
                {
                    return None;
                }
                let c = (u32::from(word(item, 20)) << 16) | u32::from(word(item, 26));
                let data = if item[11] & 16 != 0 {
                    if seen.contains(&c) {
                        return None;
                    }
                    seen.push(c);
                    pending.push((path.clone(), c));
                    None
                } else {
                    let n = dword(item, 28) as usize;
                    if n > 1024 * 1024 {
                        return None;
                    }
                    left = left.checked_sub(n)?;
                    Some(self.read(c, Some(n))?)
                };
                entries.push((path, data));
            }
        }
        Some(entries)
    }
}
