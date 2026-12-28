//! Original clean-room cryptographic primitives for WPA2-PSK (MIT).
//! Implements FIPS 180-4 SHA-1, RFC 2104 HMAC-SHA1, PKCS#5 PBKDF2-HMAC-SHA1,
//! IEEE 802.11i PRF (SHA-1 based), FIPS 197 AES-128 block cipher, and RFC 3394
//! AES Key Wrap / unwrap. Verified against NIST, RFC 2202, RFC 6070, OpenSSL
//! and Python hashlib reference vectors.
use alloc::vec::Vec;

const SHA1_INIT: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];

#[derive(Clone, Copy)]
pub struct Sha1 {
    state: [u32; 5],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha1 {
    pub fn new() -> Self {
        Self {
            state: SHA1_INIT,
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(state: &mut [u32; 5], block: &[u8]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[4 * i],
                block[4 * i + 1],
                block[4 * i + 2],
                block[4 * i + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = *state;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        while !data.is_empty() {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                Self::compress(&mut self.state, &self.buf);
                self.buf_len = 0;
            }
        }
    }

    pub fn finalize(mut self) -> [u8; 20] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut out = [0u8; 20];
        for (i, word) in self.state.iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h = Sha1::new();
    h.update(data);
    h.finalize()
}

/// HMAC-SHA1 with precomputed inner/outer states so repeated calls in PBKDF2
/// avoid rehashing the key pads.
#[derive(Clone)]
pub struct HmacSha1 {
    inner: Sha1,
    outer: Sha1,
}

impl HmacSha1 {
    pub fn new(key: &[u8]) -> Self {
        let mut k = [0u8; 64];
        if key.len() > 64 {
            k[..20].copy_from_slice(&sha1(key));
        } else {
            k[..key.len()].copy_from_slice(key);
        }
        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for i in 0..64 {
            ipad[i] ^= k[i];
            opad[i] ^= k[i];
        }
        let mut inner = Sha1::new();
        inner.update(&ipad);
        let mut outer = Sha1::new();
        outer.update(&opad);
        Self { inner, outer }
    }

    pub fn from_base(base: &Self) -> Self {
        base.clone()
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    pub fn finalize(self) -> [u8; 20] {
        let inner_hash = self.inner.finalize();
        let mut outer = self.outer;
        outer.update(&inner_hash);
        outer.finalize()
    }
}

pub fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut h = HmacSha1::new(key);
    h.update(data);
    h.finalize()
}

pub fn pbkdf2_hmac_sha1(password: &[u8], salt: &[u8], iterations: u32, out: &mut [u8]) {
    let iter = iterations.max(1);
    let base = HmacSha1::new(password);
    let mut block_idx: u32 = 1;
    let mut offset = 0;
    while offset < out.len() {
        let mut first = Vec::with_capacity(salt.len() + 4);
        first.extend_from_slice(salt);
        first.extend_from_slice(&block_idx.to_be_bytes());
        let mut u = {
            let mut h = HmacSha1::from_base(&base);
            h.update(&first);
            h.finalize()
        };
        let mut t = u;
        for _ in 1..iter {
            let mut h = HmacSha1::from_base(&base);
            h.update(&u);
            u = h.finalize();
            for j in 0..20 {
                t[j] ^= u[j];
            }
        }
        let n = (out.len() - offset).min(20);
        out[offset..offset + n].copy_from_slice(&t[..n]);
        offset += n;
        block_idx = block_idx.wrapping_add(1);
    }
}

/// IEEE 802.11i H.4.3 PRF using HMAC-SHA1: HMAC(key, label | 0x00 | data | i).
pub fn prf_sha1(key: &[u8], label: &[u8], data: &[u8], out: &mut [u8]) {
    let mut written = 0;
    let mut counter: u8 = 0;
    while written < out.len() {
        let mut h = HmacSha1::new(key);
        h.update(label);
        h.update(&[0]);
        h.update(data);
        h.update(&[counter]);
        let block = h.finalize();
        let n = (out.len() - written).min(20);
        out[written..written + n].copy_from_slice(&block[..n]);
        written += n;
        counter = counter.wrapping_add(1);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            r ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    r
}

fn gf_pow(mut a: u8, mut e: u16) -> u8 {
    let mut r = 1u8;
    while e > 0 {
        if e & 1 != 0 {
            r = gf_mul(r, a);
        }
        a = gf_mul(a, a);
        e >>= 1;
    }
    r
}

pub struct Aes128 {
    rk: [u8; 176],
    sbox: [u8; 256],
    inv_sbox: [u8; 256],
}

impl Aes128 {
    pub fn new(key: &[u8; 16]) -> Self {
        let mut sbox = [0u8; 256];
        let mut inv_sbox = [0u8; 256];
        for i in 0..256usize {
            let x = i as u8;
            let inv = if x == 0 { 0 } else { gf_pow(x, 254) };
            let s = inv
                ^ inv.rotate_left(1)
                ^ inv.rotate_left(2)
                ^ inv.rotate_left(3)
                ^ inv.rotate_left(4)
                ^ 0x63;
            sbox[i] = s;
            inv_sbox[s as usize] = x;
        }

        let mut rk = [0u8; 176];
        rk[..16].copy_from_slice(key);
        let rcon: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
        let mut bytes_done = 16;
        let mut rc_idx = 0;
        while bytes_done < 176 {
            let mut t = [
                rk[bytes_done - 4],
                rk[bytes_done - 3],
                rk[bytes_done - 2],
                rk[bytes_done - 1],
            ];
            if bytes_done % 16 == 0 {
                t.rotate_left(1);
                for b in &mut t {
                    *b = sbox[*b as usize];
                }
                t[0] ^= rcon[rc_idx];
                rc_idx += 1;
            }
            for b in t {
                rk[bytes_done] = rk[bytes_done - 16] ^ b;
                bytes_done += 1;
            }
        }
        Self { rk, sbox, inv_sbox }
    }

    fn add_round_key(s: &mut [u8; 16], rk: &[u8; 176], round: usize) {
        for i in 0..16 {
            s[i] ^= rk[16 * round + i];
        }
    }

    #[allow(dead_code)] // Paired with decrypt_block; station path uses unwrap.
    pub fn encrypt_block(&self, block: &mut [u8; 16]) {
        let mut s = *block;
        Self::add_round_key(&mut s, &self.rk, 0);
        for round in 1..=10 {
            for b in &mut s {
                *b = self.sbox[*b as usize];
            }
            let t = s;
            for r in 0..4 {
                for c in 0..4 {
                    s[4 * c + r] = t[4 * ((c + r) % 4) + r];
                }
            }
            if round != 10 {
                for col in 0..4 {
                    let i = 4 * col;
                    let a = [s[i], s[i + 1], s[i + 2], s[i + 3]];
                    s[i] = gf_mul(a[0], 2) ^ gf_mul(a[1], 3) ^ a[2] ^ a[3];
                    s[i + 1] = a[0] ^ gf_mul(a[1], 2) ^ gf_mul(a[2], 3) ^ a[3];
                    s[i + 2] = a[0] ^ a[1] ^ gf_mul(a[2], 2) ^ gf_mul(a[3], 3);
                    s[i + 3] = gf_mul(a[0], 3) ^ a[1] ^ a[2] ^ gf_mul(a[3], 2);
                }
            }
            Self::add_round_key(&mut s, &self.rk, round);
        }
        *block = s;
    }

    pub fn decrypt_block(&self, block: &mut [u8; 16]) {
        let mut s = *block;
        Self::add_round_key(&mut s, &self.rk, 10);
        for round in (1..10).rev() {
            let t = s;
            for r in 0..4 {
                for c in 0..4 {
                    s[4 * c + r] = t[4 * ((c + 4 - r) % 4) + r];
                }
            }
            for b in &mut s {
                *b = self.inv_sbox[*b as usize];
            }
            Self::add_round_key(&mut s, &self.rk, round);
            for col in 0..4 {
                let i = 4 * col;
                let a = [s[i], s[i + 1], s[i + 2], s[i + 3]];
                s[i] = gf_mul(a[0], 14) ^ gf_mul(a[1], 11) ^ gf_mul(a[2], 13) ^ gf_mul(a[3], 9);
                s[i + 1] = gf_mul(a[0], 9) ^ gf_mul(a[1], 14) ^ gf_mul(a[2], 11) ^ gf_mul(a[3], 13);
                s[i + 2] = gf_mul(a[0], 13) ^ gf_mul(a[1], 9) ^ gf_mul(a[2], 14) ^ gf_mul(a[3], 11);
                s[i + 3] = gf_mul(a[0], 11) ^ gf_mul(a[1], 13) ^ gf_mul(a[2], 9) ^ gf_mul(a[3], 14);
            }
        }
        let t = s;
        for r in 0..4 {
            for c in 0..4 {
                s[4 * c + r] = t[4 * ((c + 4 - r) % 4) + r];
            }
        }
        for b in &mut s {
            *b = self.inv_sbox[*b as usize];
        }
        Self::add_round_key(&mut s, &self.rk, 0);
        *block = s;
    }
}

const RFC3394_IV: [u8; 8] = [0xa6; 8];

/// RFC 3394 AES Key Wrap with default IV.
#[allow(dead_code)] // Symmetric counterpart of aes_unwrap, tested against OpenSSL.
pub fn aes_wrap(kek: &[u8; 16], plain: &[u8]) -> Option<Vec<u8>> {
    if plain.len() < 16 || plain.len() % 8 != 0 || plain.len() > 2048 {
        return None;
    }
    let aes = Aes128::new(kek);
    let n = plain.len() / 8;
    let mut a = RFC3394_IV;
    let mut r: Vec<[u8; 8]> = Vec::with_capacity(n);
    for i in 0..n {
        let mut blk = [0u8; 8];
        blk.copy_from_slice(&plain[8 * i..8 * i + 8]);
        r.push(blk);
    }
    for j in 0u32..6 {
        for i in 1..=n {
            let t = (n as u32).wrapping_mul(j).wrapping_add(i as u32);
            let tb = t.to_be_bytes();
            // B = AES(K, A | R[i]); A = MSB(64, B) ^ t; R[i] = LSB(64, B).
            let mut b = [0u8; 16];
            b[..8].copy_from_slice(&a);
            b[8..16].copy_from_slice(&r[i - 1]);
            aes.encrypt_block(&mut b);
            a.copy_from_slice(&b[..8]);
            for k in 0..4 {
                a[4 + k] ^= tb[k];
            }
            r[i - 1].copy_from_slice(&b[8..]);
        }
    }
    let mut out = Vec::with_capacity(8 * (n + 1));
    out.extend_from_slice(&a);
    for blk in r {
        out.extend_from_slice(&blk);
    }
    Some(out)
}

/// RFC 3394 AES Key Unwrap with default IV; returns None on integrity failure.
pub fn aes_unwrap(kek: &[u8; 16], cipher: &[u8]) -> Option<Vec<u8>> {
    if cipher.len() < 24 || cipher.len() % 8 != 0 || cipher.len() > 2048 {
        return None;
    }
    let aes = Aes128::new(kek);
    let n = cipher.len() / 8 - 1;
    let mut a = [0u8; 8];
    a.copy_from_slice(&cipher[..8]);
    let mut r: Vec<[u8; 8]> = Vec::with_capacity(n);
    for i in 0..n {
        let mut blk = [0u8; 8];
        blk.copy_from_slice(&cipher[8 * (i + 1)..8 * (i + 2)]);
        r.push(blk);
    }
    for j in (0..6).rev() {
        for i in (1..=n).rev() {
            let t = (n as u32).wrapping_mul(j as u32).wrapping_add(i as u32);
            let tb = t.to_be_bytes();
            let mut b = [0u8; 16];
            for k in 0..8 {
                b[k] = a[k];
            }
            for k in 0..4 {
                b[4 + k] ^= tb[k];
            }
            b[8..16].copy_from_slice(&r[i - 1]);
            aes.decrypt_block(&mut b);
            a.copy_from_slice(&b[..8]);
            r[i - 1].copy_from_slice(&b[8..]);
        }
    }
    if a != RFC3394_IV {
        return None;
    }
    let mut out = Vec::with_capacity(8 * n);
    for blk in r {
        out.extend_from_slice(&blk);
    }
    Some(out)
}
