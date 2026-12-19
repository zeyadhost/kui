extern crate alloc;

#[path = "../../kernel/src/drivers/intel_gpu/firmware.rs"]
mod firmware;
#[path = "../../kernel/src/drivers/intel_gpu/ggtt.rs"]
mod ggtt;
#[path = "../../kernel/src/drivers/intel_gpu/model.rs"]
mod model;
#[path = "../../kernel/src/drivers/intel_gpu/wopcm.rs"]
mod wopcm;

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
    assert_eq!(
        info.version,
        Version {
            major: 70,
            minor: 53,
            patch: 0
        }
    );
    assert_eq!(
        info.submission,
        Version {
            major: 1,
            minor: 26,
            patch: 0
        }
    );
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
    assert_eq!(
        GuC::parse_meteor_lake(&MTL_GUC[..127]).unwrap_err(),
        Error::HeaderTruncated
    );
    assert_eq!(
        GuC::parse_meteor_lake(&MTL_GUC[..MTL_GUC.len() - 1]).unwrap_err(),
        Error::PayloadTruncated
    );

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 1, 32);
    assert_eq!(
        GuC::parse_meteor_lake(&bad).unwrap_err(),
        Error::InvalidHeaderSize
    );

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 7, u32::MAX);
    assert_eq!(
        GuC::parse_meteor_lake(&bad).unwrap_err(),
        Error::InvalidHeaderSize
    );

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 6, 0);
    assert_eq!(
        GuC::parse_meteor_lake(&bad).unwrap_err(),
        Error::InvalidPayloadSize
    );

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 16, 69 << 16);
    assert_eq!(
        GuC::parse_meteor_lake(&bad).unwrap_err(),
        Error::UnsupportedVersion
    );

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 17, 0);
    assert_eq!(
        GuC::parse_meteor_lake(&bad).unwrap_err(),
        Error::UnsupportedSubmission
    );

    let mut bad = MTL_GUC.to_vec();
    set_word(&mut bad, 30, 1);
    assert_eq!(
        GuC::parse_meteor_lake(&bad).unwrap_err(),
        Error::UnsupportedPrivateData
    );
}

#[test]
fn derives_bounded_ggtt_layouts_and_meteor_lake_ptes() {
    let one_gib = ggtt::Layout::from_gmch(1 << 6).unwrap();
    assert_eq!(one_gib.table_bytes, 2 << 20);
    assert_eq!(one_gib.address_bytes, 1 << 30);
    assert_eq!(one_gib.entries(), 262_144);
    let two_gib = ggtt::Layout::from_gmch(2 << 6).unwrap();
    assert_eq!(two_gib.table_bytes, 4 << 20);
    assert_eq!(two_gib.address_bytes, 2u64 << 30);
    let four_gib = ggtt::Layout::from_gmch(3 << 6).unwrap();
    assert_eq!(four_gib.table_bytes, 8 << 20);
    assert_eq!(four_gib.address_bytes, 4u64 << 30);
    assert!(ggtt::TABLE_OFFSET + u64::from(four_gib.table_bytes) <= (16 << 20));
    assert_eq!(ggtt::Layout::from_gmch(0), None);

    let physical = 0x1234_5000;
    let uncached = ggtt::encode_pte(physical, ggtt::UNCACHED_PAT).unwrap();
    assert_eq!(uncached, physical | 1 | (1u64 << 53));
    assert_eq!(uncached & 2, 0); // system memory, never local memory
    let writeback = ggtt::encode_pte(physical, 3).unwrap();
    assert_eq!(
        writeback & ((1u64 << 53) | (1u64 << 52)),
        (1u64 << 53) | (1u64 << 52)
    );
    assert_eq!(ggtt::encode_pte(physical + 1, 2), None);
    assert_eq!(ggtt::encode_pte(1u64 << 46, 2), None);
    assert_eq!(ggtt::encode_pte(physical, 4), None);
}

#[test]
fn plans_real_firmware_dma_and_segregates_runtime_buffers() {
    let info = GuC::parse_meteor_lake(MTL_GUC).unwrap().info();
    let layout = ggtt::Layout::from_gmch(1 << 6).unwrap();
    let mapping = ggtt::FirmwareMapping::new(layout, &info).unwrap();
    assert_eq!(mapping.image.start, 0x3ee0_0000);
    assert_eq!(mapping.image.bytes, 323_584);
    assert_eq!(mapping.image.pages(), 79);
    assert_eq!(mapping.pte_flags, 1 | (1u64 << 53));
    assert_eq!(
        mapping.encode_page(0x1234_5000, 0),
        Some(0x1234_5000 | 1 | (1u64 << 53))
    );
    assert_eq!(
        mapping.encode_page(0x1234_5000, 78),
        Some(0x1239_3000 | 1 | (1u64 << 53))
    );
    assert_eq!(mapping.encode_page(0x1234_5000, 79), None);
    assert_eq!(mapping.dma.source_ggtt, 0x3ee0_0000);
    assert_eq!(mapping.dma.destination_wopcm, 0x2000);
    assert_eq!(mapping.dma.destination_high, 7 << 16);
    assert_eq!(mapping.dma.copy_bytes, 319_936);
    assert_eq!(mapping.dma.control, 0x0011_0011);

    let plan = ggtt::BootstrapPlan::new(layout, 0x20_0000, &info).unwrap();
    assert_eq!(plan.scratch.start, 0x20_0000);
    assert_eq!(plan.rsa.start, 0x20_1000);
    assert_eq!(plan.rsa.bytes, 4096);
    assert_eq!(plan.next_free, 0x20_2000);
    assert!(plan.rsa.start >= 0x20_0000);
    assert!(plan.rsa.start + plan.rsa.bytes as u64 <= ggtt::GUC_TOP);
    assert!(plan.rsa.start + plan.rsa.bytes as u64 <= mapping.image.start);
    assert!(ggtt::BootstrapPlan::new(layout, 8 << 20, &info).is_some());

    let four_gib = ggtt::Layout::from_gmch(3 << 6).unwrap();
    let high = ggtt::FirmwareMapping::new(four_gib, &info).unwrap();
    assert_eq!(high.image.start, ggtt::GUC_TOP);
}

#[test]
fn normal_allocator_respects_pin_bias_and_reserved_firmware_window() {
    let layout = ggtt::Layout::from_gmch(1 << 6).unwrap();
    let firmware_start = layout.address_bytes - ggtt::FIRMWARE_RESERVE_BYTES;
    let mut allocator = ggtt::NormalAllocator::new(layout, 0x20_0000).unwrap();
    let region = allocator.allocate(4097).unwrap();
    assert_eq!(region.start, 0x20_0000);
    assert_eq!(region.bytes, 8192);
    assert_eq!(allocator.next_free(), 0x20_2000);
    assert_eq!(ggtt::NormalAllocator::new(layout, 0), None);
    assert_eq!(ggtt::NormalAllocator::new(layout, 0x20_0001), None);

    let mut full = ggtt::NormalAllocator::new(layout, (firmware_start - 4096) as u32).unwrap();
    assert!(full.allocate(4096).is_some());
    assert_eq!(full.next_free(), firmware_start);
    assert_eq!(full.allocate(4096), None);
}

#[test]
fn accepts_firmware_locked_meteor_lake_wopcm_without_guc_privilege() {
    // WOPCM inputs model 8086:7d45. The GGTT below is an initially empty
    // RAM table. Its contents and readback do not come from the device.
    let locked = wopcm::Wopcm::parse(0x000d_0001, 0x0020_0003, 0x4000_0900).unwrap();
    assert!(!locked.guc_privileged);
    assert_eq!(locked.guc_base, 0x20_0000);
    assert_eq!(locked.guc_bytes, 832 << 10);
    let info = GuC::parse_meteor_lake(MTL_GUC).unwrap().info();
    let layout = ggtt::Layout::from_gmch(3 << 6).unwrap();
    let plan = locked.bootstrap(layout, &info).unwrap();
    assert_eq!(plan.scratch.start, 0xd_0000);
    assert_eq!(plan.rsa.start, 0xd_1000);
    let mut table = ShadowTable::new(layout);
    let index = (plan.firmware.image.start / ggtt::PAGE_BYTES) as usize;
    assert!(ggtt::probe_firmware_entry(&mut table, layout, &plan.firmware, 0x1234_5000).is_ok());
    assert_eq!(table.writes, 2);
    assert_eq!(table.entries[index], 0);

    for (size, offset) in [(0xd_0000, 0x20_0003), (0xd_0001, 0x20_0002)] {
        assert_eq!(
            wopcm::Wopcm::parse(size, offset, 0x4000_0900),
            Err(wopcm::Error::NotLocked)
        );
    }
    assert_eq!(
        wopcm::Wopcm::parse(u32::MAX, u32::MAX, 0),
        Err(wopcm::Error::InvalidLayout)
    );
}

#[test]
fn parses_locked_wopcm_and_enforces_firmware_capacity() {
    let info = GuC::parse_meteor_lake(MTL_GUC).unwrap().info();
    let parsed = wopcm::Wopcm::parse((1 << 20) | 1, 0x4_0000 | 1, 1 << 29).unwrap();
    assert!(parsed.guc_privileged);
    assert_eq!(parsed.guc_base, 0x4_0000);
    assert_eq!(parsed.guc_bytes, 1 << 20);
    assert_eq!(parsed.pin_bias(), 1 << 20);
    let layout = ggtt::Layout::from_gmch(1 << 6).unwrap();
    assert!(parsed.bootstrap(layout, &info).is_ok());

    assert_eq!(
        wopcm::Wopcm::parse(1 << 20, 0x4_0000 | 1, 1 << 29).unwrap_err(),
        wopcm::Error::NotLocked
    );
    assert_eq!(
        wopcm::Wopcm::parse((1 << 20) | 1, 0x4_0000, 1 << 29).unwrap_err(),
        wopcm::Error::NotLocked
    );
    assert_eq!(
        wopcm::Wopcm::parse((1 << 20) | 1, 1, 1 << 29).unwrap_err(),
        wopcm::Error::InvalidLayout
    );
    assert_eq!(
        wopcm::Wopcm::parse((8 << 20) | 1, 0x4_0000 | 1, 1 << 29).unwrap_err(),
        wopcm::Error::InvalidLayout
    );
    let small = wopcm::Wopcm::parse((256 << 10) | 1, 0x4000 | 1, 0).unwrap();
    assert_eq!(
        small.bootstrap(layout, &info).unwrap_err(),
        wopcm::Error::FirmwareDoesNotFit
    );
}

struct ShadowTable {
    entries: Vec<u64>,
    writes: usize,
    change_on_recheck: Option<u32>,
    fail_first_write: bool,
    fail_restore: bool,
    corrupt_present_reads: bool,
}

impl ShadowTable {
    fn new(layout: ggtt::Layout) -> Self {
        Self {
            entries: vec![0; layout.entries() as usize],
            writes: 0,
            change_on_recheck: None,
            fail_first_write: false,
            fail_restore: false,
            corrupt_present_reads: false,
        }
    }
}

impl ggtt::EntryTable for ShadowTable {
    fn read(&mut self, index: u32) -> Option<u64> {
        let value = *self.entries.get(index as usize)?;
        if self.change_on_recheck == Some(index) {
            self.entries[index as usize] = 1;
        }
        Some(if self.corrupt_present_reads && value != 0 {
            value ^ 0x4000
        } else {
            value
        })
    }

    fn write(&mut self, index: u32, value: u64) -> bool {
        self.writes += 1;
        if (self.fail_first_write && self.writes == 1) || (self.fail_restore && self.writes >= 2) {
            return false;
        }
        let Some(entry) = self.entries.get_mut(index as usize) else {
            return false;
        };
        *entry = value;
        true
    }
}

#[test]
fn ggtt_probe_verifies_and_restores_or_reports_uncertain_state() {
    let info = GuC::parse_meteor_lake(MTL_GUC).unwrap().info();
    let layout = ggtt::Layout::from_gmch(1 << 6).unwrap();
    let mapping = ggtt::FirmwareMapping::new(layout, &info).unwrap();
    let index = (mapping.image.start / ggtt::PAGE_BYTES) as usize;
    let physical = 0x1234_5000;
    let expected = mapping.encode_page(physical, 0).unwrap();

    let mut table = ShadowTable::new(layout);
    assert_eq!(
        ggtt::probe_firmware_entry(&mut table, layout, &mapping, physical),
        Ok(ggtt::ProbeResult {
            page_offset: 0,
            pte: expected
        })
    );
    assert_eq!(table.entries[index], 0);
    assert_eq!(table.writes, 2);

    let mut table = ShadowTable::new(layout);
    table.entries[index..index + 512].fill(1);
    assert_eq!(
        ggtt::probe_firmware_entry(&mut table, layout, &mapping, physical),
        Err(ggtt::ProbeError::Occupied {
            present: 512,
            longest_free: 0,
            uniform: true
        })
    );
    assert_eq!(table.writes, 0);

    let mut table = ShadowTable::new(layout);
    table.fail_first_write = true;
    assert_eq!(
        ggtt::probe_firmware_entry(&mut table, layout, &mapping, physical),
        Err(ggtt::ProbeError::WriteFailed)
    );
    assert_eq!(table.entries[index], 0);

    let mut table = ShadowTable::new(layout);
    table.corrupt_present_reads = true;
    assert_eq!(
        ggtt::probe_firmware_entry(&mut table, layout, &mapping, physical),
        Err(ggtt::ProbeError::ReadbackMismatch)
    );
    assert_eq!(table.entries[index], 0);

    let mut table = ShadowTable::new(layout);
    table.fail_restore = true;
    assert_eq!(
        ggtt::probe_firmware_entry(&mut table, layout, &mapping, physical),
        Err(ggtt::ProbeError::RestoreFailed)
    );

    let tiny = ggtt::Layout {
        table_bytes: 8,
        address_bytes: 4096,
    };
    let mut table = ShadowTable::new(tiny);
    assert_eq!(
        ggtt::probe_firmware_entry(&mut table, tiny, &mapping, physical),
        Err(ggtt::ProbeError::OutOfBounds)
    );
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

#[test]
fn probes_only_a_rechecked_empty_run_inside_the_root_guc_slot() {
    let info = GuC::parse_meteor_lake(MTL_GUC).unwrap().info();
    let layout = ggtt::Layout::from_gmch(3 << 6).unwrap();
    let mapping = ggtt::FirmwareMapping::new(layout, &info).unwrap();
    let first = (mapping.image.start / ggtt::PAGE_BYTES) as usize;
    let end = first + 512;
    let last = end - mapping.image.pages();
    let mut table = ShadowTable::new(layout);
    let probe =
        |table: &mut ShadowTable| ggtt::probe_firmware_entry(table, layout, &mapping, 0x4000);
    // Non-present but nonzero entries are also reserved. A one-page hole is insufficient.
    table.entries[first..last].fill(0x2000);
    table.entries[first + 1] = 0;
    table.entries[first + 2] = 1;
    let before = table.entries.clone();
    assert_eq!(
        probe(&mut table).unwrap().page_offset as usize,
        last - first
    );
    assert_eq!(table.entries, before);
    assert_eq!(table.writes, 2);

    table.writes = 0;
    table.entries[last] = 1;
    assert_eq!(
        probe(&mut table),
        Err(ggtt::ProbeError::Occupied {
            present: 2,
            longest_free: 78,
            uniform: false
        })
    );
    table.entries[last] = u64::MAX;
    assert_eq!(probe(&mut table), Err(ggtt::ProbeError::Unreadable));
    table.entries[last] = 0;
    table.change_on_recheck = Some(last as u32);
    assert_eq!(probe(&mut table), Err(ggtt::ProbeError::Changed));
    assert_eq!(table.entries[last], 1);
    assert_eq!(table.writes, 0);
}
