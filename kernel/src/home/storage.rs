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

const OLD_LIMIT: usize = 8 * 1024 * 1024;

impl Node {
    pub(super) fn len(&self) -> usize {
        self.bytes().len()
            + self
                .backing
                .map_or(0, |(slot, _)| self.pages[slot].len() * PAGE)
    }

    pub(super) fn range(&self, start: usize, len: usize) -> Result<alloc::borrow::Cow<'_, [u8]>> {
        use alloc::borrow::Cow;
        let end = start
            .checked_add(len)
            .filter(|&end| end <= self.len())
            .ok_or(-5i64)?;
        let Some((slot, base)) = self.backing else {
            return Ok(Cow::Borrowed(&self.bytes()[start..end]));
        };
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| -12i64)?;
        let mut pos = start;
        let mut buf = [0; PAGE];
        while pos < end {
            let index = pos / PAGE;
            let offset = pos % PAGE;
            let count = (end - pos).min(PAGE - offset);
            let page = if index == self.pages[slot].len() {
                &self.data[..]
            } else if let Some(bytes) = self.patches.get(&index) {
                bytes.as_slice()
            } else if let Some(p) = self.pages[slot][index] {
                let lba = base - (p.index as u64 + 1) * (PAGE / 512) as u64;
                if !block::read_many(lba, &mut buf) || crc(&[], &buf) != p.crc {
                    return Err(-5);
                }
                &buf[..]
            } else {
                // A newly extended hole has no disk location until sync.
                &[0; PAGE]
            };
            bytes.extend_from_slice(&page[offset..offset + count]);
            pos += count;
        }
        Ok(Cow::Owned(bytes))
    }

    pub(super) fn cached_range(
        &mut self,
        start: usize,
        len: usize,
    ) -> Result<alloc::borrow::Cow<'_, [u8]>> {
        // Stream multi-page transfers directly. Small sequential reads should
        // pay for a single disk transfer and one checksum per file page.
        let index = start / PAGE;
        let offset = start % PAGE;
        if len > PAGE - offset
            || !self
                .backing
                .is_some_and(|(s, _)| index < self.pages[s].len())
        {
            return self.range(start, len);
        }
        if self.cache.as_ref().is_none_or(|(i, _)| *i != index) {
            self.cache = Some((index, self.range(index * PAGE, PAGE)?.into_owned()));
        }
        Ok(alloc::borrow::Cow::Borrowed(
            &self.cache.as_ref().unwrap().1[offset..offset + len],
        ))
    }

    // Stage every fallible read before changing visible bytes. Retain the
    // inline tail and dirty pages only, even when a write grows a large file.
    pub(super) fn patch(
        &mut self,
        slot: usize,
        end: usize,
        pos: usize,
        bytes: &[u8],
    ) -> Result<()> {
        let old = self.len();
        let full = end / PAGE;
        let old_full = old / PAGE;
        let stop = pos + bytes.len();
        self.pages[slot]
            .try_reserve(full.saturating_sub(old_full))
            .map_err(|_| -12i64)?;
        let stage = |index: usize, size: usize| -> Result<Vec<u8>> {
            let start = index * PAGE;
            let preserved = old.saturating_sub(start).min(size);
            let mut page = Vec::new();
            page.try_reserve_exact(size).map_err(|_| -12i64)?;
            if preserved > 0 && (pos > start || stop < start + preserved) {
                page.extend_from_slice(&self.range(start, preserved)?);
            }
            page.resize(size, 0);
            let a = pos.max(start);
            let b = stop.min(start + size);
            if a < b {
                page[a - start..b - start].copy_from_slice(&bytes[a - pos..b - pos]);
            }
            Ok(page)
        };
        let mut changes = Vec::new();
        let first = pos / PAGE;
        // An append or a sparse extension can promote the former inline tail.
        if old_full < full && old % PAGE != 0 && old_full < first {
            changes.push((old_full, stage(old_full, PAGE)?));
        }
        if !bytes.is_empty() {
            for index in first..full.min(stop.div_ceil(PAGE)) {
                changes.push((index, stage(index, PAGE)?));
            }
        }
        let tail = stage(full, end % PAGE)?;
        self.cache = None;
        self.patches.retain(|&index, _| index < full);
        self.patches.extend(changes);
        self.pages[slot].resize(full, None);
        self.data = tail;
        if full == 0 {
            self.backing = None;
        }
        Ok(())
    }

    pub(super) fn materialize(&mut self) -> Result<()> {
        if self.backing.is_some() {
            self.data = self.range(0, self.len())?.into_owned();
            self.backing = None;
            self.patches.clear();
            self.cache = None;
        }
        Ok(())
    }
}

impl Tree {
    fn encode(&mut self, start: u64, slot: usize) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        let nodes = self.nodes.iter().filter(|n| n.path.starts_with("/home/"));
        let size: usize = nodes.clone().map(Node::record_len).sum();
        if size > self.limit() {
            return Err(-28);
        }
        let catalog = size - nodes.map(|n| n.len() / PAGE * PAGE).sum::<usize>();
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
            for word in [n.mode, n.uid, n.gid, n.path.len() as u32, n.len() as u32] {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
            for stamp in n.times {
                bytes.extend_from_slice(&stamp.to_le_bytes());
            }
            bytes.extend_from_slice(&(n.aliases.len() as u32).to_le_bytes());
            bytes.extend_from_slice(n.path.as_bytes());
            let full = n.len() / PAGE;
            n.pages[slot].resize(full, None);
            for index in 0..full {
                let page = match n.pages[slot][index] {
                    Some(page) => page,
                    None => arena.allocate(&n.range(index * PAGE, PAGE)?)?,
                };
                n.pages[slot][index] = Some(page);
                bytes.extend_from_slice(&page.index.to_le_bytes());
                bytes.extend_from_slice(&page.crc.to_le_bytes());
            }
            bytes.extend_from_slice(&n.data[if n.backing.is_some() { 0 } else { full * PAGE }..]);
            for alias in &n.aliases {
                bytes.push(alias.len() as u8);
                bytes.extend_from_slice(alias.as_bytes());
            }
        }
        Ok(bytes)
    }
    fn decode(
        payload: &[u8],
        sectors: u64,
        generation: u64,
        v2: bool,
        limit: usize,
    ) -> Result<Self> {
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
        let mut arena = Arena::new(start, limit, payload.len())?;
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
            fs.nodes[i]
                .data
                .try_reserve_exact(data.len())
                .map_err(|_| -12i64)?;
            let node = &mut fs.nodes[i];
            for raw in refs.chunks_exact(8) {
                let index = u32::from_le_bytes(raw[..4].try_into().unwrap());
                let checksum = u32::from_le_bytes(raw[4..].try_into().unwrap());
                if !arena.claim(index as usize) {
                    return Err(-5);
                }
                // Scrub both generations for rollback without retaining file bodies.
                let chunk = &mut [0u8; PAGE];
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
            node.backing = (page_count > 0).then_some((slot, arena.end));
            for _ in 0..aliases {
                let len = take(&mut tail, 1)?[0] as usize;
                let alias = checked_path(&fs, take(&mut tail, len)?)?;
                fs.nodes[i].aliases.push(alias.into());
            }
        }
        for p in fs.nodes.iter().flat_map(Node::paths) {
            fs.traverse(p, 0)?;
        }
        fs.legacy_slot = (limit != fs.limit()).then_some(slot);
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
        // Only switch the source after the new header is durable.
        let end = start + 1 + (self.limit() / 512) as u64;
        for n in self
            .nodes
            .iter_mut()
            .filter(|n| n.path.starts_with("/home/"))
        {
            // A V2 arena on an expanded volume ends earlier. Never reuse
            // its indices, even if the file was edited before migration.
            if let Some(old) = self.legacy_slot {
                n.pages[old].clear();
            }
            if !n.pages[slot].is_empty() {
                if n.backing.is_none() {
                    n.data = n.data[n.pages[slot].len() * PAGE..].to_vec();
                }
                n.backing = Some((slot, end));
                n.patches.clear();
            }
        }
        self.legacy_slot = None;
        self.generation = generation;
        self.dirty = false;
        Ok(())
    }
    fn commit(&mut self, start: u64, slot: usize, generation: u64) -> Result<()> {
        let mut bytes = self.encode(start, slot)?;
        let mut header = [0; 512];
        header[..8].copy_from_slice(if self.limit() > OLD_LIMIT {
            b"KUIHOME3"
        } else {
            b"KUIHOME2"
        });
        header[8..16].copy_from_slice(&generation.to_le_bytes());
        header[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        let checksum = crc(&header[..20], &bytes);
        header[20..24].copy_from_slice(&checksum.to_le_bytes());
        let padded = bytes.len().next_multiple_of(512);
        bytes.resize(padded, 0);
        if (!bytes.is_empty() && !block::write_many(start + 1, &bytes))
            || !block::flush()
        {
            return Err(-5);
        }
        if !block::write(start, &header) || !block::flush() {
            // A failed write or barrier can still leave a valid new header.
            // Invalidate only the inactive slot before rolling back live names.
            // If the drive has gone away, the previous slot remains intact.
            if block::write(start, &[0; 512]) {
                let _ = block::flush();
            }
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
            let v3 = &h[..8] == b"KUIHOME3";
            let v2 = v3 || &h[..8] == b"KUIHOME2";
            let limit = Tree::new(sectors)
                .limit()
                .min(if v3 { usize::MAX } else { OLD_LIMIT });
            if !v2 && &h[..8] != b"KUIHOME1" {
                continue;
            }
            let g = u64::from_le_bytes(h[8..16].try_into().unwrap());
            let n = u32::from_le_bytes(h[16..20].try_into().unwrap()) as usize;
            if g == 0 || g % 2 != slot || n > limit {
                continue;
            }
            let mut bytes = zeroize::Zeroizing::new(Vec::new());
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
            if let Ok(fs) = Self::decode(&bytes[..n], sectors, g, v2, limit) {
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
    fn no_replace_rejects_existing_names_and_rolls_back_an_unpublished_move() {
        let mut fs = Tree::new(4096);
        let src = "/home/src";
        fs.mkdir("/home/folder", 0o755, 1000).unwrap();
        fs.open(src, 66, 0o600, 1000).unwrap();
        fs.link(src, "/home/alias", 1000).unwrap();
        fs.symlink("missing", "/home/link", 1000).unwrap();
        fs.sync().unwrap();
        for dst in [src, "/home/alias", "/home/folder", "/home/link"] {
            let before = fs.stat(dst, 1000).unwrap();
            assert_eq!(fs.rename_at(src, dst, 1000, true), Err(-17));
            assert_eq!(fs.stat(dst, 1000).unwrap(), before);
        }
        let dst = "/home/folder/moved";
        block::fail_at(1);
        assert_eq!(fs.rename_at(src, dst, 1000, true), Err(-5));
        assert_eq!(fs.stat(dst, 1000), Err(-2));
        assert_eq!(fs.stat(src, 1000).unwrap().6, 2);
        fs.rename_at(src, dst, 1000, true).unwrap();
        let disk = Tree::load(4096).unwrap();
        assert_eq!(disk.stat(src, 1000), Err(-2));
        assert_eq!(disk.stat(dst, 1000).unwrap().6, 2);
    }

    #[test]
    fn checked_rename_rejects_swapped_source_and_destination() {
        let mut fs = Tree::new(4096);
        let a = "/home/from";
        let b = "/home/to";
        let src = fs.open(a, 66, 0o600, 1000).unwrap();
        let dst = fs.open(b, 66, 0o600, 1000).unwrap();
        assert_eq!(fs.rename_checked(a, b, 1000, src.id, 0), Err(-17));
        fs.remove(b, false, 1000).unwrap();
        let next = fs.open(b, 66, 0o600, 1000).unwrap();
        assert_eq!(fs.rename_checked(a, b, 1000, src.id, dst.id), Err(-116));
        assert_eq!(fs.rename_checked(a, b, 1000, dst.id, next.id), Err(-116));
        assert_eq!(fs.stat(a, 1000).unwrap().0, src.id);
        assert_eq!(fs.stat(b, 1000).unwrap().0, next.id);
        fs.rename_checked(a, b, 1000, src.id, next.id).unwrap();
        assert_eq!(fs.stat(b, 1000).unwrap().0, src.id);
    }

    #[test]
    fn rename_failure_restores_tree_and_replaced_directory() {
        let mut fs = Tree::new(4096);
        fs.mkdir("/home/src", 0o755, 1000).unwrap();
        fs.mkdir("/home/dst", 0o755, 1000).unwrap();
        let h = fs.open("/home/src/item", 66, 0o600, 1000).unwrap();
        fs.link("/home/src/item", "/home/src/link", 1000).unwrap();
        let parent = fs.lookup("/home").unwrap();
        fs.nodes[parent].times = [42; 3];
        fs.sync().unwrap();
        let original = [
            "/home",
            "/home/src",
            "/home/dst",
            "/home/src/item",
            "/home/src/link",
        ];
        let before = original.map(|p| fs.stat(p, 1000).unwrap());
        // Catalog write, data flush, header write, header flush.
        for step in 1..=4 {
            block::fail_at(step);
            assert_eq!(fs.rename("/home/src", "/home/dst", 1000), Err(-5));
            assert_eq!(fs.path(&h).unwrap(), "/home/src/item");
            assert_eq!(original.map(|p| fs.stat(p, 1000).unwrap()), before);
            assert_eq!(fs.stat("/home/dst/link", 1000), Err(-2));
            // Reboot immediately, without a successful retry masking a published header.
            let recovered = Tree::load(4096).unwrap();
            assert_eq!(recovered.stat("/home/src/link", 1000).unwrap().6, 2);
            assert_eq!(recovered.stat("/home/dst/item", 1000), Err(-2));
            fs.sync().unwrap();
            let disk = Tree::load(4096).unwrap();
            assert_eq!(disk.stat("/home/src/link", 1000).unwrap().6, 2);
            assert_eq!(disk.stat("/home/dst/item", 1000), Err(-2));
        }
    }

    #[test]
    fn rename_failure_preserves_both_files_and_unsynced_data() {
        let mut fs = Tree::new(4096);
        let src = fs.open("/home/src", 66, 0o600, 1000).unwrap();
        let dst = fs.open("/home/dst", 66, 0o600, 1000).unwrap();
        fs.write(&dst, &vec![9; PAGE]).unwrap();
        fs.sync().unwrap();
        fs.write(&src, &vec![3; PAGE]).unwrap();
        block::fail_at(2);
        assert_eq!(fs.rename("/home/src", "/home/dst", 1000), Err(-5));
        assert_eq!(fs.path(&src).unwrap(), "/home/src");
        assert_eq!(fs.path(&dst).unwrap(), "/home/dst");
        fs.sync().unwrap();
        let disk = Tree::load(4096).unwrap();
        assert_eq!(disk.bytes("/home/src", 1000, false).unwrap(), vec![3; PAGE]);
        assert_eq!(disk.bytes("/home/dst", 1000, false).unwrap(), vec![9; PAGE]);
    }

    #[test]
    fn range_reads_and_unlinked_descriptions_survive_reuse() {
        let mut fs = Tree::new(4096);
        let h = fs.open("/home/blob", 66, 0o600, 1000).unwrap();
        let bytes: Vec<_> = (0..PAGE * 10 + 19).map(|i| (i % 251) as u8).collect();
        fs.write(&h, &bytes).unwrap();
        fs.sync().unwrap();
        let mut fs = Tree::load(4096).unwrap();
        let h = fs.open("/home/blob", 0, 0, 1000).unwrap();
        assert_eq!(fs.nodes[fs.index(&h).unwrap()].data.len(), 19);
        block::READ.set(0);
        h.offset.store((PAGE * 3 - 1) as u64, Relaxed);
        assert_eq!(
            fs.read(&h, 3, |b| b == &bytes[PAGE * 3 - 1..PAGE * 3 + 2]),
            Ok(3)
        );
        assert_eq!(block::READ.get(), 2 * PAGE);
        for _ in 0..50 {
            assert_eq!(fs.read(&h, 1, |_| true), Ok(1));
        }
        assert_eq!(block::READ.get(), 3 * PAGE);
        fs.remove("/home/blob", false, 1000).unwrap();
        let new = fs.open("/home/next", 66, 0o600, 1000).unwrap();
        for value in [1, 2] {
            new.offset.store(0, Relaxed);
            fs.write(&new, &vec![value; PAGE * 11]).unwrap();
            fs.sync().unwrap();
        }
        h.offset.store(0, Relaxed);
        assert_eq!(
            fs.read(&h, bytes.len(), |b| b == bytes),
            Ok(bytes.len() as i64)
        );
    }

    #[test]
    fn expanded_arena_migrates_an_edited_v2_file_across_both_slots() {
        let sectors = 65536;
        block::resize(sectors);
        let start = sectors as u64 / 2;
        let path = "/home/old";
        let mut catalog = Vec::new();
        for n in [FILE | 0o600, 1000, 1000, path.len() as u32, PAGE as u32] {
            catalog.extend(n.to_le_bytes());
        }
        catalog.resize(RECORD, 0);
        catalog.extend(path.as_bytes());
        catalog.extend(0u32.to_le_bytes());
        let data = [3; PAGE];
        catalog.extend(crc(&[], &data).to_le_bytes());
        let mut header = [0; 512];
        header[..8].copy_from_slice(b"KUIHOME2");
        header[8..16].copy_from_slice(&1u64.to_le_bytes());
        header[16..20].copy_from_slice(&(catalog.len() as u32).to_le_bytes());
        let sum = crc(&header[..20], &catalog);
        header[20..24].copy_from_slice(&sum.to_le_bytes());
        assert!(block::write(start, &header));
        assert!(block::write_many(start + 1, &catalog));
        assert!(block::write_many(
            start + 1 + ((OLD_LIMIT - PAGE) / 512) as u64,
            &data
        ));
        let mut fs = Tree::load(sectors as u64).unwrap();
        let h = fs.open(path, 1026, 0, 1000).unwrap();
        fs.write(&h, b"!").unwrap();
        fs.sync().unwrap();
        let large = fs.open("/home/large", 66, 0o600, 1000).unwrap();
        fs.write(&large, &vec![0x5a; OLD_LIMIT + PAGE]).unwrap();
        fs.sync().unwrap();
        let mut fs = Tree::load(sectors as u64).unwrap();
        assert_eq!(fs.generation, 3);
        assert_eq!(
            &fs.bytes(path, 1000, false).unwrap()[PAGE - 1..],
            &[3, b'!']
        );
        let h = fs.open("/home/large", 2, 0, 1000).unwrap();
        h.offset.store(OLD_LIMIT as u64, Relaxed);
        assert_eq!(fs.read(&h, 1, |b| b == [0x5a]), Ok(1));
        h.offset.store(OLD_LIMIT as u64, Relaxed);
        block::READ.set(0);
        fs.write(&h, b"z").unwrap();
        assert_eq!(block::READ.get(), PAGE);
        let node = &fs.nodes[fs.index(&h).unwrap()];
        assert_eq!(node.patches.len(), 1);
        assert_eq!(node.data.len(), 0);
        fs.sync().unwrap();
        h.offset.store(OLD_LIMIT as u64, Relaxed);
        assert_eq!(fs.read(&h, 1, |b| b == b"z"), Ok(1));
    }

    #[test]
    fn partial_pages_sparse_growth_and_truncation_match_a_byte_vector() {
        let mut fs = Tree::new(4096);
        let h = fs.open("/home/sparse", 66, 0o600, 1000).unwrap();
        let mut expected = vec![9; PAGE * 5 + 67];
        fs.write(&h, &expected).unwrap();
        fs.sync().unwrap();
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as usize
        };
        for round in 0..90 {
            let pos = random() % (PAGE * 12);
            if round % 5 == 0 {
                fs.truncate(&h, pos).unwrap();
                expected.resize(pos, 0);
            } else {
                let patch = vec![round as u8; 1 + random() % (PAGE * 2)];
                h.offset.store(pos as u64, Relaxed);
                fs.write(&h, &patch).unwrap();
                expected.resize(expected.len().max(pos + patch.len()), 0);
                expected[pos..pos + patch.len()].copy_from_slice(&patch);
            }
            assert!(
                fs.bytes("/home/sparse", 1000, false).unwrap() == expected,
                "edit {}",
                round
            );
            if round % 3 == 2 {
                fs.sync().unwrap();
                let loaded = Tree::load(4096).unwrap();
                assert!(
                    loaded.bytes("/home/sparse", 1000, false).unwrap() == expected,
                    "commit {}",
                    round
                );
            }
        }
    }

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
