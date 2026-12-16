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
