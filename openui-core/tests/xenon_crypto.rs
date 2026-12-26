//! Known-answer tests for the clean-room WPA2 crypto primitives.
//! Reference values generated independently with Python hashlib and OpenSSL libcrypto.
#![allow(dead_code)]
extern crate alloc;
#[path = "../../kernel/src/arch/xenon/crypto.rs"]
mod crypto;

fn hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn sha1_and_hmac_rfc2202_vectors() {
    assert_eq!(crypto::sha1(b"").to_vec(), hex("da39a3ee5e6b4b0d3255bfef95601890afd80709"));
    assert_eq!(crypto::sha1(b"abc").to_vec(), hex("a9993e364706816aba3e25717850c26c9cd0d89d"));
    // Multi-block streaming > 128 bytes.
    let long = vec![b'a'; 1_000_000];
    assert_eq!(crypto::sha1(&long).to_vec(), hex("34aa973cd4c4daa4f61eeb2bdbad27316534016f"));

    assert_eq!(
        crypto::hmac_sha1(&[0x0b; 20], b"Hi There").to_vec(),
        hex("b617318655057264e28bc0b6fb378c8ef146be00")
    );
    // RFC 2202 key > 64 bytes case and multi-chunk update.
    let key = vec![0xaa; 80];
    assert_eq!(
        crypto::hmac_sha1(&key, b"Test Using Larger Than Block-Size Key - Hash Key First").to_vec(),
        hex("aa4ae5e15272d00e95705637ce8a3b55ed402112")
    );
    let mut chunked = crypto::HmacSha1::new(&key);
    chunked.update(b"Test Using Larger Than Block-Size Key - ");
    chunked.update(b"Hash Key First");
    assert_eq!(
        chunked.finalize().to_vec(),
        hex("aa4ae5e15272d00e95705637ce8a3b55ed402112")
    );
}

#[test]
fn pbkdf2_python_hashlib_vectors() {
    let mut out32 = [0u8; 32];
    crypto::pbkdf2_hmac_sha1(b"password", b"IEEE", 4096, &mut out32);
    assert_eq!(
        out32.to_vec(),
        hex("f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e")
    );

    let mut out40 = [0u8; 40];
    crypto::pbkdf2_hmac_sha1(
        b"passwordPASSWORDpassword",
        b"saltSALTsaltSALTsaltSALTsaltSALTsalt",
        4096,
        &mut out40,
    );
    assert_eq!(
        out40.to_vec(),
        hex("3d2eec4fe41c849b80c8d83662c0e44a8b291a964cf2f07038b6b89a48612c5a25284e6605e12329")
    );
}

#[test]
fn prf_ptk_derivation_python_vector() {
    let aa = hex("001122334455");
    let spa = hex("66778899aabb");
    let anonce: Vec<u8> = (0u8..32).collect();
    let snonce: Vec<u8> = (32u8..64).collect();
    let mut pmk = [0u8; 32];
    crypto::pbkdf2_hmac_sha1(b"password", b"IEEE", 4096, &mut pmk);

    let mut data = Vec::new();
    if aa < spa {
        data.extend_from_slice(&aa);
        data.extend_from_slice(&spa);
    } else {
        data.extend_from_slice(&spa);
        data.extend_from_slice(&aa);
    }
    if anonce < snonce {
        data.extend_from_slice(&anonce);
        data.extend_from_slice(&snonce);
    } else {
        data.extend_from_slice(&snonce);
        data.extend_from_slice(&anonce);
    }
    let mut ptk = [0u8; 48];
    crypto::prf_sha1(&pmk, b"Pairwise key expansion", &data, &mut ptk);
    assert_eq!(
        ptk.to_vec(),
        hex("85c98eca56145629359ac8830bb66a59c5562d473fddcb4eee9ce4de54e1cb1a12cdd4448325c84079abcd76b1b89f8f")
    );
}

#[test]
fn aes128_fips_and_sp800_vectors() {
    let key: [u8; 16] = core::array::from_fn(|i| i as u8);
    let aes = crypto::Aes128::new(&key);

    let mut blk: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
    aes.encrypt_block(&mut blk);
    assert_eq!(blk.to_vec(), hex("69c4e0d86a7b0430d8cdb78070b4c55a"));
    aes.decrypt_block(&mut blk);
    assert_eq!(blk.to_vec(), hex("00112233445566778899aabbccddeeff"));

    // SP 800-38A ECB vectors.
    let sp_key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
    let sp_aes = crypto::Aes128::new(&sp_key);
    let plains = [
        "6bc1bee22e409f96e93d7e117393172a",
        "ae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411e5fbc1191a0a52ef",
        "f69f2445df4f9b17ad2b417be66c3710",
    ];
    let ciphers = [
        "3ad77bb40d7a3660a89ecaf32466ef97",
        "f5d3d58503b9699de785895a96fdbaaf",
        "43b1cd7f598ece23881b00e3ed030688",
        "7b0c785e27e8ad3f8223207104725dd4",
    ];
    for (p, c) in plains.iter().zip(ciphers) {
        let mut b: [u8; 16] = hex(p).try_into().unwrap();
        sp_aes.encrypt_block(&mut b);
        assert_eq!(b.to_vec(), hex(c));
        sp_aes.decrypt_block(&mut b);
        assert_eq!(b.to_vec(), hex(p));
    }
}

#[test]
fn rfc3394_wrap_unwrap_openssl_vectors() {
    let kek: [u8; 16] = core::array::from_fn(|i| i as u8);
    let p1 = hex("00112233445566778899aabbccddeeff");
    let w1 = hex("1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5");
    let p2: Vec<u8> = (0x11u8..0x21).collect();
    let w2 = hex("3d01e9e9f405d12ec200321ec8a5aa6ba70787b096bb8be3");
    let p3: Vec<u8> = (0x11u8..0x29).collect();
    let w3 = hex("fcce7e1999e80992bbab57b258a1f7aa8b8c7a1e98ebe6fefdc061bcb1dafac4");

    for (plain, wrapped) in [(p1, w1), (p2, w2), (p3, w3)] {
        assert_eq!(crypto::aes_wrap(&kek, &plain).unwrap(), wrapped);
        assert_eq!(crypto::aes_unwrap(&kek, &wrapped).unwrap(), plain);
        let mut bad = wrapped.clone();
        bad[7] ^= 0x01;
        assert!(crypto::aes_unwrap(&kek, &bad).is_none(), "tampered wrap accepted");
    }
    assert!(crypto::aes_unwrap(&kek, &[0u8; 20]).is_none());
    assert!(crypto::aes_wrap(&kek, &[0u8; 15]).is_none());
}
