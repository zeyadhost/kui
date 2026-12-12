//! Parser for Intel's documented 128-byte CSS firmware header.
//! The boot ROM, not this parser, authenticates the firmware signature.

const CSS_BYTES: usize = 128;
const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
const MAX_RSA_BYTES: usize = 4096;
const MAX_PRIVATE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Version {
    pub major: u8,
    pub minor: u8,
    pub patch: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsaLocation {
    Registers,
    Ggtt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub version: Version,
    pub submission: Version,
    pub upload_bytes: usize,
    pub rsa_bytes: usize,
    pub private_bytes: usize,
    pub rsa_location: RsaLocation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    HeaderTruncated,
    InvalidHeaderSize,
    InvalidPayloadSize,
    PayloadTruncated,
    UnsupportedVersion,
    UnsupportedSubmission,
    UnsupportedPrivateData,
}

#[derive(Clone, Copy, Debug)]
pub struct GuC<'a> {
    info: Info,
    upload: &'a [u8],
    rsa: &'a [u8],
}

impl<'a> GuC<'a> {
    pub fn parse_meteor_lake(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < CSS_BYTES {
            return Err(Error::HeaderTruncated);
        }
        let word = |index: usize| {
            u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap())
        };
        let header_dw = word(1);
        let size_dw = word(6);
        let key_dw = word(7);
        let modulus_dw = word(8);
        let exponent_dw = word(9);
        let non_css = key_dw
            .checked_add(modulus_dw)
            .and_then(|n| n.checked_add(exponent_dw))
            .ok_or(Error::InvalidHeaderSize)?;
        if header_dw.checked_sub(non_css) != Some((CSS_BYTES / 4) as u32) {
            return Err(Error::InvalidHeaderSize);
        }
        let ucode_bytes = size_dw
            .checked_sub(header_dw)
            .and_then(|n| n.checked_mul(4))
            .map(|n| n as usize)
            .filter(|&n| n > 0)
            .ok_or(Error::InvalidPayloadSize)?;
        let upload_bytes = CSS_BYTES
            .checked_add(ucode_bytes)
            .filter(|&n| n <= MAX_UPLOAD_BYTES)
            .ok_or(Error::InvalidPayloadSize)?;
        let rsa_bytes = (key_dw as usize)
            .checked_mul(4)
            .filter(|&n| n > 0 && n <= MAX_RSA_BYTES)
            .ok_or(Error::InvalidPayloadSize)?;
        let end = upload_bytes
            .checked_add(rsa_bytes)
            .ok_or(Error::InvalidPayloadSize)?;
        if end > bytes.len() {
            return Err(Error::PayloadTruncated);
        }
        let version = parse_version(word(16));
        let submission = parse_version(word(17));
        if version.major != 70 {
            return Err(Error::UnsupportedVersion);
        }
        // GuC 70 uses the native submission ABI reported in vf_version.
        if submission.major != 1 || submission.minor == 0 {
            return Err(Error::UnsupportedSubmission);
        }
        let private_bytes = word(30) as usize;
        if private_bytes == 0
            || private_bytes > MAX_PRIVATE_BYTES
            || private_bytes & 0xfff != 0
        {
            return Err(Error::UnsupportedPrivateData);
        }
        let info = Info {
            version,
            submission,
            upload_bytes,
            rsa_bytes,
            private_bytes,
            rsa_location: if rsa_bytes > 256 {
                RsaLocation::Ggtt
            } else {
                RsaLocation::Registers
            },
        };
        Ok(Self {
            info,
            upload: &bytes[..upload_bytes],
            rsa: &bytes[upload_bytes..end],
        })
    }

    pub fn info(&self) -> Info {
        self.info
    }

    /// CSS header plus uCode, excluding the separately supplied RSA signature.
    pub fn upload(&self) -> &'a [u8] {
        self.upload
    }

    pub fn rsa(&self) -> &'a [u8] {
        self.rsa
    }
}

fn parse_version(value: u32) -> Version {
    Version {
        major: (value >> 16) as u8,
        minor: (value >> 8) as u8,
        patch: value as u8,
    }
}
