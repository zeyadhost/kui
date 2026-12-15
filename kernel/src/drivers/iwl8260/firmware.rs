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
#[derive(Default)]
pub struct Firmware<'a> {
    pub version: [u32; 3],
    pub phy: u32,
    pub runtime: Image<'a>,
    pub init: Image<'a>,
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
    let mut key_api = None;
    let mut tail = &bytes[88..];
    let (mut channels, mut paging, mut ncpu, mut caps, mut scan_api) = (0, 0, 0, 0, 0);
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
            29 if word(data, 0)? == 0 => key_api = Some(word(data, 4)?),
            29 if word(data, 0)? == 1 => scan_api = word(data, 4)?,
            30 if word(data, 0)? == 0 => caps = word(data, 4)?,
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
        || caps & 0x1004 != 0x1004
        // Linux fw/file.h IWL_UCODE_TLV_API_TKIP_MIC_KEYS (bit 29).
        // This pinned image uses ADD_STA_KEY v1 only.
        || key_api.is_none_or(|flags| flags & (1 << 29) != 0)
        || scan_api & 0x4000401 != 1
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
