// SPDX-License-Identifier: MIT
//! Intel API 36 image facts: Linux v6.12 cfg/8000.c IWL8000_FW_PRE,
//! fw/file.h iwl_ucode_tlv_type, iwl_tlv_ucode_header. Cross-checked
//! against OpenBSD if_iwmreg.h IWM_UCODE_TLV_* and the pinned TLVs.
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

pub const IMAGE: &[u8] =
    include_bytes!("../../../../assets/firmware/iwl8260/iwlwifi-8000C-36.ucode");
const DIGEST: [u8; 32] = [
    0x47, 0x99, 0x31, 0x72, 0x1f, 0x5e, 0x16, 0x8d, 0x69, 0xd6, 0x7c, 0x29, 0x7c, 0x11, 0x73, 0x8a,
    0xcd, 0x75, 0xda, 0x39, 0x0a, 0xdb, 0x94, 0xf9, 0x60, 0x30, 0xa1, 0x05, 0x5f, 0x4c, 0xf5, 0x7a,
];
pub type Result<T> = core::result::Result<T, &'static str>;
pub fn word(s: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        s.get(at..at + 4).ok_or("short word")?.try_into().unwrap(),
    ))
}
#[derive(Default)]
pub struct Image<'a> {
    pub cpu: [Vec<(u32, &'a [u8])>; 2],
    pub pages: Vec<&'a [u8]>,
    pub calibration: &'a [u8],
    part: usize,
}
impl<'a> Image<'a> {
    fn section(&mut self, data: &'a [u8]) -> Result<()> {
        let addr = word(data, 0)?;
        let body = &data[4..];
        match (self.part, addr) {
            (0, 0xffffcccc) | (1, 0xaaaabbbb) if !self.cpu[self.part].is_empty() => self.part += 1,
            (_, _) if body.is_empty() => return Err("empty section"),
            (_, 0xffffcccc | 0xaaaabbbb) => return Err("section order"),
            (2, _) if self.pages.len() < 2 => self.pages.push(body),
            (0 | 1, _)
                if self.cpu[self.part].len() < 16
                    && addr.checked_add(body.len() as u32).is_some() =>
            {
                self.cpu[self.part].push((addr, body))
            }
            _ => return Err("section limits"),
        }
        Ok(())
    }
}
// The pinned image has two API pages, four capability pages and 49 commands.
// Bound both the retained metadata and the work per command table.
const MAX_COMMANDS: usize = 64;
#[derive(Default)]
struct Flags([Option<u32>; 8]);

impl Flags {
    fn insert(&mut self, data: &[u8]) -> Result<()> {
        if data.len() != 8 {
            return Err("firmware flag page length");
        }
        let page = self
            .0
            .get_mut(word(data, 0)? as usize)
            .ok_or("firmware flag page index")?;
        let bits = word(data, 4)?;
        if page.is_some_and(|prev| prev != bits) {
            return Err("conflicting firmware flag page");
        }
        *page = Some(bits);
        Ok(())
    }

    fn has(&self, bit: usize) -> bool {
        self.0
            .get(bit / 32)
            .copied()
            .flatten()
            .is_some_and(|flags| flags & (1 << (bit % 32)) != 0)
    }
}

#[derive(Default)]
pub struct Firmware<'a> {
    pub version: [u32; 3],
    pub phy: u32,
    pub runtime: Image<'a>,
    pub init: Image<'a>,
    api_pages: Flags,
    capabilities: Flags,
    commands: Vec<[u8; 4]>,
}
impl Firmware<'_> {
    pub fn api(&self, bit: usize) -> bool {
        self.api_pages.has(bit)
    }

    pub fn capability(&self, bit: usize) -> bool {
        self.capabilities.has(bit)
    }

    // TLV 48 stores command, group, command version, notification version.
    pub fn command_version(&self, group: u8, cmd: u8) -> Option<(u8, u8)> {
        self.commands
            .iter()
            .find(|v| v[0] == cmd && v[1] == group)
            .map(|v| (v[2], v[3]))
    }

    fn command_table(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() || data.len() > 4 * MAX_COMMANDS || !data.len().is_multiple_of(4) {
            return Err("firmware command table length");
        }
        for v in data.chunks_exact(4) {
            if let Some(prev) = self.command_version(v[1], v[0]) {
                if prev != (v[2], v[3]) {
                    return Err("conflicting firmware command versions");
                }
            } else if self.commands.len() == MAX_COMMANDS {
                return Err("firmware command table full");
            } else {
                self.commands.push([v[0], v[1], v[2], v[3]]);
            }
        }
        Ok(())
    }

    // OpenBSD iwm_send_update_mcc_cmd selects GET_CURRENT and the v2
    // request/v3 reply by feature bits. The pinned TLV 48 omits MCC.
    // Reject 11ax replies (Linux v6.12 mvm/nvm.c) and conflicting explicit
    // versions in either legacy or long group. The legacy table uses zero in every notification slot.
    pub fn supports_mcc(&self) -> bool {
        self.capability(1)
            && self.capability(73)
            && (self.api(9) || self.capability(29))
            && !self.capability(89)
            && [0, 1]
                .into_iter()
                .all(|group| matches!(self.command_version(group, 0xc8), None | Some((2, 0 | 3))))
    }
}
pub fn verified() -> Result<Firmware<'static>> {
    if Sha256::digest(IMAGE)[..] != DIGEST {
        return Err("firmware digest");
    }
    parse(IMAGE)
}
pub fn parse(bytes: &[u8]) -> Result<Firmware<'_>> {
    if bytes.len() < 88 || word(bytes, 0)? != 0 || word(bytes, 4)? != 0x0a4c5749 {
        return Err("bad TLV header");
    }
    let mut fw = Firmware::default();
    let mut tail = &bytes[88..];
    let (mut channels, mut paging, mut ncpu) = (0, 0, 0);
    while !tail.is_empty() {
        let kind = word(tail, 0)?;
        let n = word(tail, 4)? as usize;
        let data = tail.get(8..8 + n).ok_or("truncated TLV")?;
        tail = tail.get(8 + n.next_multiple_of(4)..).ok_or("TLV padding")?;
        match kind {
            19 => fw.runtime.section(data)?,
            20 => fw.init.section(data)?,
            22 if n == 12 => match word(data, 0)? {
                0 => fw.runtime.calibration = &data[4..],
                1 => fw.init.calibration = &data[4..],
                _ => {}
            },
            23 => fw.phy = word(data, 0)?,
            27 => ncpu = word(data, 0)?,
            29 => fw.api_pages.insert(data)?,
            30 => fw.capabilities.insert(data)?,
            48 => fw.command_table(data)?,
            31 => channels = word(data, 0)?,
            32 => paging = word(data, 0)?,
            36 if n == 12 => fw.version = [word(data, 0)?, word(data, 4)?, word(data, 8)?],
            _ => {}
        }
    }
    // API 32 adaptive dwell, no API 42/58. DQA and UMAC scan required.
    if fw.version != [36, 0xc8e8e144, 0]
        || ncpu != 2
        || fw.phy != 0x330018
        || channels != 52
        || !fw.capability(2) || !fw.capability(12)
        // Linux fw/file.h IWL_UCODE_TLV_API_TKIP_MIC_KEYS (bit 29).
        // This pinned image uses ADD_STA_KEY v1 only.
        || fw.api_pages.0[0].is_none() || fw.api(29)
        || !fw.api(32) || fw.api(42) || fw.api(58)
        || fw.command_version(0, 0x88) != Some((3, 0))
        || paging != 38 * 4096
    {
        return Err("unsupported 8000C API");
    }
    for image in [&fw.init, &fw.runtime] {
        if image.calibration.len() != 8
            || image.cpu.iter().any(Vec::is_empty)
            || image.pages.len() != 2
            || image.pages[0].len() > 4096
            || image.pages[1].len() != paging as usize
        {
            return Err("incomplete firmware");
        }
    }
    Ok(fw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_mcc_uses_capabilities_when_command_tuple_is_absent() {
        let mut fw = verified().unwrap();
        assert_eq!(fw.commands.len(), 49);
        assert_eq!(fw.command_version(0, 0x88), Some((3, 0)));
        assert_eq!(fw.command_version(0, 0xc8), None);
        assert!(fw.supports_mcc());
        assert!(!fw.api(usize::MAX));
        assert!(!fw.capability(256));
        fw.command_table(&[0xc8, 0, 2, 3]).unwrap();
        assert!(fw.supports_mcc());
        fw.command_table(&[0xc8, 1, 2, 8]).unwrap();
        assert!(!fw.supports_mcc());
    }

    #[test]
    fn mcc_requires_lar_v3_and_a_supported_source_and_response() {
        let mut fw = Firmware::default();
        fw.api_pages.0[0] = Some(1 << 9);
        fw.capabilities.0[0] = Some(1 << 1);
        assert!(!fw.supports_mcc());
        fw.capabilities.0[2] = Some(1 << (73 - 64));
        assert!(fw.supports_mcc());
        fw.api_pages.0[0] = None;
        assert!(!fw.supports_mcc());
        fw.capabilities.0[0] = Some((1 << 1) | (1 << 29));
        assert!(fw.supports_mcc());
        fw.capabilities.0[2] = Some((1 << (73 - 64)) | (1 << (89 - 64)));
        assert!(!fw.supports_mcc());
    }

    #[test]
    fn flag_pages_and_command_tables_are_bounded_and_consistent() {
        let mut fw = Firmware::default();
        let page = [7, 0, 0, 0, 0, 0, 0, 128];
        fw.api_pages.insert(&page).unwrap();
        fw.api_pages.insert(&page).unwrap();
        assert!(fw.api(255));
        assert!(fw.api_pages.insert(&page[..7]).is_err());
        assert!(fw.api_pages.insert(&[8, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(fw.api_pages.insert(&[7, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(fw.command_table(&[0; 3]).is_err());
        assert!(fw.command_table(&[0; 4 * (MAX_COMMANDS + 1)]).is_err());
        for cmd in 0..MAX_COMMANDS as u8 {
            fw.command_table(&[cmd, 0, 1, 0]).unwrap();
        }
        fw.command_table(&[0, 0, 1, 0]).unwrap();
        assert!(fw.command_table(&[0, 0, 2, 0]).is_err());
        assert!(fw.command_table(&[0, 1, 1, 0]).is_err());
    }
}
