//! On-demand reads from a superfloppy or primary MBR FAT32 partition.
//! A volume and its FAT cache live for just one command.
#[path = "../../storage/fat32.rs"]
pub(crate) mod storage;
use alloc::vec::Vec;
use storage::{
    le,
    names::{self, word},
    Directory, ReadSector, Reader, INVALID,
};
pub use storage::{Entry, Result, Sector};

pub const MAX_FILE: usize = 64 * 1024;
const READ_SECTORS: usize = 512;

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

impl ReadSector for dyn Media + '_ {
    fn read_sector(&mut self, lba: u64, out: &mut Sector) -> Result<()> {
        self.read(u32::try_from(lba).map_err(|_| INVALID)?, out)
    }
}

pub struct Volume<'a> {
    reader: Reader<'a, dyn Media + 'a>,
}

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
        Ok(Self {
            reader: Reader::open(disk, u64::from(start), u64::from(count), &b, READ_SECTORS)?,
        })
    }

    fn entries(&mut self, cluster: u32) -> Result<Vec<Entry>> {
        self.reader.entries::<20>(
            cluster,
            Directory {
                max_sectors: READ_SECTORS,
                max_name_bytes: usize::MAX,
                strict: false,
            },
        )
    }

    fn lookup(&mut self, path: &str) -> Result<Entry> {
        let mut entry = Entry {
            name: "/".into(),
            alias: None,
            directory: true,
            size: 0,
            cluster: self.reader.root,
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
        self.reader.read(entry.cluster, len)
    }
}

#[path = "fat32/write.rs"]
pub mod write;
