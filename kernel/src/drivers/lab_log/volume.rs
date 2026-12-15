//! Small FAT32 writer for one root file. Discovery never writes. Publish a
//! new entry only after flushing its zeroed data and mirrored allocation chain.
//! Later boots change only the unused record they are appending.
use alloc::{format, string::String, vec, vec::Vec};

pub const SLOT: usize = 64 * 1024;
const SLOTS: usize = 16;
const BLOCK: usize = 512;
const BYTES: usize = SLOTS * SLOT;
const MASK: u32 = 0x0fff_ffff;
const END: u32 = 0x0fff_fff8;
const NAME: &[u8; 11] = b"KUIBOOT LOG";
const LABEL: &[u8; 11] = b"KUI-LOG    ";
type Sector = [u8; BLOCK];
pub type Result<T> = core::result::Result<T, &'static str>;

pub trait Media {
    fn read(&self, sector: u64, bytes: &mut [u8]) -> Result<()>;
    fn write(&self, sector: u64, bytes: &[u8]) -> Result<()>;
    fn flush(&self) -> Result<()>;
}

fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn dword(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

struct Fat<'a, M> {
    media: &'a M,
    table: u64,
    copies: u8,
    len: u64,
    data: u64,
    sectors: usize,
    limit: u32,
    info: Option<u64>,
    cache: Sector,
    page: Option<u32>,
}

impl<M: Media> Fat<'_, M> {
    fn address(&self, cluster: u32) -> Result<u64> {
        if !(2..self.limit).contains(&cluster) {
            return Err("invalid FAT32 cluster");
        }
        Ok(self.data + (cluster as u64 - 2) * self.sectors as u64)
    }

    fn link(&mut self, cluster: u32) -> Result<u32> {
        let page = cluster / 128;
        if self.page != Some(page) {
            let lba = self.table + page as u64;
            self.media.read(lba, &mut self.cache)?;
            if self.copies == 2 {
                let mut mirror = [0; BLOCK];
                self.media.read(lba + self.len, &mut mirror)?;
                if mirror != self.cache {
                    return Err("FAT32 copies disagree");
                }
            }
            self.page = Some(page);
        }
        Ok(dword(&self.cache, (cluster % 128) as usize * 4) & MASK)
    }

    fn chain(&mut self, mut cluster: u32, max: usize) -> Result<Vec<u32>> {
        let mut chain = Vec::new();
        while cluster < END {
            self.address(cluster)?;
            if chain.len() >= max {
                return Err("FAT32 chain too long or cyclic");
            }
            chain.push(cluster);
            cluster = self.link(cluster)?;
        }
        Ok(chain)
    }

    // Run contiguous portions together even with one-sector clusters.
    fn ranges(
        &self,
        clusters: &[u32],
        bytes: usize,
        mut io: impl FnMut(u64, core::ops::Range<usize>) -> Result<()>,
    ) -> Result<()> {
        let mut pos = 0;
        let size = self.sectors * BLOCK;
        while pos < bytes {
            let start = pos / size;
            let mut end = start + 1;
            while end < clusters.len() && clusters[end] == clusters[end - 1] + 1 {
                end += 1;
            }
            let next = bytes.min(end * size);
            io(self.address(clusters[start])?, pos..next)?;
            pos = next;
        }
        Ok(())
    }

    fn create(&mut self, dir: u64, offset: usize, count: usize) -> Result<Vec<u32>> {
        let mut entry = [0; BLOCK];
        self.media.read(dir, &mut entry)?;
        if !matches!(entry[offset], 0 | 0xe5) {
            return Err("directory changed");
        }

        let mut info = [0; BLOCK];
        if let Some(sector) = self.info {
            self.media.read(sector, &mut info)?;
            if dword(&info, 0) != 0x41615252
                || dword(&info, 484) != 0x61417272
                || dword(&info, 508) != 0xaa550000
            {
                return Err("invalid FAT32 FSInfo");
            }
        }
        // The FSInfo hint is advisory. Check each link in both tables and
        // bound discovery even on a full multi-terabyte volume.
        let hint = dword(&info, 492);
        let first = if (2..self.limit).contains(&hint) {
            hint
        } else {
            2
        };
        let mut chain = Vec::with_capacity(count);
        for c in (first..self.limit).chain(2..first).take(128 * 4096) {
            if self.link(c)? == 0 {
                chain.push(c);
                if chain.len() == count {
                    break;
                }
            }
        }
        if chain.len() != count {
            return Err("no space for 1 MiB log within FAT32 scan limit");
        }

        let zeros = vec![0; SLOT];
        self.ranges(&chain, BYTES, |mut lba, range| {
            let mut left = range.len();
            while left > 0 {
                let n = left.min(SLOT);
                self.media.write(lba, &zeros[..n])?;
                lba += (n / BLOCK) as u64;
                left -= n;
            }
            Ok(())
        })?;
        self.page = None;
        for (i, &c) in chain.iter().enumerate() {
            if self.link(c)? != 0 {
                return Err("FAT32 allocation changed");
            }
            let offset = (c % 128) as usize * 4;
            let next = chain.get(i + 1).copied().unwrap_or(MASK);
            let value = (dword(&self.cache, offset) & !MASK) | next;
            self.cache[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            if next / 128 != c / 128 {
                for copy in 0..self.copies {
                    let lba = self.table + copy as u64 * self.len + (c / 128) as u64;
                    self.media.write(lba, &self.cache)?;
                }
            }
        }
        if let Some(sector) = self.info {
            let free = dword(&info, 488);
            if free != u32::MAX {
                info[488..492].copy_from_slice(
                    &free
                        .checked_sub(count as u32)
                        .unwrap_or(u32::MAX)
                        .to_le_bytes(),
                );
            }
            info[492..496].fill(0xff);
            self.media.write(sector, &info)?;
        }
        self.media.flush()?;
        // A successful USB completion alone does not prove flash retained
        // the FAT writes. Re-read both copies before publishing the name.
        self.page = None;
        if self.chain(chain[0], count)? != chain {
            return Err("FAT32 allocation readback failed");
        }
        let mut check = [0; BLOCK];
        self.media.read(dir, &mut check)?;
        if check != entry {
            return Err("FAT32 root changed before publication");
        }
        let item = &mut entry[offset..offset + 32];
        item.fill(0);
        item[..11].copy_from_slice(NAME);
        item[11] = 0x20;
        item[20..22].copy_from_slice(&((chain[0] >> 16) as u16).to_le_bytes());
        item[26..28].copy_from_slice(&(chain[0] as u16).to_le_bytes());
        item[28..32].copy_from_slice(&(BYTES as u32).to_le_bytes());
        self.media.write(dir, &entry)?;
        self.media.flush()?;
        self.media.read(dir, &mut check)?;
        if check != entry {
            return Err("FAT32 directory readback failed");
        }
        Ok(chain)
    }
}

pub struct Target<'a, M> {
    base: u64,
    span: u64,
    bpb: [u8; 53],
    fat: Fat<'a, M>,
    file: Option<u32>,
    vacant: Option<(u64, usize)>,
    root: Vec<u32>,
}

pub fn find<M: Media>(media: &M, base: u64, sectors: u64) -> Result<Option<Target<'_, M>>> {
    inspect(media, base, sectors, &mut None)
}

fn inspect<'a, M: Media>(
    media: &'a M,
    base: u64,
    sectors: u64,
    seen: &mut Option<[u8; 11]>,
) -> Result<Option<Target<'a, M>>> {
    let mut b = [0; BLOCK];
    if sectors < 65525 || base.checked_add(sectors).is_none() {
        return Ok(None);
    }
    media.read(base, &mut b)?;
    let spc = b[13] as usize;
    let reserved = word(&b, 14) as u64;
    let len = dword(&b, 36) as u64;
    let total = dword(&b, 32) as u64;
    let overhead = reserved + b[16] as u64 * len;
    if b[510..] != [0x55, 0xaa]
        || word(&b, 11) != 512
        || !spc.is_power_of_two()
        || spc > 128
        || reserved == 0
        || !(1..=2).contains(&b[16])
        || word(&b, 17) != 0
        || word(&b, 19) != 0
        || word(&b, 22) != 0
        || word(&b, 40) & 0x80 != 0
        || word(&b, 42) != 0
        || total > sectors
        || total <= overhead
    {
        return Ok(None);
    }
    let clusters = (total - overhead) / spc as u64;
    if !(65525..=0x0fff_ffee).contains(&clusters) || len * 128 < clusters + 2 {
        return Ok(None);
    }
    let info = word(&b, 48) as u64;
    let mut fat = Fat {
        media,
        table: base + reserved,
        copies: b[16],
        len,
        data: base + overhead,
        sectors: spc,
        limit: clusters as u32 + 2,
        info: (info == 1 && reserved > 1).then_some(base + 1),
        cache: [0; BLOCK],
        page: None,
    };
    let root = fat.chain(dword(&b, 44), 4096 / spc)?;
    let mut label = None;
    let mut file = None;
    let mut vacant = None;
    let mut conflict = false;
    let mut long_name = false;
    let mut check_terminator = false;
    'root: for &cluster in &root {
        let start = fat.address(cluster)?;
        for sector in start..start + spc as u64 {
            let mut block = [0; BLOCK];
            media.read(sector, &mut block)?;
            for (i, e) in block.chunks_exact(32).enumerate() {
                // Replacing the end marker must never make stale entries
                // behind it visible. This also covers a sector boundary.
                if check_terminator {
                    if e[0] != 0 {
                        vacant = None;
                    }
                    break 'root;
                }
                if matches!(e[0], 0 | 0xe5) {
                    if !long_name {
                        vacant.get_or_insert((sector, i * 32));
                    }
                    if e[0] == 0 {
                        if vacant != Some((sector, i * 32)) {
                            break 'root;
                        }
                        check_terminator = true;
                    }
                } else if e[11] == 8 {
                    *seen = Some(e[..11].try_into().unwrap());
                    if label.replace(&e[..11] == LABEL).is_some() {
                        conflict = true;
                    }
                } else if e[..11].eq_ignore_ascii_case(NAME) {
                    let c = (word(e, 20) as u32) << 16 | word(e, 26) as u32;
                    if long_name
                        || file.replace(c).is_some()
                        || e[11] & !0x20 != 0
                        || dword(e, 28) as usize != BYTES
                    {
                        conflict = true;
                    }
                }
                long_name = e[0] != 0xe5 && e[11] == 0x0f;
            }
        }
    }
    // Require the filesystem's actual volume label, never a partition name
    // or a stale BPB field left behind after relabelling.
    if label != Some(true) {
        return Ok(None);
    }
    if conflict {
        return Err("ambiguous label or incompatible KUIBOOT.LOG");
    }
    if fat.link(0)? != (0x0fff_ff00 | b[21] as u32) || fat.link(1)? != MASK {
        return Err("unclean KUI-LOG; check filesystem");
    }
    // Only check the selected volume. The BPB can declare that no backup
    // exists. Never trust an out-of-range backup index or compare boot code.
    let backup = u64::from(word(&b, 50));
    if !matches!(backup, 0 | 0xffff) {
        if backup >= reserved {
            return Err("FAT32 backup sector outside reserved area");
        }
        let mut copy = [0; BLOCK];
        media.read(base + backup, &mut copy)?;
        if copy[510..] != [0x55, 0xaa] || copy[11..64] != b[11..64] {
            return Err("FAT32 backup boot sector mismatch; use another stick");
        }
    }
    Ok(Some(Target {
        base,
        span: sectors,
        bpb: b[11..64].try_into().unwrap(),
        fat,
        file,
        vacant,
        root,
    }))
}

impl<M: Media> Target<'_, M> {
    pub fn append(mut self, record: impl FnOnce(usize) -> Vec<u8>) -> Result<usize> {
        let fat = &mut self.fat;
        let per_slot = SLOT / (fat.sectors * BLOCK);
        let count = per_slot * SLOTS;
        let chain = if let Some(first) = self.file {
            let chain = fat.chain(first, count)?;
            if chain.len() != count || chain.iter().any(|c| self.root.contains(c)) {
                return Err("invalid KUIBOOT.LOG allocation");
            }
            chain
        } else {
            let (sector, offset) = self.vacant.ok_or("KUI-LOG root directory full")?;
            fat.create(sector, offset, count)?
        };
        let mut buf = vec![0; SLOT];
        for (i, slot) in chain.chunks_exact(per_slot).enumerate() {
            fat.media.read(fat.address(slot[0])?, &mut buf[..BLOCK])?;
            if buf[..BLOCK].iter().any(|&n| n != 0) {
                continue;
            }
            // Refuse to reuse a torn record even if its first sector was lost.
            fat.ranges(slot, SLOT, |lba, r| fat.media.read(lba, &mut buf[r]))?;
            if buf.iter().any(|&n| n != 0) {
                continue;
            }
            let mut data = record(i + 1);
            if data.is_empty() || data.len() > SLOT {
                return Err("invalid log size");
            }
            let bytes = data.len();
            data.resize(bytes.next_multiple_of(BLOCK), 0);
            fat.ranges(slot, data.len(), |lba, r| fat.media.write(lba, &data[r]))?;
            // create() already wrote through both FATs and the directory.
            // Flush the device, then discard the original lookup and cached FAT
            // page. Reading the original LBAs alone misses a lost directory
            // entry or a changed chain. Never allocate or retry during verify.
            fat.media.flush()?;
            let mut reopened =
                find(fat.media, self.base, self.span)?.ok_or("KUI-LOG missing on reopen")?;
            if reopened.bpb != self.bpb || reopened.root != self.root {
                return Err("FAT32 layout changed on reopen");
            }
            let first = reopened.file.ok_or("KUIBOOT.LOG missing on reopen")?;
            let fresh = reopened.fat.chain(first, count)?;
            if fresh != chain {
                return Err("KUIBOOT.LOG chain changed on reopen");
            }
            let saved = &fresh[i * per_slot..(i + 1) * per_slot];
            buf.fill(0xff);
            reopened.fat.ranges(saved, SLOT, |lba, r| {
                reopened.fat.media.read(lba, &mut buf[r])
            })?;
            if buf[..data.len()] != data || buf[data.len()..].iter().any(|&v| v != 0) {
                return Err("KUIBOOT.LOG slot readback failed");
            }
            return Ok(bytes);
        }
        Err("KUIBOOT.LOG full; archive it and remove the file")
    }
}

// Label bytes are untrusted. Keep one line per volume on screen and serial.
fn printable(value: u16) -> char {
    match value {
        32..=126 if value != 34 && value != 92 => value as u8 as char,
        _ => '?',
    }
}

// Diagnostic only. Microsoft exFAT specification, boot sector (section 3)
// and Volume Label Directory Entry (7.3). Bound the read to the first
// root cluster and never follow a link or write to this filesystem.
fn exfat_label(media: &impl Media, base: u64, sectors: u64, b: &Sector) -> Result<String> {
    if b[108] != 9 || b[109] > 16 || dword(b, 96) < 2 {
        return Err("exFAT label unavailable");
    }
    let count = 1u64 << b[109];
    let root = u64::from(dword(b, 88)) + u64::from(dword(b, 96) - 2) * count;
    if root + count > sectors {
        return Err("exFAT root out of bounds");
    }
    let mut sector = [0; BLOCK];
    for offset in 0..count.min(64) {
        media.read(base + root + offset, &mut sector)?;
        for e in sector.chunks_exact(32) {
            if e[0] == 0 {
                return Ok("<none>".into());
            }
            if e[0] == 0x83 && e[1] <= 11 {
                return Ok((0..usize::from(e[1]))
                    .map(|i| printable(word(e, 2 + i * 2)))
                    .collect());
            }
        }
    }
    Err("exFAT label outside scan")
}

pub fn describe(media: &impl Media, base: u64, sectors: u64) -> Result<String> {
    if sectors == 0 || base.checked_add(sectors).is_none() {
        return Err("invalid span");
    }
    let mut b = [0; BLOCK];
    media.read(base, &mut b)?;
    if &b[3..11] == b"EXFAT   " {
        let name = exfat_label(media, base, sectors, &b)?;
        return Ok(format!("exFAT label=\"{name}\" (unsupported)"));
    }
    if &b[3..11] == b"NTFS    " {
        return Ok("NTFS label unavailable (unsupported)".into());
    }
    let mut seen = None;
    let matched = inspect(media, base, sectors, &mut seen)?.is_some();
    if let Some(name) = seen {
        let text: String = name.iter().map(|&c| printable(c.into())).collect();
        let reason = if matched {
            "label matches"
        } else {
            "label mismatch"
        };
        return Ok(format!("FAT32 label=\"{}\" ({reason})", text.trim_end()));
    }
    if &b[82..90] == b"FAT32   " {
        return Ok("FAT32 (no root label or unsupported layout)".into());
    }
    Ok("unknown filesystem, label unavailable".into())
}
