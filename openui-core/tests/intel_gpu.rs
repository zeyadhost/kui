#[path = "../../kernel/src/drivers/intel_gpu/firmware.rs"]
mod firmware;
#[path = "../../kernel/src/drivers/intel_gpu/model.rs"]
mod model;

use firmware::{Error, GuC, RsaLocation, Version};

const MTL_GUC: &[u8] = include_bytes!("../../assets/firmware/mtl/mtl_guc_70.bin");

fn set_word(bytes: &mut [u8], index: usize, value: u32) {
    bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn parses_the_pinned_meteor_lake_guc_and_separates_rsa() {
    let guc = GuC::parse_meteor_lake(MTL_GUC).unwrap();
    let info = guc.info();
    assert_eq!(MTL_GUC.len(), 320_320);
    assert_eq!(info.version, Version { major: 70, minor: 53, patch: 0 });
    assert_eq!(info.submission, Version { major: 1, minor: 26, patch: 0 });
    assert_eq!(info.upload_bytes, 319_936);
    assert_eq!(info.rsa_bytes, 384);
    assert_eq!(info.private_bytes, 0x801000);
    assert_eq!(info.rsa_location, RsaLocation::Ggtt);
    assert_eq!(guc.upload(), &MTL_GUC[..319_936]);
    assert_eq!(guc.rsa(), &MTL_GUC[319_936..]);
}

#[test]
fn register_sized_rsa_uses_the_other_hardware_path() {
    let mut bytes = vec![0u8; 128 + 4 + 256];
    set_word(&mut bytes, 1, 32 + 64);
    set_word(&mut bytes, 6, 32 + 64 + 1);
    set_word(&mut bytes, 7, 64);
    set_word(&mut bytes, 16, 70 << 16);
    set_word(&mut bytes, 17, (1 << 16) | (1 << 8));
    set_word(&mut bytes, 30, 0x1000);
    let guc = GuC::parse_meteor_lake(&bytes).unwrap();
    assert_eq!(guc.info().rsa_location, RsaLocation::Registers);
    assert_eq!(guc.upload().len(), 132);
    assert_eq!(guc.rsa().len(), 256);
}

#[test]
fn rejects_truncation_overflow_and_unsupported_abi_data() {
    assert_eq!(GuC::parse_meteor_lake(&MTL_GUC[..127]).unwrap_err(), Error::HeaderTruncated);
    assert_eq!(GuC::parse_meteor_lake(&MTL_GUC[..MTL_GUC.len() - 1]).unwrap_err(), Error::PayloadTruncated);

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 1, 32);
    assert_eq!(GuC::parse_meteor_lake(&bad).unwrap_err(), Error::InvalidHeaderSize);

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 7, u32::MAX);
    assert_eq!(GuC::parse_meteor_lake(&bad).unwrap_err(), Error::InvalidHeaderSize);

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 6, 0);
    assert_eq!(GuC::parse_meteor_lake(&bad).unwrap_err(), Error::InvalidPayloadSize);

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 16, 69 << 16);
    assert_eq!(GuC::parse_meteor_lake(&bad).unwrap_err(), Error::UnsupportedVersion);

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 17, 0);
    assert_eq!(GuC::parse_meteor_lake(&bad).unwrap_err(), Error::UnsupportedSubmission);

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 30, 1);
    assert_eq!(GuC::parse_meteor_lake(&bad).unwrap_err(), Error::UnsupportedPrivateData);
}

#[test]
fn identifies_only_meteor_lake_display_functions_and_valid_gmd_ids() {
    for id in model::METEOR_LAKE_IDS {
        assert!(model::is_meteor_lake(0x8086, id, 3, 0));
    }
    assert!(!model::is_meteor_lake(0x8086, 0x7d41, 3, 0)); // Arrow Lake-U
    assert!(!model::is_meteor_lake(0x1002, 0x7d45, 3, 0));
    assert!(!model::is_meteor_lake(0x8086, 0x7d45, 4, 0));

    let ip = model::IpVersion::from_gmd((12 << 22) | (70 << 14) | 5).unwrap();
    assert_eq!((ip.architecture, ip.release, ip.step), (12, 70, 5));
    assert_eq!(model::IpVersion::from_gmd(0), None);
    assert_eq!(model::IpVersion::from_gmd(u32::MAX), None);
}
