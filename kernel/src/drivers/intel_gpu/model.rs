//! Pure Meteor Lake PCI and GMD identity helpers.

pub const INTEL_VENDOR: u16 = 0x8086;
pub const METEOR_LAKE_IDS: [u16; 5] = [0x7d40, 0x7d45, 0x7d55, 0x7d60, 0x7dd5];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IpVersion {
    pub architecture: u16,
    pub release: u8,
    pub step: u8,
}

impl IpVersion {
    /// GMD_ID is in an always-on power well and can be read before forcewake.
    pub fn from_gmd(value: u32) -> Option<Self> {
        if value == 0 || value == u32::MAX {
            return None;
        }
        let architecture = ((value >> 22) & 0x3ff) as u16;
        let release = ((value >> 14) & 0xff) as u8;
        if architecture == 0 || release == 0xff {
            return None;
        }
        Some(Self {
            architecture,
            release,
            step: (value & 0x3f) as u8,
        })
    }
}

pub fn is_meteor_lake(vendor: u16, device: u16, class: u8, subclass: u8) -> bool {
    vendor == INTEL_VENDOR
        && METEOR_LAKE_IDS.contains(&device)
        && class == 0x03
        && subclass == 0x00
}
