// SPDX-License-Identifier: MIT
//! Shared format for the host provisioner and the pre-DMA keyboard prompt.
//! Header, random salt, then RFC 5649 wrapped length and zero-padded token.
use aes_kw::KwpAes256;
use hmac::KeyInit;
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"KUILOG01";
pub const SIZE: usize = 8 + 16 + 80;
pub const INVALID: &str = "invalid lab vault format, reprovision kui-log.vault";
pub const MISSING: &str = "lab-log: ERROR no stored token, upload skipped";

pub fn valid(token: &[u8]) -> bool {
    (32..=64).contains(&token.len())
        && token
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn cipher(phrase: &[u8], salt: &[u8]) -> KwpAes256 {
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::pbkdf2_hmac::<vault_sha2::Sha256>(phrase, salt, 600_000, &mut key[..]);
    KwpAes256::new((&*key).into())
}

#[cfg(not(target_os = "none"))]
pub fn provision(token: &[u8], phrase: &[u8], salt: [u8; 16]) -> Option<[u8; SIZE]> {
    if !valid(token)
        || !(12..=63).contains(&phrase.len())
        || !phrase.iter().all(|b| (32..=126).contains(b))
        || phrase == token
    {
        return None;
    }
    let mut data = [0u8; SIZE];
    data[..8].copy_from_slice(MAGIC);
    data[8..24].copy_from_slice(&salt);
    let mut plain = Zeroizing::new([0u8; 65]);
    plain[0] = token.len() as u8;
    plain[1..=token.len()].copy_from_slice(token);
    cipher(phrase, &salt)
        .wrap_key(&plain[..], &mut data[24..])
        .ok()?;
    Some(data)
}

// Only an absent module or the full, zero-filled placeholder means unconfigured.
pub fn present(data: &[u8]) -> Result<bool, &'static str> {
    if data.is_empty() || data == [0; SIZE] {
        Ok(false)
    } else if data.len() == SIZE && data.starts_with(MAGIC) {
        Ok(true)
    } else {
        Err(INVALID)
    }
}

pub fn unlock(data: &[u8], phrase: &[u8]) -> Option<Zeroizing<alloc::vec::Vec<u8>>> {
    if !present(data).ok()? || !(12..=63).contains(&phrase.len()) {
        return None;
    }
    let mut buf = Zeroizing::new([0u8; 80]);
    let plain = cipher(phrase, &data[8..24])
        .unwrap_key(&data[24..], &mut buf[..])
        .ok()?;
    if plain.len() != 65 {
        return None;
    }
    let token = plain.get(1..1 + usize::from(plain[0]))?;
    valid(token).then(|| Zeroizing::new(token.to_vec()))
}

// Separate KDF domain and fixed-size record. A Pages credential cannot be
// routed to Monid by changing a module name or the unencrypted magic.
pub const MONID_SIZE: usize = 552;
const MONID: &[u8; 8] = b"KUIMON01";
pub struct MonidKey {
    cipher: KwpAes256,
}
impl MonidKey {
    pub fn derive(data: &[u8], phrase: &[u8]) -> Option<Self> {
        if data.len() != MONID_SIZE
            || !data.starts_with(MONID)
            || !(12..=63).contains(&phrase.len())
        {
            return None;
        }
        Some(Self {
            cipher: cipher(phrase, &data[..24]),
        })
    }
    pub fn open(&self, data: &[u8]) -> Option<Zeroizing<alloc::vec::Vec<u8>>> {
        if data.len() != MONID_SIZE {
            return None;
        }
        let mut buf = Zeroizing::new([0; 528]);
        let plain = self.cipher.unwrap_key(&data[24..], &mut buf[..]).ok()?;
        if plain.len() != 514 {
            return None;
        }
        let n = u16::from_be_bytes([plain[0], plain[1]]) as usize;
        let key = plain.get(2..2 + n)?;
        (!key.is_empty() && key.iter().all(u8::is_ascii_graphic))
            .then(|| Zeroizing::new(key.to_vec()))
    }
}

#[cfg(not(target_os = "none"))]
pub fn provision_monid(key: &[u8], phrase: &[u8], salt: [u8; 16]) -> Option<[u8; MONID_SIZE]> {
    if !(1..=512).contains(&key.len())
        || !key.iter().all(u8::is_ascii_graphic)
        || !phrase.iter().all(|b| (32..=126).contains(b))
        || phrase == key
    {
        return None;
    }
    let mut data = [0; MONID_SIZE];
    data[..8].copy_from_slice(MONID);
    data[8..24].copy_from_slice(&salt);
    let mut plain = Zeroizing::new([0; 514]);
    plain[..2].copy_from_slice(&(key.len() as u16).to_be_bytes());
    plain[2..2 + key.len()].copy_from_slice(key);
    MonidKey::derive(&data, phrase)?
        .cipher
        .wrap_key(&plain[..], &mut data[24..])
        .ok()?;
    Some(data)
}
