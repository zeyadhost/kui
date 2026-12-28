//! FAT32 reads shared by the x86 import service and the Xenon USB browser.
//! Device selection and write authority stay outside this module. Only the
//! adapter knows whether the starting LBA came from MBR, GPT or a bare disk.
#[path = "fat_names.rs"]
pub(super) mod names;
use alloc::{collections::BTreeSet, string::String, vec::Vec};
use names::{short_name, word, LongName};

pub type Result<T> = core::result::Result<T, &'static str>;
pub type Sector = [u8; 512];

pub trait ReadSector {
    fn read_sector(&mut self, lba: u64, out: &mut Sector) -> Result<()>;
}

pub struct Entry {
    pub name: String,
    pub alias: Option<String>,
    pub directory: bool,
    pub size: u32,
    pub cluster: u32,
}

pub struct Reader<'a, D: ReadSector + ?Sized> {
    disk: &'a mut D,
    pub root: u32,
    table: u64,
    first: u64,
    limit: u32,
    span: u32,
    cache: Sector,
    cached: Option<u64>,
    budget: usize,
}

pub(super) fn le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

pub(super) const INVALID: &str = "Invalid FAT32 volume";
const CHAIN: &str = "Damaged FAT32 cluster chain";
const LIMIT: &str = "Folder or path exceeds the USB read limit";

/// A staged import must reject the whole snapshot on invalid names or
/// oversized directories. Interactive listing can skip unaddressable rows.
pub struct Directory {
    pub max_sectors: usize,
    pub max_name_bytes: usize,
    pub strict: bool,
}

impl<'a, D: ReadSector + ?Sized> Reader<'a, D> {
    /// The caller has already bounded this partition by its device capacity.
    /// The BPB describes offsets inside that span, never absolute addresses.
    pub fn open(
        disk: &'a mut D,
        start: u64,
        count: u64,
        b: &Sector,
        budget: usize,
    ) -> Result<Self> {
        let reserved = u32::from(word(b, 14));
        let copies = u32::from(b[16]);
        let span = u32::from(b[13]);
        let sectors = le(b, 32);
        let len = le(b, 36);
        let flags = word(b, 40);
        let active = if flags & 128 == 0 {
            0
        } else {
            u32::from(flags & 15)
        };
        if b[510..] != [0x55, 0xaa]
            || word(b, 11) != 512
            || !span.is_power_of_two()
            || reserved == 0
            || !matches!(copies, 1 | 2)
            || active >= copies
            || word(b, 17) != 0
            || word(b, 19) != 0
            || word(b, 22) != 0
            || word(b, 42) != 0
            || u64::from(sectors) > count
            || start.checked_add(u64::from(sectors)).is_none()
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
        let root = le(b, 44);
        if !(2..clusters + 2).contains(&root) {
            return Err(INVALID);
        }
        Ok(Self {
            disk,
            root,
            table: start + u64::from(reserved + active * len),
            first: start + u64::from(offset),
            limit: clusters + 2,
            span,
            cache: [0; 512],
            cached: None,
            budget,
        })
    }

    fn sector(&mut self, lba: u64) -> Result<Sector> {
        self.budget = self.budget.checked_sub(1).ok_or(LIMIT)?;
        let mut data = [0; 512];
        self.disk.read_sector(lba, &mut data)?;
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
            let page = self.table + u64::from(cluster / 128);
            if self.cached != Some(page) {
                self.cache = self.sector(page)?;
                self.cached = Some(page);
            }
            let next = le(&self.cache, (cluster % 128) as usize * 4) & 0x0fff_ffff;
            let end = next >= 0x0fff_fff8;
            if !end && (!(2..self.limit).contains(&next) || seen.contains(&next)) {
                return Err(CHAIN);
            }
            let base = self.first + u64::from((cluster - 2) * self.span);
            for i in 0..self.span {
                if visit(&self.sector(base + u64::from(i))?)? {
                    return Ok(());
                }
            }
            if end {
                return Ok(());
            }
            cluster = next;
        }
    }

    pub fn entries<const SLOTS: u8>(
        &mut self,
        cluster: u32,
        policy: Directory,
    ) -> Result<Vec<Entry>> {
        let mut left = policy.max_sectors;
        let mut entries = Vec::new();
        let mut long = LongName::<SLOTS>::default();
        self.walk(cluster, |sector| {
            left = left.checked_sub(1).ok_or(LIMIT)?;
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
                let Some(name) = prefix
                    .finish(item)
                    .filter(|s| s.len() <= policy.max_name_bytes)
                    .or_else(|| alias.clone())
                else {
                    if policy.strict {
                        return Err(INVALID);
                    }
                    continue;
                };
                let high = word(item, 20);
                if policy.strict && high & 0xf000 != 0 {
                    return Err(CHAIN);
                }
                entries.push(Entry {
                    name,
                    alias,
                    directory: item[11] & 0x10 != 0,
                    size: le(item, 28),
                    cluster: u32::from(high & 0x0fff) << 16 | u32::from(word(item, 26)),
                });
            }
            Ok(false)
        })?;
        Ok(entries)
    }

    /// Callers bound the length by their own file and snapshot limits.
    pub fn read(&mut self, cluster: u32, len: usize) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        if len > 0 {
            out.try_reserve_exact(len)
                .map_err(|_| "Insufficient memory for file")?;
            self.walk(cluster, |sector| {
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
