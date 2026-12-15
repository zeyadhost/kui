// SPDX-License-Identifier: MIT
//! One upload per lab session. Both the wrapping key and ciphertext live
//! only in RAM. Wrapping limits plaintext lifetime. DMA can still access RAM.
use super::firmware::Result;
use aes_kw::KwpAes256;
use alloc::{format, vec::Vec};
use hmac::KeyInit;
use zeroize::Zeroizing;

pub const HOST: &str = "kernelui.pages.dev";
pub const INVALID: &str = "expected 32-64 letters, digits, hyphens or underscores";

pub struct Vault {
    key: Zeroizing<[u8; 32]>,
    wrapped: Zeroizing<[u8; 72]>,
    used: usize,
}

impl Vault {
    pub fn seal(token: &[u8], key: Zeroizing<[u8; 32]>) -> Result<Self> {
        if !(32..=64).contains(&token.len())
            || !token
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(INVALID);
        }
        let mut wrapped = Zeroizing::new([0; 72]);
        let used = KwpAes256::new((&*key).into())
            .wrap_key(token, &mut wrapped[..])
            .map_err(|_| "lab vault seal")?
            .len();
        Ok(Self { key, wrapped, used })
    }

    pub fn post(self, sha: &str, body: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if sha.len() != 40 || !sha.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')) {
            return Err("build a clean Git revision to upload");
        }
        if body.is_empty() || body.len() > 60 * 1024 {
            return Err("invalid log size");
        }
        let head = format!("POST /api/lab-logs HTTP/1.1\r\nHost: {HOST}\r\nX-Kui-Build: {sha}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\nAuthorization: Bearer ",body.len());
        let mut plain = Zeroizing::new([0u8; 72]);
        let token = KwpAes256::new((&*self.key).into())
            .unwrap_key(&self.wrapped[..self.used], &mut plain[..])
            .map_err(|_| "lab vault integrity")?;
        if body.windows(token.len()).any(|w| w == token) {
            return Err("unsafe log content");
        }
        // Reserve once so reallocations cannot leave plaintext in the heap.
        let mut request = Zeroizing::new(Vec::with_capacity(
            head.len() + token.len() + 4 + body.len(),
        ));
        request.extend_from_slice(head.as_bytes());
        request.extend_from_slice(token);
        request.extend_from_slice(b"\r\n\r\n");
        request.extend_from_slice(body);
        Ok(request)
    }
}
