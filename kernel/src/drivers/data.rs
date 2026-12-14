//! Read-only ISO9660 volumes on ATAPI or read-only block media.

use alloc::string::String;
use alloc::vec::Vec;

use crate::arch::{
    pic_pit,
    port::{inb, inw, outb, outw},
};
use crate::drivers::pci::PciDevice;

const SECTOR_SIZE: usize = 2048;
const IDENTIFY_WORDS: usize = 256;

const DATA: u16 = 0x1f0;
const ERROR_FEATURES: u16 = 0x1f1;
const SECTOR_COUNT: u16 = 0x1f2;
const LBA_LOW: u16 = 0x1f3;
const LBA_MID: u16 = 0x1f4;
const LBA_HIGH: u16 = 0x1f5;
const DEVICE: u16 = 0x1f6;
const STATUS_COMMAND: u16 = 0x1f7;
const ALT_STATUS_CONTROL: u16 = 0x3f6;

const PRIMARY_MASTER: u8 = 0xa0;
const PACKET: u8 = 0xa0;
const IDENTIFY_PACKET: u8 = 0xa1;

const BUSY: u8 = 0x80;
const DATA_READY: u8 = 0x08;
const DEVICE_ERROR: u8 = 0x21;

const SENSE_UNIT_ATTENTION: u8 = 0x06;
const EXPECTED_SERIAL: &str = "kui-data";

const MAX_DRQ_CHUNKS: usize = 64;
const PVD_START_LBA: u32 = 16;
const MAX_VD_SCAN: u32 = 16;
const MAX_ROOT_DIR_BYTES: usize = 32 * 1024;
const MAX_FILES: usize = 64;
const MAX_NAME_LEN: usize = 64;
const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Volume {
    pub id: String,
    pub names: Vec<String>,
    files: Vec<FileEntry>,
    directories: Vec<String>,
}

#[derive(Debug, Clone)]
struct FileEntry {
    name: String,
    bytes: Result<Vec<u8>, &'static str>,
}

impl Volume {
    pub fn list(&self, dir: &str) -> Result<Vec<String>, &'static str> {
        if !dir.is_empty() && !self.directories.iter().any(|d| d == dir) {
            return Err("No such directory");
        }
        let mut children = Vec::new();
        for (path, folder) in self
            .directories
            .iter()
            .map(|s| (s.as_str(), true))
            .chain(self.entries().map(|s| (s, false)))
        {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            if parent == dir {
                children.push(if folder {
                    alloc::format!("{name}/")
                } else {
                    String::from(name)
                })
            }
        }
        children.sort();
        Ok(children)
    }

    pub fn directories(&self) -> impl Iterator<Item = &str> {
        self.directories.iter().map(String::as_str)
    }
    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|entry| entry.name.as_str())
    }

    fn lookup(&self, name: &str) -> Result<&FileEntry, &'static str> {
        self.files
            .iter()
            .find(|entry| entry.name == name)
            .ok_or("Data file not found")
    }

    pub fn grant(&'static self, path: &str) -> Result<crate::vfs::File, &'static str> {
        let name = path
            .strip_prefix(crate::vfs::DATA_ROOT)
            .ok_or("Use /linux /data/filename")?;
        let entry = self.lookup(name)?;
        Ok(crate::vfs::File {
            name: &entry.name,
            bytes: entry.bytes.as_deref().map_err(|&e| e)?,
        })
    }

    pub fn read(&self, name: &str) -> Result<String, &'static str> {
        let bytes = self.lookup(name)?.bytes.as_deref().map_err(|&e| e)?;
        if bytes.contains(&0) {
            return Err("Data file contains binary data");
        }
        core::str::from_utf8(bytes)
            .map(String::from)
            .map_err(|_| "Data file is not valid UTF-8")
    }
}

pub fn mount(pci: &[PciDevice]) -> Result<&'static Volume, &'static str> {
    #[cfg(feature = "wifi-probe")]
    if crate::wifi_lab() {
        return Err("data disk offline in radio lab");
    }
    static DISK: spin::Once<Result<Volume, &'static str>> = spin::Once::new();
    DISK.call_once(|| load(pci)).as_ref().map_err(|&e| e)
}

static BLOCK_VOLUME: spin::Mutex<Option<Volume>> = spin::Mutex::new(None);
fn is_data(pvd: &[u8]) -> bool {
    pvd.get(574..702)
        .is_some_and(|id| core::str::from_utf8(id).ok().map(str::trim) == Some("KUI-DATA"))
}
// Probe only explicitly read-only disks. The ISO application identifier
// distinguishes user imports from unrelated devices or the system CD.
pub(super) fn stage_iso(sectors: u64, mut read: impl FnMut(u64, &mut [u8]) -> bool) -> bool {
    let count = (sectors / 4).min(u32::MAX as u64) as u32;
    let mut pvd = [0; SECTOR_SIZE];
    if count <= PVD_START_LBA
        || !read(PVD_START_LBA as u64 * 4, &mut pvd)
        || &pvd[..7] != b"\x01CD001\x01"
        || !is_data(&pvd)
    {
        return false;
    }
    if BLOCK_VOLUME.lock().is_none() {
        if let Ok(volume) = parse_volume(Some(count), |lba, sector| {
            if lba < count && read(lba as u64 * 4, sector) {
                Ok(())
            } else {
                Err("ISO block read failed")
            }
        }) {
            *BLOCK_VOLUME.lock() = Some(volume);
            crate::serial_println!("[data] read-only block ISO mounted");
        }
    }
    true
}

fn load(pci: &[PciDevice]) -> Result<Volume, &'static str> {
    if let Some(volume) = BLOCK_VOLUME.lock().take() {
        return Ok(volume);
    }
    let mut drive = AtapiDrive::probe(pci)?;
    drive.prepare_ready()?;
    let media_sectors = drive.read_capacity().ok();
    parse_volume(media_sectors, |lba, sector| {
        drive.read_sector(lba, sector)?;
        if sector[0] == 1
            && (16..32).contains(&lba)
            && &sector[1..6] == b"CD001"
            && !drive.legacy_tag
            && !is_data(sector)
        {
            return Err("Missing kui data marker");
        }
        Ok(())
    })
}

struct AtapiDrive {
    legacy_tag: bool,
}

enum PacketError {
    CheckCondition(u8),
    Transport(&'static str),
}

impl PacketError {
    fn as_str(self) -> &'static str {
        match self {
            Self::CheckCondition(0x02) => "ATAPI media not ready",
            Self::CheckCondition(0x05) => "ATAPI illegal request",
            Self::CheckCondition(SENSE_UNIT_ATTENTION) => "ATAPI unit attention",
            Self::CheckCondition(_) => "ATAPI device error",
            Self::Transport(msg) => msg,
        }
    }
}

impl AtapiDrive {
    fn probe(pci: &[PciDevice]) -> Result<Self, &'static str> {
        let compatible = pci.iter().any(|device| {
            device.class_code == 1
                && device.subclass == 1
                && device.prog_if & 1 == 0
                && device.read32(0x04) & 1 != 0
        });
        if !compatible {
            return Err("IDE controller not found");
        }

        unsafe {
            outb(DEVICE, PRIMARY_MASTER);
            settle();
            outb(ALT_STATUS_CONTROL, 0x02); // Poll instead of using IRQ14.
        }
        wait_not_busy()?;

        unsafe {
            outb(ERROR_FEATURES, 0);
            outb(SECTOR_COUNT, 0);
            outb(LBA_LOW, 0);
            outb(LBA_MID, 0);
            outb(LBA_HIGH, 0);
            outb(STATUS_COMMAND, IDENTIFY_PACKET);
        }
        settle();
        wait_identify_drq()?;

        let mut words = [0u16; IDENTIFY_WORDS];
        for word in &mut words {
            *word = unsafe { inw(DATA) };
        }
        settle();
        let _ = unsafe { inb(STATUS_COMMAND) };
        wait_idle(true)?;

        let is_atapi = (words[0] & 0xc000) == 0x8000;
        let is_cdrom = ((words[0] >> 8) & 0x1f) == 0x05;
        let packet_12 = (words[0] & 0x03) == 0;
        if !is_atapi || !is_cdrom || !packet_12 {
            return Err("Unsupported ATAPI data device");
        }

        let mut serial = [0u8; 20];
        for (bytes, word) in serial.chunks_exact_mut(2).zip(&words[10..20]) {
            bytes.copy_from_slice(&word.to_be_bytes());
        }
        Ok(Self {
            legacy_tag: core::str::from_utf8(&serial).ok().map(str::trim) == Some(EXPECTED_SERIAL),
        })
    }

    fn prepare_ready(&mut self) -> Result<(), &'static str> {
        let packet = [0u8; 12]; // TEST UNIT READY
        for _ in 0..4 {
            match self.send_packet(&packet, &mut []) {
                Ok(_) => return Ok(()),
                Err(PacketError::CheckCondition(SENSE_UNIT_ATTENTION)) => {
                    let _ = self.request_sense();
                }
                Err(err) => return Err(err.as_str()),
            }
        }
        Err("Data disk not ready")
    }

    fn request_sense(&mut self) -> Result<[u8; 18], &'static str> {
        let packet = [0x03, 0, 0, 0, 18, 0, 0, 0, 0, 0, 0, 0];
        let mut sense = [0u8; 18];
        self.send_packet(&packet, &mut sense)
            .map_err(PacketError::as_str)?;
        Ok(sense)
    }

    fn read_capacity(&mut self) -> Result<u32, &'static str> {
        let packet = [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut buf = [0u8; 8];
        for attempt in 0..2 {
            match self.send_packet(&packet, &mut buf) {
                Ok(n) if n == buf.len() => {
                    let last_lba = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    let block_size = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
                    if block_size as usize != SECTOR_SIZE {
                        return Err("Unsupported ATAPI block size");
                    }
                    return last_lba.checked_add(1).ok_or("ATAPI volume too large");
                }
                Ok(_) => return Err("Short ATAPI capacity response"),
                Err(PacketError::CheckCondition(SENSE_UNIT_ATTENTION)) if attempt == 0 => {
                    let _ = self.request_sense();
                }
                Err(err) => return Err(err.as_str()),
            }
        }
        Err("ATAPI capacity check failed")
    }

    fn read_sector(
        &mut self,
        lba: u32,
        sector: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), &'static str> {
        let packet = [
            0x28, // READ (10)
            0,
            (lba >> 24) as u8,
            (lba >> 16) as u8,
            (lba >> 8) as u8,
            lba as u8,
            0,
            0,
            1, // 1 sector (2048 bytes)
            0,
            0,
            0,
        ];
        for attempt in 0..2 {
            match self.send_packet(&packet, sector) {
                Ok(n) if n == SECTOR_SIZE => return Ok(()),
                Ok(_) => return Err("Short ATAPI sector read"),
                Err(PacketError::CheckCondition(SENSE_UNIT_ATTENTION)) if attempt == 0 => {
                    let _ = self.request_sense();
                }
                Err(err) => return Err(err.as_str()),
            }
        }
        Err("ATAPI sector read failed")
    }

    fn send_packet(&mut self, packet: &[u8; 12], out: &mut [u8]) -> Result<usize, PacketError> {
        unsafe {
            outb(DEVICE, PRIMARY_MASTER);
            settle();
            outb(ALT_STATUS_CONTROL, 0x02);
        }
        wait_idle(false).map_err(PacketError::Transport)?;

        let limit = out.len().min(0xfffe) as u16;
        unsafe {
            outb(ERROR_FEATURES, 0);
            outb(SECTOR_COUNT, 0);
            outb(LBA_LOW, 0);
            outb(LBA_MID, limit as u8);
            outb(LBA_HIGH, (limit >> 8) as u8);
            outb(STATUS_COMMAND, PACKET);
        }
        settle();
        wait_packet_phase()?;

        for pair in packet.chunks_exact(2) {
            unsafe { outw(DATA, u16::from_le_bytes([pair[0], pair[1]])) };
        }
        settle();

        let mut received = 0usize;
        for _ in 0..MAX_DRQ_CHUNKS {
            wait_not_busy().map_err(PacketError::Transport)?;
            let status = unsafe { inb(STATUS_COMMAND) };
            if status == 0 || status == 0xff {
                return Err(PacketError::Transport("Data disk absent"));
            }
            if status & DEVICE_ERROR != 0 {
                let sense = unsafe { inb(ERROR_FEATURES) } >> 4;
                return Err(PacketError::CheckCondition(sense));
            }
            if status & DATA_READY == 0 {
                return Ok(received);
            }
            let ireason = unsafe { inb(SECTOR_COUNT) };
            if ireason & 0x03 != 0x02 {
                return Err(PacketError::Transport("Unexpected ATAPI data phase"));
            }
            let chunk =
                usize::from(unsafe { inb(LBA_MID) }) | (usize::from(unsafe { inb(LBA_HIGH) }) << 8);
            if chunk == 0 {
                return Err(PacketError::Transport("Zero-length ATAPI transfer"));
            }
            let words = chunk.div_ceil(2);
            for word_index in 0..words {
                let bytes = unsafe { inw(DATA) }.to_le_bytes();
                let byte_pos = word_index * 2;
                for (offset, &byte) in bytes.iter().enumerate() {
                    if byte_pos + offset < chunk {
                        if received < out.len() {
                            out[received] = byte;
                        }
                        received = received.saturating_add(1);
                    }
                }
            }
            settle();
        }
        Err(PacketError::Transport(
            "ATAPI transfer exceeded chunk limit",
        ))
    }
}

fn settle() {
    for _ in 0..4 {
        unsafe { inb(ALT_STATUS_CONTROL) };
    }
}

fn timeout_ticks() -> u64 {
    u64::from(pic_pit::timer_hz().max(1))
}

fn wait_not_busy() -> Result<(), &'static str> {
    let start = pic_pit::ticks();
    let timeout = timeout_ticks();
    loop {
        let status = unsafe { inb(ALT_STATUS_CONTROL) };
        if status == 0xff {
            return Err("Data disk absent");
        }
        if status & BUSY == 0 {
            return Ok(());
        }
        if pic_pit::ticks().saturating_sub(start) >= timeout {
            return Err("ATAPI operation timed out");
        }
        core::hint::spin_loop();
    }
}

fn wait_identify_drq() -> Result<(), &'static str> {
    let start = pic_pit::ticks();
    let timeout = timeout_ticks();
    loop {
        let status = unsafe { inb(ALT_STATUS_CONTROL) };
        if status == 0 || status == 0xff {
            return Err("Data disk absent");
        }
        if status & BUSY == 0 {
            if status & DEVICE_ERROR != 0 {
                return Err("ATAPI identify failed");
            }
            if status & DATA_READY != 0 {
                return Ok(());
            }
        }
        if pic_pit::ticks().saturating_sub(start) >= timeout {
            return Err("ATAPI identify timed out");
        }
        core::hint::spin_loop();
    }
}

fn wait_idle(check_error: bool) -> Result<(), &'static str> {
    let start = pic_pit::ticks();
    let timeout = timeout_ticks();
    loop {
        let status = unsafe { inb(ALT_STATUS_CONTROL) };
        if status == 0xff {
            return Err("Data disk absent");
        }
        if status & BUSY == 0 {
            if check_error && status & DEVICE_ERROR != 0 {
                return Err("ATAPI device error");
            }
            if status & DATA_READY == 0 {
                return Ok(());
            }
        }
        if pic_pit::ticks().saturating_sub(start) >= timeout {
            return Err("ATAPI operation timed out");
        }
        core::hint::spin_loop();
    }
}

fn wait_packet_phase() -> Result<(), PacketError> {
    let start = pic_pit::ticks();
    let timeout = timeout_ticks();
    loop {
        let status = unsafe { inb(ALT_STATUS_CONTROL) };
        if status == 0 || status == 0xff {
            return Err(PacketError::Transport("Data disk absent"));
        }
        if status & BUSY == 0 {
            if status & DEVICE_ERROR != 0 {
                let sense = unsafe { inb(ERROR_FEATURES) } >> 4;
                return Err(PacketError::CheckCondition(sense));
            }
            if status & DATA_READY != 0 {
                let ireason = unsafe { inb(SECTOR_COUNT) };
                if ireason & 0x03 != 0x01 {
                    return Err(PacketError::Transport("Unexpected ATAPI command phase"));
                }
                return Ok(());
            }
        }
        if pic_pit::ticks().saturating_sub(start) >= timeout {
            return Err(PacketError::Transport("ATAPI packet phase timed out"));
        }
        core::hint::spin_loop();
    }
}

struct PendingFile {
    name: String,
    lba: u32,
    len: usize,
}

fn parse_volume<F>(media_sectors: Option<u32>, mut read_sector: F) -> Result<Volume, &'static str>
where
    F: FnMut(u32, &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str>,
{
    let mut pvd = [0u8; SECTOR_SIZE];
    let mut found_pvd = false;
    for offset in 0..MAX_VD_SCAN {
        let lba = PVD_START_LBA + offset;
        if media_sectors.is_some_and(|cap| lba >= cap) {
            break;
        }
        read_sector(lba, &mut pvd)?;
        if &pvd[1..6] != b"CD001" || pvd[6] != 1 {
            return Err("Invalid ISO9660 volume descriptor");
        }
        match pvd[0] {
            0x01 => {
                found_pvd = true;
                break;
            }
            0xff => break,
            _ => {}
        }
    }
    if !found_pvd {
        return Err("ISO9660 primary volume descriptor not found");
    }

    let id = parse_volume_id(&pvd[40..72])?;
    let volume_blocks = both_u32(&pvd[80..88])?;
    if volume_blocks <= PVD_START_LBA {
        return Err("Invalid ISO9660 volume size");
    }
    if media_sectors.is_some_and(|cap| volume_blocks > cap) {
        return Err("ISO9660 volume size exceeds media");
    }
    let block_size = both_u16(&pvd[128..132])?;
    if usize::from(block_size) != SECTOR_SIZE {
        return Err("Unsupported ISO9660 logical block size");
    }

    let root = &pvd[156..190];
    if root[0] < 34 || root[25] & 0x02 == 0 {
        return Err("Invalid ISO9660 root directory record");
    }
    let root_lba = both_u32(&root[2..10])?
        .checked_add(u32::from(root[1]))
        .ok_or("ISO9660 root LBA overflow")?;
    let root_len = usize::try_from(both_u32(&root[10..18])?).map_err(|_| "Invalid root length")?;
    if root_len == 0 || root_len > MAX_ROOT_DIR_BYTES {
        return Err("ISO9660 root directory exceeds size limit");
    }
    let root_sectors = u32::try_from(root_len.div_ceil(SECTOR_SIZE))
        .map_err(|_| "Invalid ISO9660 root directory sector count")?;
    if root_lba
        .checked_add(root_sectors)
        .is_none_or(|end| end > volume_blocks)
    {
        return Err("ISO9660 root directory out of bounds");
    }

    let mut pending = Vec::new();
    let mut total_bytes = 0usize;
    let mut directories = Vec::new();
    let mut visited = alloc::vec![root_lba];
    let mut todo = alloc::vec![(String::new(), root_lba, root_len)];
    while let Some((prefix, root_lba, root_len)) = todo.pop() {
        let root_sectors = root_len.div_ceil(SECTOR_SIZE) as u32;
        let mut remaining = root_len;
        let mut dir_sector = [0u8; SECTOR_SIZE];
        let mut ce_sector = [0u8; SECTOR_SIZE];

        for sector_index in 0..root_sectors {
            read_sector(root_lba + sector_index, &mut dir_sector)?;
            let limit = remaining.min(SECTOR_SIZE);
            let mut pos = 0usize;
            while pos < limit {
                let rec_len = usize::from(dir_sector[pos]);
                if rec_len == 0 {
                    break;
                }
                if rec_len < 34 || pos + rec_len > limit {
                    return Err("Corrupt ISO9660 directory record");
                }
                let rec = &dir_sector[pos..pos + rec_len];
                pos += rec_len;

                let id_len = usize::from(rec[32]);
                if id_len == 0 || 33 + id_len + usize::from(id_len % 2 == 0) > rec_len {
                    return Err("Corrupt ISO9660 file identifier");
                }
                let raw_id = &rec[33..33 + id_len];
                if raw_id == [0x00] || raw_id == [0x01] {
                    continue;
                }

                let flags = rec[25];
                if flags & 0x04 != 0 {
                    continue;
                }
                if flags & 0x80 != 0 {
                    return Err("Multi-extent ISO9660 files are unsupported");
                }
                if rec[26] != 0 || rec[27] != 0 {
                    return Err("Interleaved ISO9660 files are unsupported");
                }

                let lba = both_u32(&rec[2..10])?
                    .checked_add(u32::from(rec[1]))
                    .ok_or("ISO9660 file LBA overflow")?;
                let len = usize::try_from(both_u32(&rec[10..18])?)
                    .map_err(|_| "ISO9660 file length overflow")?;

                let su_start = 33 + id_len + usize::from(id_len % 2 == 0);
                let name = resolve_name(
                    raw_id,
                    &rec[su_start..rec_len],
                    volume_blocks,
                    &mut ce_sector,
                    &mut read_sector,
                )?;
                if !is_supported_file_name(&name) {
                    continue;
                }

                let name = if prefix.is_empty() {
                    name
                } else {
                    alloc::format!("{prefix}/{name}")
                };
                if pending.len() + directories.len() >= MAX_FILES
                    || name.len() > 249
                    || directories.contains(&name)
                {
                    return Err("Invalid ISO9660 directory tree");
                }
                if flags & 2 != 0 {
                    if len == 0
                        || len > MAX_ROOT_DIR_BYTES
                        || visited.contains(&lba)
                        || lba
                            .checked_add(len.div_ceil(SECTOR_SIZE) as u32)
                            .is_none_or(|end| end > volume_blocks)
                        || pending.iter().any(|f: &PendingFile| f.name == name)
                    {
                        return Err("Invalid ISO9660 subdirectory");
                    }
                    visited.push(lba);
                    directories.push(name.clone());
                    todo.push((name, lba, len));
                    continue;
                }
                if len <= MAX_FILE_BYTES {
                    total_bytes = total_bytes
                        .checked_add(len)
                        .filter(|&sum| sum <= MAX_TOTAL_BYTES)
                        .ok_or("Data disk exceeds total size limit")?;
                    if len > 0 {
                        let file_sectors = u32::try_from(len.div_ceil(SECTOR_SIZE))
                            .map_err(|_| "ISO9660 file sector count overflow")?;
                        if lba
                            .checked_add(file_sectors)
                            .is_none_or(|end| end > volume_blocks)
                        {
                            return Err("ISO9660 file extent out of bounds");
                        }
                    }
                }
                if pending.iter().any(|file: &PendingFile| file.name == name) {
                    return Err("Duplicate ISO9660 file name");
                }
                pending.push(PendingFile { name, lba, len });
            }
            remaining = remaining.saturating_sub(SECTOR_SIZE);
        }
    }
    pending.sort_by(|a, b| a.name.cmp(&b.name));

    let mut names = Vec::with_capacity(pending.len());
    let mut files = Vec::with_capacity(pending.len());
    let mut data_sector = [0u8; SECTOR_SIZE];

    for file in pending {
        let bytes = if file.len > MAX_FILE_BYTES {
            Err("Data file exceeds 1 MiB limit")
        } else {
            let mut buf = Vec::with_capacity(file.len);
            let sectors = file.len.div_ceil(SECTOR_SIZE);
            for offset in 0..sectors {
                read_sector(file.lba + offset as u32, &mut data_sector)?;
                let take = (file.len - buf.len()).min(SECTOR_SIZE);
                buf.extend_from_slice(&data_sector[..take]);
            }
            Ok(buf)
        };
        // Only the viewer picker is restricted to these two formats.
        if !file.name.contains('/') && (file.name.ends_with(".log") || file.name.ends_with(".csv"))
        {
            names.push(file.name.clone());
        }
        files.push(FileEntry {
            name: file.name,
            bytes,
        });
    }

    Ok(Volume {
        id,
        names,
        files,
        directories,
    })
}

fn parse_volume_id(raw: &[u8]) -> Result<String, &'static str> {
    let trimmed = trim_ascii_spaces(raw);
    if trimmed.is_empty() {
        return Err("ISO9660 volume ID missing");
    }
    if trimmed.len() != 32 || !trimmed.iter().all(u8::is_ascii_hexdigit) {
        return Err("ISO9660 volume ID must be 32 hex digits");
    }
    core::str::from_utf8(trimmed)
        .map(String::from)
        .map_err(|_| "ISO9660 volume ID is not valid ASCII")
}

fn is_supported_file_name(name: &str) -> bool {
    (1..=MAX_NAME_LEN).contains(&name.len())
        && !matches!(name, "." | "..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn trim_ascii_spaces(mut bytes: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = bytes.split_first() {
        if first == b' ' {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = bytes.split_last() {
        if last == b' ' {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn both_u16(bytes: &[u8]) -> Result<u16, &'static str> {
    if bytes.len() != 4 {
        return Err("Corrupt ISO9660 u16 field");
    }
    let le = u16::from_le_bytes([bytes[0], bytes[1]]);
    let be = u16::from_be_bytes([bytes[2], bytes[3]]);
    if le != be {
        return Err("Inconsistent ISO9660 u16 field");
    }
    Ok(le)
}

fn both_u32(bytes: &[u8]) -> Result<u32, &'static str> {
    if bytes.len() != 8 {
        return Err("Corrupt ISO9660 u32 field");
    }
    let le = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let be = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if le != be {
        return Err("Inconsistent ISO9660 u32 field");
    }
    Ok(le)
}

struct Continuation {
    lba: u32,
    offset: usize,
    len: usize,
}

fn resolve_name<F>(
    raw_id: &[u8],
    system_use: &[u8],
    volume_blocks: u32,
    ce_sector: &mut [u8; SECTOR_SIZE],
    read_sector: &mut F,
) -> Result<String, &'static str>
where
    F: FnMut(u32, &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str>,
{
    let mut rr_bytes = Vec::new();
    let (mut continued, ce) = scan_system_use(system_use, &mut rr_bytes)?;

    if (rr_bytes.is_empty() || continued) && ce.is_some() {
        if let Some(ce) = ce {
            if ce.lba < volume_blocks
                && ce.len > 0
                && ce
                    .offset
                    .checked_add(ce.len)
                    .is_some_and(|end| end <= SECTOR_SIZE)
            {
                read_sector(ce.lba, ce_sector)?;
                let (next_continued, _) =
                    scan_system_use(&ce_sector[ce.offset..ce.offset + ce.len], &mut rr_bytes)?;
                continued = next_continued;
            }
        }
    }

    if !rr_bytes.is_empty() && !continued {
        let name = core::str::from_utf8(&rr_bytes)
            .map_err(|_| "Rock Ridge filename is not valid UTF-8")?;
        validate_name(name)?;
        return Ok(String::from(name));
    }

    normalize_iso9660_name(raw_id)
}

fn scan_system_use(
    bytes: &[u8],
    rr_name: &mut Vec<u8>,
) -> Result<(bool, Option<Continuation>), &'static str> {
    let mut pos = 0usize;
    let mut continued = false;
    let mut ce = None;

    while pos + 4 <= bytes.len() {
        let sig = [bytes[pos], bytes[pos + 1]];
        let len = usize::from(bytes[pos + 2]);
        let ver = bytes[pos + 3];
        if len < 4 || pos + len > bytes.len() {
            break;
        }
        let entry = &bytes[pos..pos + len];
        pos += len;

        match &sig {
            b"NM" if ver == 1 && len >= 5 => {
                let flags = entry[4];
                if flags & 0x0e != 0 {
                    continue;
                }
                let part = &entry[5..];
                if rr_name.len().saturating_add(part.len()) > MAX_NAME_LEN {
                    return Err("ISO9660 filename exceeds length limit");
                }
                rr_name.extend_from_slice(part);
                continued = flags & 0x01 != 0;
            }
            b"CE" if ver == 1 && len >= 28 && ce.is_none() => {
                if let (Ok(lba), Ok(offset), Ok(ce_len)) = (
                    both_u32(&entry[4..12]),
                    both_u32(&entry[12..20]),
                    both_u32(&entry[20..28]),
                ) {
                    if let (Ok(offset), Ok(ce_len)) =
                        (usize::try_from(offset), usize::try_from(ce_len))
                    {
                        ce = Some(Continuation {
                            lba,
                            offset,
                            len: ce_len,
                        });
                    }
                }
            }
            b"ST" => break,
            _ => {}
        }
    }

    Ok((continued, ce))
}

fn normalize_iso9660_name(raw_id: &[u8]) -> Result<String, &'static str> {
    let base = raw_id.split(|&b| b == b';').next().unwrap_or(raw_id);
    let base = base.strip_suffix(b".").unwrap_or(base);
    if base.is_empty() || base.len() > MAX_NAME_LEN {
        return Err("Invalid ISO9660 filename");
    }
    let mut name = String::with_capacity(base.len());
    for &byte in base {
        if !(0x20..=0x7e).contains(&byte) {
            return Err("ISO9660 filename contains invalid characters");
        }
        name.push(char::from(byte.to_ascii_lowercase()));
    }
    validate_name(&name)?;
    Ok(name)
}

fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty()
        || name.len() > MAX_NAME_LEN
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\0')
    {
        return Err("Invalid ISO9660 filename");
    }
    Ok(())
}
