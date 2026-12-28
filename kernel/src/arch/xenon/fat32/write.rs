//! Only the second, explicitly provisioned KUI_DATA partition is writable.
//! All sector numbers below are relative to that partition. See xenon_data.py.
use super::{
    le,
    names::{short_name, LongName},
    word, Media, Result, Sector, MAX_FILE,
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec::Vec,
};

const START: u32 = 262144;
const SIZE: u32 = 131072;
const FAT: u32 = 64;
const FAT_LEN: u32 = 1008;
const ROOT: u32 = FAT + FAT_LEN * 2;
const ROOT_LEN: u32 = 16;
const FIRST: u32 = ROOT_LEN + 2;
const LIMIT: u32 = SIZE - ROOT + 2;
const END: u32 = 0x0fff_ffff;
const HEADER: u32 = 9;
const LOG: u32 = 16;
const MAX_PAGES: usize = 40;
const UNKNOWN: &str = "No provisioned KUI_DATA partition. Use the new Xbox USB image.";
const DAMAGED: &str = "Unsafe data volume. Check the disk on a PC.";
const RECOVER: &str = "Unfinished write. Run use data to recover before continuing.";
const BAD_LOG: &str = "Damaged recovery log. Stop using this disk.";
const CHANGED: &str = "Disk changed. Cancelled.";
const FULL: &str = "No free space for a safe copy";
const VERIFY: &str = "USB write verification failed";

fn put(b: &mut [u8], offset: usize, n: u32) {
    b[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
}

fn crc(bytes: &[u8]) -> u32 {
    let mut value = !0u32;
    for &b in bytes {
        value ^= u32::from(b);
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(value & 1));
        }
    }
    !value
}

pub struct Data<'a> {
    disk: &'a mut dyn Media,
    id: u32,
}

impl Media for Data<'_> {
    fn sectors(&self) -> u32 {
        SIZE
    }
    fn read(&mut self, page: u32, bytes: &mut Sector) -> Result<()> {
        if page >= SIZE {
            return Err(DAMAGED);
        }
        self.disk.read(START + page, bytes)
    }
}

impl<'a> Data<'a> {
    pub fn open(disk: &'a mut dyn Media, recover: bool) -> Result<Self> {
        if disk.sectors() < START + SIZE {
            return Err(UNKNOWN);
        }
        let mut m = [0; 512];
        disk.read(0, &mut m)?;
        if m[510..] != [0x55, 0xaa]
            || m[446] != 0x80
            || m[462] != 0
            || m[450] != 12
            || le(&m, 454) != 2048
            || le(&m, 458) != START - 2048
            || m[466] != 12
            || le(&m, 470) != START
            || le(&m, 474) != SIZE
            || m[478..510].iter().any(|&b| b != 0)
        {
            return Err(UNKNOWN);
        }
        let mut this = Self { disk, id: 0 };
        let b = this.page(0)?;
        let marker = this.page(8)?;
        if &marker[..8] != b"KUIDATA1"
            || marker[8..12] != b[67..71]
            || &b[71..82] != b"KUI_DATA   "
            || b[510..] != [0x55, 0xaa]
            || word(&b, 11) != 512
            || b[13] != 1
            || word(&b, 14) != FAT as u16
            || b[16] != 2
            || le(&b, 28) != START
            || le(&b, 32) != SIZE
            || le(&b, 36) != FAT_LEN
            || le(&b, 40) != 0
            || le(&b, 44) != 2
            || word(&b, 48) != 1
            || word(&b, 50) != 6
            || word(&b, 17) != 0
            || word(&b, 19) != 0
            || word(&b, 22) != 0
            || this.page(6)? != b
        {
            return Err(UNKNOWN);
        }
        this.id = le(&b, 67);
        let header = this.page(HEADER)?;
        if header != [0; 512] {
            if !recover {
                return Err(RECOVER);
            }
            this.replay(&header)?;
        }
        Ok(this)
    }

    fn page(&mut self, page: u32) -> Result<Sector> {
        let mut data = [0; 512];
        self.read(page, &mut data)?;
        Ok(data)
    }

    fn store(&mut self, page: u32, sector: &Sector) -> Result<()> {
        if page >= SIZE || (page < FAT && !matches!(page, 1 | 7 | HEADER | 16..=55)) {
            return Err(DAMAGED);
        }
        self.disk.write(START + page, sector)
    }

    // Redo only after checking the complete log, including every destination.
    // If a replay is interrupted the same record remains valid on the next mount.
    fn replay(&mut self, header: &Sector) -> Result<()> {
        let count = le(header, 12) as usize;
        if &header[..8] != b"KUIREDO1"
            || le(header, 8) != self.id
            || !(1..=MAX_PAGES).contains(&count)
            || le(header, 508) != crc(&header[..508])
        {
            return Err(BAD_LOG);
        }
        let mut pages = BTreeMap::new();
        for i in 0..count {
            let at = 16 + i * 12;
            let dest = le(header, at);
            if !(matches!(dest, 1 | 7) || (FAT..ROOT + ROOT_LEN).contains(&dest))
                || pages.contains_key(&dest)
            {
                return Err(BAD_LOG);
            }
            let value = self.page(LOG + i as u32)?;
            let current = self.page(dest)?;
            if crc(&value) != le(header, at + 8)
                || (current != value && crc(&current) != le(header, at + 4))
            {
                return Err(BAD_LOG);
            }
            pages.insert(dest, value);
        }
        self.disk.flush()?;
        for (&dest, bytes) in &pages {
            self.store(dest, bytes)?;
        }
        self.disk.flush()?;
        for (dest, bytes) in pages {
            if self.page(dest)? != bytes {
                return Err(VERIFY);
            }
        }
        self.store(HEADER, &[0; 512])?;
        self.disk.flush()?;
        if self.page(HEADER)? != [0; 512] {
            return Err(VERIFY);
        }
        Ok(())
    }
}

struct Patch {
    before: Sector,
    after: Sector,
}

pub struct Plan {
    id: u32,
    root_crc: u32,
    changes: BTreeMap<u32, Patch>,
    payload: Vec<(u32, Sector)>,
    pub confirmation: Option<String>,
}

impl Plan {
    fn change(&mut self, page: u32, before: Sector, after: Sector) {
        if before != after {
            self.changes.insert(page, Patch { before, after });
        }
    }

    pub fn commit(self, disk: &mut dyn Media) -> Result<()> {
        let mut data = Data::open(disk, false)?;
        if self.id != data.id || crc(&data.root()?) != self.root_crc {
            return Err(CHANGED);
        }
        if self.changes.is_empty() || self.changes.len() > MAX_PAGES {
            return Err("Change exceeds journal capacity");
        }
        let mut header = [0; 512];
        header[..8].copy_from_slice(b"KUIREDO1");
        put(&mut header, 8, self.id);
        put(&mut header, 12, self.changes.len() as u32);
        for (i, (&page, patch)) in self.changes.iter().enumerate() {
            if data.page(page)? != patch.before {
                return Err(CHANGED);
            }
            put(&mut header, 16 + i * 12, page);
            put(&mut header, 20 + i * 12, crc(&patch.before));
            put(&mut header, 24 + i * 12, crc(&patch.after));
        }
        let sum = crc(&header[..508]);
        put(&mut header, 508, sum);
        // Refuse drives that cannot establish a durability barrier. Until the
        // header commits only free clusters and unused log slots are touched.
        data.disk.flush()?;
        for (page, bytes) in &self.payload {
            data.store(*page, bytes)?;
        }
        for (i, patch) in self.changes.values().enumerate() {
            data.store(LOG + i as u32, &patch.after)?;
        }
        data.disk.flush()?;
        for (page, bytes) in self.payload {
            if data.page(page)? != bytes {
                return Err(VERIFY);
            }
        }
        for (i, patch) in self.changes.values().enumerate() {
            if data.page(LOG + i as u32)? != patch.after {
                return Err(VERIFY);
            }
        }
        data.store(HEADER, &header).map_err(|_| RECOVER)?;
        data.disk.flush().map_err(|_| RECOVER)?;
        if data.page(HEADER).map_err(|_| RECOVER)? != header {
            return Err(RECOVER);
        }
        data.replay(&header).map_err(|_| RECOVER)
    }
}

pub enum Action<'a> {
    Create,
    Write(&'a [u8]),
    Rename(&'a str),
    Delete,
}

struct File {
    name: String,
    alias: String,
    first: usize,
    last: usize,
    chain: Vec<u32>,
    size: u32,
}

fn valid_name(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.eq_ignore_ascii_case("kui_data")
        || name.len() > 80
        || name.starts_with(' ')
        || name.ends_with([' ', '.'])
        || name
            .bytes()
            .any(|b| !(32..=126).contains(&b) || b"\\/:*?\"<>|".contains(&b))
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
    {
        return Err("Use a simple ASCII filename up to 80 characters, without a path");
    }
    Ok(())
}

#[derive(Default)]
struct Table(BTreeMap<u32, Sector>);

impl Table {
    fn get(&mut self, data: &mut Data<'_>, cluster: u32) -> Result<u32> {
        let page = FAT + cluster / 128;
        if let alloc::collections::btree_map::Entry::Vacant(e) = self.0.entry(page) {
            let value = data.page(page)?;
            if data.page(page + FAT_LEN)? != value {
                return Err(DAMAGED);
            }
            e.insert(value);
        }
        Ok(le(&self.0[&page], (cluster % 128) as usize * 4) & END)
    }

    fn update(&self, plan: &mut Plan, cluster: u32, value: u32) {
        let page = FAT + cluster / 128;
        let at = (cluster % 128) as usize * 4;
        for dest in [page, page + FAT_LEN] {
            let patch = plan.changes.entry(dest).or_insert_with(|| Patch {
                before: self.0[&page],
                after: self.0[&page],
            });
            let high = le(&patch.before, at) & !END;
            put(&mut patch.after, at, high | value);
        }
    }
}

impl Data<'_> {
    fn root(&mut self) -> Result<Vec<u8>> {
        let mut root = Vec::with_capacity(ROOT_LEN as usize * 512);
        for i in ROOT..ROOT + ROOT_LEN {
            root.extend_from_slice(&self.page(i)?);
        }
        Ok(root)
    }

    // Check all live references before treating any cluster as free. Refuse
    // subdirectories rather than guessing what their unseen entries own.
    fn files(&mut self, root: &[u8], table: &mut Table) -> Result<Vec<File>> {
        if table.get(self, 0)? != 0xffffff8
            || table.get(self, 1)? < 0xffffff8
            || &root[..11] != b"KUI_DATA   "
            || root[11] != 8
        {
            return Err(DAMAGED);
        }
        for c in 2..FIRST {
            if table.get(self, c)? != if c + 1 == FIRST { END } else { c + 1 } {
                return Err(DAMAGED);
            }
        }
        let mut used = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut files = Vec::new();
        let mut long = LongName::<7>::default();
        let mut slots = 0;
        for (i, row) in root.chunks_exact(32).enumerate().skip(1) {
            if row[0] == 0 {
                if root[i * 32..].iter().any(|&b| b != 0) {
                    return Err(DAMAGED);
                }
                break;
            }
            if row[0] == 0xe5 {
                if slots != 0 {
                    return Err(DAMAGED);
                }
                continue;
            }
            if row[11] == 15 {
                if (row[0] & 64 != 0) != (slots == 0) {
                    return Err(DAMAGED);
                }
                slots += 1;
                long.part(row);
                continue;
            }
            if row[11] & !0x20 != 0 {
                return Err("Only ordinary files are supported on KUI_DATA");
            }
            let alias = short_name(row).ok_or(DAMAGED)?;
            if row[0] == b'.' || row[0] == b' ' || row[..11].contains(&b'.') {
                return Err(DAMAGED);
            }
            valid_name(&alias)?;
            let name = if slots == 0 {
                alias.clone()
            } else {
                core::mem::take(&mut long).finish(row).ok_or(DAMAGED)?
            };
            valid_name(&name)?;
            if !names.insert(alias.clone())
                || (!alias.eq_ignore_ascii_case(&name) && !names.insert(name.to_ascii_lowercase()))
            {
                return Err(DAMAGED);
            }
            let size = le(row, 28);
            if size as usize > MAX_FILE {
                return Err("KUI_DATA contains a file over 64 KiB");
            }
            let mut c = (u32::from(word(row, 20)) << 16) | u32::from(word(row, 26));
            let mut chain = Vec::new();
            for _ in 0..size.div_ceil(512) {
                if !(FIRST..LIMIT).contains(&c) || !used.insert(c) {
                    return Err(DAMAGED);
                }
                chain.push(c);
                c = table.get(self, c)?;
            }
            if (size == 0 && c != 0) || (size != 0 && c < 0xffffff8) {
                return Err(DAMAGED);
            }
            files.push(File {
                name,
                alias,
                first: i - slots,
                last: i,
                chain,
                size,
            });
            slots = 0;
        }
        if slots != 0 {
            return Err(DAMAGED);
        }
        Ok(files)
    }

    pub fn plan(&mut self, name: &str, action: Action<'_>) -> Result<Plan> {
        valid_name(name)?;
        let mut root = self.root()?;
        let mut table = Table::default();
        let files = self.files(&root, &mut table)?;
        let find = |s: &str| {
            files
                .iter()
                .find(|f| f.name.eq_ignore_ascii_case(s) || f.alias.eq_ignore_ascii_case(s))
        };
        let old = find(name);
        let mut plan = Plan {
            id: self.id,
            root_crc: crc(&root),
            changes: BTreeMap::new(),
            payload: Vec::new(),
            confirmation: None,
        };
        let before = root.clone();
        let mut entry = [0; 32];
        entry[11] = 0x20;
        if let Some(f) = old {
            entry.copy_from_slice(&root[f.last * 32..][..32]);
        }
        // FAT requires a valid modification date. Xenon has uptime only,
        // so use the FAT epoch (1980-01-01) to indicate unknown wall time.
        // Renames keep all existing timestamps.
        if matches!(action, Action::Create | Action::Write(_)) {
            entry[22..26].copy_from_slice(&[0, 0, 0x21, 0]);
        }
        match action {
            Action::Create if old.is_some() => return Err("File already exists"),
            Action::Rename(new) => {
                valid_name(new)?;
                if find(new).is_some() {
                    return Err("Destination already exists");
                }
            }
            Action::Write(bytes) => {
                if bytes.len() > MAX_FILE {
                    return Err("File exceeds 64 KiB");
                }
                if let Some(f) = old {
                    plan.confirmation = Some(format!("Replace {} ({} bytes)?", f.name, f.size));
                }
                // Keep every old cluster intact until the redo record is durable.
                let mut cursor = FIRST;
                let mut chain = Vec::new();
                for chunk in bytes.chunks(512) {
                    while cursor < LIMIT && table.get(self, cursor)? != 0 {
                        cursor += 1;
                    }
                    if cursor == LIMIT {
                        return Err(FULL);
                    }
                    let mut block = [0; 512];
                    block[..chunk.len()].copy_from_slice(chunk);
                    plan.payload.push((ROOT + cursor - 2, block));
                    chain.push(cursor);
                    cursor += 1;
                }
                for (i, &c) in chain.iter().enumerate() {
                    table.update(&mut plan, c, chain.get(i + 1).copied().unwrap_or(END));
                }
                let c = chain.first().copied().unwrap_or(0);
                entry[20..22].copy_from_slice(&((c >> 16) as u16).to_le_bytes());
                entry[26..28].copy_from_slice(&(c as u16).to_le_bytes());
                put(&mut entry, 28, bytes.len() as u32);
                entry[11] |= 0x20;
            }
            Action::Delete => {
                let f = old.ok_or("File not found")?;
                plan.confirmation = Some(format!("Delete {} ({} bytes)?", f.name, f.size));
            }
            Action::Create => {}
        }
        if matches!(action, Action::Delete | Action::Rename(_)) {
            let f = old.ok_or("File not found")?;
            for slot in f.first..=f.last {
                root[slot * 32] = 0xe5;
            }
        }
        if let Action::Rename(new) = action {
            insert(&mut root, new, entry, &files)?;
        } else if !matches!(action, Action::Delete) {
            if let Some(f) = old {
                root[f.last * 32..][..32].copy_from_slice(&entry);
            } else {
                insert(&mut root, name, entry, &files)?;
            }
        }
        if !matches!(action, Action::Rename(_)) {
            let freed = old.map_or(&[][..], |f| f.chain.as_slice());
            for &c in freed {
                table.update(&mut plan, c, 0);
            }
            let delta = freed.len() as i32 - plan.payload.len() as i32;
            for page in [1, 7] {
                let info = self.page(page)?;
                if le(&info, 0) != 0x41615252
                    || le(&info, 484) != 0x61417272
                    || le(&info, 508) != 0xaa550000
                {
                    return Err(DAMAGED);
                }
                let mut after = info;
                let count = le(&info, 488);
                if count != u32::MAX {
                    if count < plan.payload.len() as u32 {
                        return Err(FULL);
                    }
                    let new = count.checked_add_signed(delta).ok_or(FULL)?;
                    if count > LIMIT - FIRST || new > LIMIT - FIRST {
                        return Err(DAMAGED);
                    }
                    put(&mut after, 488, new);
                }
                put(&mut after, 492, u32::MAX);
                plan.change(page, info, after);
            }
        }
        for (i, (a, b)) in before
            .chunks_exact(512)
            .zip(root.chunks_exact(512))
            .enumerate()
        {
            plan.change(
                ROOT + i as u32,
                a.try_into().unwrap(),
                b.try_into().unwrap(),
            );
        }
        if plan.changes.is_empty() {
            return Err("No change");
        }
        if plan.changes.len() > MAX_PAGES {
            return Err("File is too fragmented for safe editing");
        }
        Ok(plan)
    }
}

// A VFAT chain preserves case and spaces. Use distinct, stable DOS aliases
// for long names and avoid collisions with either spelling of existing files.
fn insert(root: &mut [u8], name: &str, mut entry: [u8; 32], files: &[File]) -> Result<()> {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let simple = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    };
    entry[..11].fill(b' ');
    entry[12] = 0;
    if !stem.is_empty() && stem.len() <= 8 && ext.len() <= 3 && simple(stem) && simple(ext) {
        entry[..stem.len()].copy_from_slice(stem.as_bytes());
        entry[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
        entry[..11].make_ascii_uppercase();
    } else {
        for (dst, b) in entry[8..11]
            .iter_mut()
            .zip(ext.bytes().filter(u8::is_ascii_alphanumeric))
        {
            *dst = b.to_ascii_uppercase();
        }
        for n in 1..=1024 {
            entry[..8].copy_from_slice(format!("KUI{n:05}").as_bytes());
            let alias = short_name(&entry).ok_or(DAMAGED)?;
            if !files
                .iter()
                .any(|f| f.alias == alias || f.name.eq_ignore_ascii_case(&alias))
            {
                break;
            }
        }
    }
    let slots = if short_name(&entry).as_deref() == Some(name) {
        entry[12] = 0x18;
        0
    } else {
        name.len().div_ceil(13)
    };
    let start = (1..=root.len() / 32 - (slots + 1))
        .find(|&i| (i..=i + slots).all(|j| matches!(root[j * 32], 0 | 0xe5)))
        .ok_or("No room for another name in KUI_DATA")?;
    let checksum = entry[..11]
        .iter()
        .fold(0u8, |v, &b| v.rotate_right(1).wrapping_add(b));
    for j in 0..slots {
        let part = slots - j;
        let row = &mut root[(start + j) * 32..][..32];
        row.fill(0);
        row[0] = part as u8 | if j == 0 { 64 } else { 0 };
        row[11] = 15;
        row[13] = checksum;
        for (k, at) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]
            .into_iter()
            .enumerate()
        {
            let index = (part - 1) * 13 + k;
            let value = if index == name.len() {
                0
            } else {
                name.as_bytes().get(index).map_or(0xffff, |&b| u16::from(b))
            };
            row[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
    root[(start + slots) * 32..][..32].copy_from_slice(&entry);
    Ok(())
}
