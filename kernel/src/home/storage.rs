//! Each slot grows a catalog upward and file pages downward. V1 stores the
//! entire file inline. V2 stores (page number, CRC32) per full page and
//! keeps only the final partial page inline. Slot zero is independent of
//! slot one, so interrupted writes cannot damage the active generation.
use super::*;

pub(super) const PAGE: usize = 4096;
#[derive(Clone, Copy)]
pub(super) struct Page {
    index: u32,
    crc: u32,
}

struct Arena {
    end: u64,
    used: Vec<bool>,
    cursor: usize,
}

impl Arena {
    fn new(start: u64, limit: usize, catalog: usize) -> Result<Self> {
        let room = limit.checked_sub(catalog).ok_or(-28i64)?;
        Ok(Self {
            end: start + 1 + (limit / 512) as u64,
            used: vec![false; room / PAGE],
            cursor: 0,
        })
    }
    fn lba(&self, index: usize) -> u64 {
        self.end - (index as u64 + 1) * (PAGE / 512) as u64
    }
    fn claim(&mut self, index: usize) -> bool {
        self.used
            .get_mut(index)
            .is_some_and(|v| !core::mem::replace(v, true))
    }
    fn allocate(&mut self, data: &[u8]) -> Result<Page> {
        while self.cursor < self.used.len() && self.used[self.cursor] {
            self.cursor += 1;
        }
        let index = self.cursor;
        if !self.claim(index) {
            return Err(-28);
        }
        if !block::write_many(self.lba(index), data) {
            return Err(-5);
        }
        Ok(Page {
            index: index as u32,
            crc: crc(&[], data),
        })
    }
}

impl Tree {
    fn encode(&mut self, start: u64, slot: usize) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let nodes = self.nodes.iter().filter(|n| n.path.starts_with("/home/"));
        let size: usize = nodes.clone().map(Node::record_len).sum();
        if size > self.limit() {
            return Err(-28);
        }
        let catalog = size - nodes.map(|n| n.data.len() / PAGE * PAGE).sum::<usize>();
        let mut arena = Arena::new(start, self.limit(), catalog)?;
        bytes
            .try_reserve_exact(catalog.next_multiple_of(512))
            .map_err(|_| -12i64)?;
        // Keep unchanged pages at stable addresses even after a rename,
        // deletion or insertion. Relocate pages displaced by catalog growth.
        for n in self
            .nodes
            .iter_mut()
            .filter(|n| n.path.starts_with("/home/"))
        {
            for p in &mut n.pages[slot] {
                if p.is_some_and(|page| !arena.claim(page.index as usize)) {
                    *p = None;
                }
            }
        }
        for n in self
            .nodes
            .iter_mut()
            .filter(|n| n.path.starts_with("/home/"))
        {
            for word in [
                n.mode,
                n.uid,
                n.gid,
                n.path.len() as u32,
                n.data.len() as u32,
            ] {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
            for stamp in n.times {
                bytes.extend_from_slice(&stamp.to_le_bytes());
            }
            bytes.extend_from_slice(&(n.aliases.len() as u32).to_le_bytes());
            bytes.extend_from_slice(n.path.as_bytes());
            let chunks = n.data.chunks_exact(PAGE);
            n.pages[slot].resize(chunks.len(), None);
            let remainder = chunks.remainder();
            for (mapping, chunk) in n.pages[slot].iter_mut().zip(chunks) {
                let page = match mapping {
                    Some(page) => *page,
                    None => arena.allocate(chunk)?,
                };
                *mapping = Some(page);
                bytes.extend_from_slice(&page.index.to_le_bytes());
                bytes.extend_from_slice(&page.crc.to_le_bytes());
            }
            bytes.extend_from_slice(remainder);
            for alias in &n.aliases {
                bytes.push(alias.len() as u8);
                bytes.extend_from_slice(alias.as_bytes());
            }
        }
        Ok(bytes)
    }
    fn decode(payload: &[u8], sectors: u64, generation: u64, v2: bool) -> Result<Self> {
        fn take<'a>(tail: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
            let (v, next) = tail.split_at_checked(n).ok_or(-5i64)?;
            *tail = next;
            Ok(v)
        }
        fn checked_path<'a>(fs: &Tree, b: &'a [u8]) -> Result<&'a str> {
            let path = core::str::from_utf8(b).map_err(|_| -5i64)?;
            if !path.starts_with("/home/") || resolve("/", path)? != path || fs.lookup(path).is_ok()
            {
                return Err(-5);
            }
            Ok(path)
        }
        let mut fs = Tree::new(sectors);
        let slot = (generation % 2) as usize;
        let start = 1 + slot as u64 * ((sectors - 1) / 2);
        let mut arena = Arena::new(start, fs.limit(), payload.len())?;
        let mut tail = payload;
        let mut count = 0;
        while !tail.is_empty() {
            let hdr = take(&mut tail, if v2 { RECORD } else { 20 })?;
            let word = |i| u32::from_le_bytes(hdr[i..i + 4].try_into().unwrap());
            let (mode, uid, gid, p, n) = (
                word(0),
                word(4),
                word(8),
                word(12) as usize,
                word(16) as usize,
            );
            let aliases = if v2 { word(44) as usize } else { 0 };
            count += 1 + aliases;
            let kind = mode & !0o777;
            if count > MAX_NODES
                || p >= 256
                || n > MAX_BYTES
                || aliases > 63
                || (aliases > 0 && kind != FILE)
                || !matches!(kind, FILE | DIR | SYMLINK)
                || (kind == DIR && n != 0)
                || (kind == SYMLINK && (!v2 || !(1..256).contains(&n)))
            {
                return Err(-5);
            }
            let path = checked_path(&fs, take(&mut tail, p)?)?;
            let page_count = if v2 { n / PAGE } else { 0 };
            let refs = take(&mut tail, page_count * 8)?;
            let data = take(&mut tail, n - page_count * PAGE)?;
            if kind == SYMLINK && (core::str::from_utf8(data).is_err() || data.contains(&0)) {
                return Err(-5);
            }
            let i = fs.insert(path, mode, uid);
            fs.nodes[i].gid = gid;
            fs.nodes[i].times = if v2 {
                core::array::from_fn(|i| {
                    i64::from_le_bytes(hdr[20 + i * 8..28 + i * 8].try_into().unwrap())
                })
            } else {
                [0; 3]
            };
            fs.nodes[i].data.try_reserve_exact(n).map_err(|_| -12i64)?;
            let node = &mut fs.nodes[i];
            for raw in refs.chunks_exact(8) {
                let index = u32::from_le_bytes(raw[..4].try_into().unwrap());
                let checksum = u32::from_le_bytes(raw[4..].try_into().unwrap());
                if !arena.claim(index as usize) {
                    return Err(-5);
                }
                let offset = node.data.len();
                node.data.resize(offset + PAGE, 0);
                let chunk = &mut node.data[offset..];
                if !block::read_many(arena.lba(index as usize), chunk)
                    || crc(&[], chunk) != checksum
                {
                    return Err(-5);
                }
                node.pages[slot].push(Some(Page {
                    index,
                    crc: checksum,
                }));
            }
            node.data.extend_from_slice(data);
            for _ in 0..aliases {
                let len = take(&mut tail, 1)?[0] as usize;
                let alias = checked_path(&fs, take(&mut tail, len)?)?;
                fs.nodes[i].aliases.push(alias.into());
            }
        }
        for p in fs.nodes.iter().flat_map(Node::paths) {
            fs.traverse(p, 0)?;
        }
        fs.generation = generation;
        Ok(fs)
    }
    pub fn sync(&mut self) -> Result<()> {
        if !self.dirty || self.sectors == 0 {
            return Ok(());
        }
        let generation = self.generation.checked_add(1).ok_or(-5i64)?;
        let slot = (generation % 2) as usize;
        let start = 1 + slot as u64 * ((self.sectors - 1) / 2);
        if let Err(e) = self.commit(start, slot, generation) {
            // Failed writes and flushes leave the inactive page map uncertain.
            for n in &mut self.nodes {
                n.pages[slot].clear();
            }
            return Err(e);
        }
        self.generation = generation;
        self.dirty = false;
        Ok(())
    }
    fn commit(&mut self, start: u64, slot: usize, generation: u64) -> Result<()> {
        let mut bytes = self.encode(start, slot)?;
        let mut header = [0; 512];
        header[..8].copy_from_slice(b"KUIHOME2");
        header[8..16].copy_from_slice(&generation.to_le_bytes());
        header[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        let checksum = crc(&header[..20], &bytes);
        header[20..24].copy_from_slice(&checksum.to_le_bytes());
        bytes.resize(bytes.len().next_multiple_of(512), 0);
        if (!bytes.is_empty() && !block::write_many(start + 1, &bytes))
            || !block::flush()
            || !block::write(start, &header)
            || !block::flush()
        {
            return Err(-5);
        }
        Ok(())
    }
    pub(super) fn load(sectors: u64) -> Result<Self> {
        let mut best = None;
        let mut blank = true;
        for slot in 0..2 {
            let lba = 1 + slot * ((sectors - 1) / 2);
            let mut h = [0; 512];
            if !block::read(lba, &mut h) {
                return Err(-5);
            }
            blank &= h.iter().all(|&b| b == 0);
            let v2 = &h[..8] == b"KUIHOME2";
            if !v2 && &h[..8] != b"KUIHOME1" {
                continue;
            }
            let g = u64::from_le_bytes(h[8..16].try_into().unwrap());
            let n = u32::from_le_bytes(h[16..20].try_into().unwrap()) as usize;
            if g == 0 || g % 2 != slot || n > Tree::new(sectors).limit() {
                continue;
            }
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(n.next_multiple_of(512))
                .map_err(|_| -12i64)?;
            bytes.resize(n.next_multiple_of(512), 0);
            if n != 0 && !block::read_many(lba + 1, &mut bytes) {
                return Err(-5);
            }
            if crc(&h[..20], &bytes[..n]).to_le_bytes() != h[20..24] {
                continue;
            }
            if let Ok(fs) = Self::decode(&bytes[..n], sectors, g, v2) {
                if best.as_ref().is_none_or(|old: &Tree| old.generation < g) {
                    best = Some(fs)
                }
            }
        }
        if blank {
            Ok(Self::new(sectors))
        } else {
            best.ok_or(-5)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_page_update_preserves_both_generations() {
        let mut fs = Tree::new(4096);
        let h = fs.open("/home/blob", 66, 0o600, 1000).unwrap();
        fs.write(&h, &vec![0; 128 * 1024]).unwrap();
        fs.sync().unwrap();
        for byte in [1, 2] {
            h.offset.store(32123, Relaxed);
            fs.write(&h, &[byte]).unwrap();
            block::WRITTEN.set(0);
            fs.sync().unwrap();
        }
        assert_eq!(block::WRITTEN.get(), 4096 + 512 + 512);
        assert_eq!(
            Tree::load(4096)
                .unwrap()
                .bytes("/home/blob", 1000, false)
                .unwrap()[32123],
            2
        );
        // Damage only the changed data page in the newest slot. The
        // catalog and its checksum are still intact.
        let index = fs.nodes[fs.index(&h).unwrap()].pages[1][32123 / PAGE]
            .unwrap()
            .index;
        let lba = Arena::new(2048, fs.limit(), 0).unwrap().lba(index as usize);
        block::write(lba, &[0xff; 512]);
        assert_eq!(
            Tree::load(4096)
                .unwrap()
                .bytes("/home/blob", 1000, false)
                .unwrap()[32123],
            1
        );
    }

    #[test]
    fn failed_page_commits_retry_without_stale_mappings() {
        let mut fs = Tree::new(4096);
        let h = fs.open("/home/blob", 66, 0o600, 1000).unwrap();
        fs.write(&h, &vec![1; PAGE * 3]).unwrap();
        fs.sync().unwrap();
        // Three pages, catalog, barrier, header, barrier.
        for step in 1..=7 {
            let old = fs.bytes("/home/blob", 1000, false).unwrap();
            h.offset.store(0, Relaxed);
            let new = vec![step as u8 + 1; PAGE * 3];
            fs.write(&h, &new).unwrap();
            block::fail_at(step);
            assert_eq!(fs.sync(), Err(-5));
            let restored = Tree::load(4096)
                .unwrap()
                .bytes("/home/blob", 1000, false)
                .unwrap();
            assert!(restored == old || (step == 7 && restored == new));
            fs.sync().unwrap();
            assert_eq!(
                Tree::load(4096)
                    .unwrap()
                    .bytes("/home/blob", 1000, false)
                    .unwrap(),
                new
            );
        }
        fs.truncate(&h, 11).unwrap();
        fs.truncate(&h, PAGE * 3).unwrap();
        fs.sync().unwrap();
        let bytes = Tree::load(4096)
            .unwrap()
            .bytes("/home/blob", 1000, false)
            .unwrap();
        assert_eq!(&bytes[..11], &[8; 11]);
        assert!(bytes[11..].iter().all(|b| *b == 0));
    }
}
