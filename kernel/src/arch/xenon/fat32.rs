//! On-demand reads from a superfloppy or primary MBR FAT32 partition.
//! A volume and its FAT cache live for just one command.
#[path = "../../drivers/block/fat_names.rs"]
mod names;
use alloc::{collections::BTreeSet, string::String, vec::Vec};
use names::{short_name, word, LongName};

pub type Result<T> = core::result::Result<T, &'static str>;
pub type Sector = [u8; 512];

pub trait Media {
    fn sectors(&self) -> u32;
    fn read(&mut self, lba: u32, out: &mut Sector) -> Result<()>;
    fn write(&mut self, _lba: u32, _data: &Sector) -> Result<()> {
        Err("Read-only disk")
    }
    fn flush(&mut self) -> Result<()> {
        Err("Read-only disk")
    }
}

pub struct Entry {
    pub name: String,
    pub alias: Option<String>,
    pub directory: bool,
    pub size: u32,
    cluster: u32,
}

pub struct Volume<'a> {
    disk: &'a mut dyn Media,
    root: u32,
    table: u32,
    first: u32,
    limit: u32,
    span: u32,
    cache: Sector,
    cached: Option<u32>,
    budget: usize,
}

fn le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

const INVALID: &str = "Invalid FAT32 volume";
const CHAIN: &str = "Damaged FAT32 cluster chain";
const LIMIT: &str = "Folder or path exceeds the USB read limit";
pub const MAX_FILE: usize = 64 * 1024;

impl<'a> Volume<'a> {
    pub fn mount(disk: &'a mut dyn Media) -> Result<Self> {
        let mut b = [0; 512];
        let mut start = 0;
        let mut count = disk.sectors();
        if count == 0 {
            return Err(INVALID);
        }
        disk.read(0, &mut b)?;
        if b[510..] != [0x55, 0xaa] {
            return Err(INVALID);
        }
        if word(&b, 11) != 512
            || !b[13].is_power_of_two()
            || word(&b, 14) == 0
            || !matches!(b[16], 1 | 2)
        {
            let p = b[446..510]
                .chunks_exact(16)
                .find(|p| matches!(p[0], 0 | 0x80) && matches!(p[4], 0x0b | 0x0c))
                .ok_or("No primary FAT32 partition found")?;
            start = le(p, 8);
            count = le(p, 12);
            if start == 0
                || count == 0
                || start
                    .checked_add(count)
                    .is_none_or(|end| end > disk.sectors())
            {
                return Err(INVALID);
            }
            disk.read(start, &mut b)?;
        }
        let reserved = u32::from(word(&b, 14));
        let copies = u32::from(b[16]);
        let span = u32::from(b[13]);
        let sectors = le(&b, 32);
        let len = le(&b, 36);
        let flags = word(&b, 40);
        let active = if flags & 128 == 0 {
            0
        } else {
            u32::from(flags & 15)
        };
        if b[510..] != [0x55, 0xaa]
            || word(&b, 11) != 512
            || !span.is_power_of_two()
            || reserved == 0
            || !matches!(copies, 1 | 2)
            || active >= copies
            || word(&b, 17) != 0
            || word(&b, 19) != 0
            || word(&b, 22) != 0
            || word(&b, 42) != 0
            || sectors > count
        {
            return Err(INVALID);
        }
        let offset = len
            .checked_mul(copies)
            .and_then(|n| n.checked_add(reserved))
            .ok_or(INVALID)?;
        let clusters = sectors.checked_sub(offset).ok_or(INVALID)? / span;
        if !(65525..=0x0fff_ffee).contains(&clusters) || clusters + 2 > len.saturating_mul(128) {
            return Err(INVALID);
        }
        let root = le(&b, 44);
        if !(2..clusters + 2).contains(&root) {
            return Err(INVALID);
        }
        Ok(Self {
            disk,
            root,
            table: start + reserved + active * len,
            first: start + offset,
            limit: clusters + 2,
            span,
            cache: [0; 512],
            cached: None,
            budget: 512,
        })
    }

    fn sector(&mut self, lba: u32) -> Result<Sector> {
        self.budget = self.budget.checked_sub(1).ok_or(LIMIT)?;
        let mut data = [0; 512];
        self.disk.read(lba, &mut data)?;
        Ok(data)
    }

    // Validate the allocation even for the last cluster. Never expose bytes
    // from a free cluster or follow a corrupt chain outside the partition.
    fn walk(
        &mut self,
        mut cluster: u32,
        mut visit: impl FnMut(&Sector) -> Result<bool>,
    ) -> Result<()> {
        let mut seen = BTreeSet::new();
        loop {
            if !(2..self.limit).contains(&cluster) || !seen.insert(cluster) {
                return Err(CHAIN);
            }
            let page = self.table + cluster / 128;
            if self.cached != Some(page) {
                self.cache = self.sector(page)?;
                self.cached = Some(page);
            }
            let next = le(&self.cache, (cluster % 128) as usize * 4) & 0x0fff_ffff;
            let end = next >= 0x0fff_fff8;
            if !end && (!(2..self.limit).contains(&next) || seen.contains(&next)) {
                return Err(CHAIN);
            }
            let base = self.first + (cluster - 2) * self.span;
            for i in 0..self.span {
                if visit(&self.sector(base + i)?)? {
                    return Ok(());
                }
            }
            if end {
                return Ok(());
            }
            cluster = next;
        }
    }

    fn entries(&mut self, cluster: u32) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let mut long = LongName::<20>::default();
        self.walk(cluster, |sector| {
            for item in sector.chunks_exact(32) {
                if item[0] == 0 {
                    return Ok(true);
                }
                if item[11] == 0x0f {
                    long.part(item);
                    continue;
                }
                let prefix = core::mem::take(&mut long);
                if matches!(item[0], 0xe5 | b'.') || item[11] & 8 != 0 {
                    continue;
                }
                let alias = short_name(item);
                let Some(name) = prefix.finish(item).or_else(|| alias.clone()) else {
                    continue;
                };
                entries.push(Entry {
                    name,
                    alias,
                    directory: item[11] & 0x10 != 0,
                    size: le(item, 28),
                    cluster: u32::from(word(item, 20) & 0x0fff) << 16 | u32::from(word(item, 26)),
                });
            }
            Ok(false)
        })?;
        Ok(entries)
    }

    fn lookup(&mut self, path: &str) -> Result<Entry> {
        let mut entry = Entry {
            name: "/".into(),
            alias: None,
            directory: true,
            size: 0,
            cluster: self.root,
        };
        for part in path.split('/').filter(|s| !s.is_empty()) {
            if !entry.directory {
                return Err("Not a folder");
            }
            let mut matches = self.entries(entry.cluster)?.into_iter().filter(|e| {
                e.name.eq_ignore_ascii_case(part)
                    || e.alias
                        .as_ref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(part))
            });
            entry = matches.next().ok_or("File or folder not found")?;
            if matches.next().is_some() {
                return Err("Ambiguous FAT32 name");
            }
        }
        Ok(entry)
    }

    pub fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let entry = self.lookup(path)?;
        if !entry.directory {
            return Err("Not a folder");
        }
        self.entries(entry.cluster)
    }

    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let entry = self.lookup(path)?;
        if entry.directory {
            return Err("That is a folder");
        }
        let len = entry.size as usize;
        if len > MAX_FILE {
            return Err("File exceeds the 64 KiB read limit");
        }
        let mut out = Vec::with_capacity(len);
        if len > 0 {
            self.walk(entry.cluster, |sector| {
                out.extend_from_slice(&sector[..(len - out.len()).min(512)]);
                Ok(out.len() == len)
            })?;
            if out.len() != len {
                return Err("File ends before its recorded size");
            }
        }
        Ok(out)
    }
}

#[path = "fat32/write.rs"]
pub mod write;
