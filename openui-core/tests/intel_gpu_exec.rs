//! Host-side verification of the pure GuC/HXG/MI/LRC/ADS logic that the
//! Meteor Lake execution path depends on. These tests cannot prove hardware
//! behavior; they pin every encoder and state machine against the extracted
//! xe protocol so a hardware failure points at silicon, not arithmetic.

extern crate alloc;

#[path = "../../kernel/src/drivers/intel_gpu/ads.rs"]
mod ads;
#[path = "../../kernel/src/drivers/intel_gpu/bootseq.rs"]
mod bootseq;
#[path = "../../kernel/src/drivers/intel_gpu/ggtt.rs"]
mod ggtt;
#[path = "../../kernel/src/drivers/intel_gpu/hxg.rs"]
mod hxg;
#[path = "../../kernel/src/drivers/intel_gpu/lrc.rs"]
mod lrc;
#[path = "../../kernel/src/drivers/intel_gpu/mi.rs"]
mod mi;
#[path = "../../kernel/src/drivers/intel_gpu/regs.rs"]
mod regs;
#[path = "../../kernel/src/drivers/intel_gpu/spans.rs"]
mod spans;
#[path = "../../kernel/src/drivers/intel_gpu/blt_vm.rs"]
mod blt_vm;
#[path = "../../kernel/src/drivers/intel_gpu/firmware.rs"]
mod firmware;

// ---------- HXG / CTB protocol ----------

#[test]
fn self_cfg_encodes_key_len_and_value() {
    let msg = hxg::self_cfg64(hxg::KLV_H2G_CTB_ADDR, 0x1_2345_6000);
    assert_eq!(msg[0], hxg::ACTION_HOST2GUC_SELF_CFG);
    assert_eq!(msg[1], (0x0902 << 16) | 2);
    assert_eq!(msg[2], 0x2345_6000);
    assert_eq!(msg[3], 1);

    let msg = hxg::self_cfg32(hxg::KLV_G2H_CTB_SIZE, 128 * 1024);
    assert_eq!(msg[1], (0x0907 << 16) | 1);
    assert_eq!(msg[2], 128 * 1024);
    assert_eq!(msg[3], 0);
}

#[test]
fn control_ctb_enable_matches_abi() {
    let msg = hxg::control_ctb(true);
    assert_eq!(msg[0], hxg::ACTION_HOST2GUC_CONTROL_CTB);
    assert_eq!(msg[1], hxg::CTB_CONTROL_ENABLE);
}

#[test]
fn register_context_layout_is_twelve_dwords() {
    let desc: u64 = 1 | (3 << 3) | 0x4000_5000;
    let action = hxg::register_context_action(7, 3, 1, desc);
    assert_eq!(action.len(), 12);
    assert_eq!(action[0], hxg::ACTION_REGISTER_CONTEXT);
    assert_eq!(action[1], hxg::CONTEXT_REGISTRATION_FLAG_KMD);
    assert_eq!(action[2], 7); // guc id
    assert_eq!(action[3], 3); // copy class
    assert_eq!(action[4], 1); // submit mask
    assert_eq!(&action[5..10], &[0, 0, 0, 0, 0]); // no workqueue for KMD
    assert_eq!(action[10], desc as u32);
    assert_eq!(action[11], (desc >> 32) as u32);
}

#[test]
fn policies_encode_four_klvs() {
    let mut out = [0u32; 12];
    let len = hxg::update_policies_action(3, hxg::CLIENT_PRIORITY_KMD_NORMAL, 1000, 500_000, &mut out);
    assert_eq!(len, 10);
    assert_eq!(out[0], hxg::ACTION_HOST2GUC_UPDATE_CONTEXT_POLICIES);
    assert_eq!(out[1], 3);
    // KLV encoding: key in high 16, length 1 in low 16, then value.
    assert_eq!(out[2], (0x2003 << 16) | 1);
    assert_eq!(out[3], 2); // KMD_NORMAL
    assert_eq!(out[4], (0x2001 << 16) | 1);
    assert_eq!(out[5], 1000);
    assert_eq!(out[6], (0x2002 << 16) | 1);
    assert_eq!(out[7], 500_000);
    assert_eq!(out[8], (0x2005 << 16) | 1);
    assert_eq!(out[9], 0);
}

#[test]
fn h2g_ring_write_publish_and_wrap() {
    let mut cmds = vec![0u32; hxg::CTB_H2G_BUFFER_DWORDS as usize];
    let mut h2g = hxg::H2g::new();
    let action = hxg::sched_context_action(0);
    // First write at tail 0: header + 2 payload dwords = 3 total.
    let outcome = h2g.write(&mut cmds, &action, 1, true).unwrap();
    assert_eq!(
        outcome,
        hxg::WriteOutcome::Written { published_tail: 3 }
    );
    assert_eq!(cmds[0] & 0xff, 2); // payload len 2 in header
    assert_eq!((cmds[0] >> 16) as u16, 1); // fence
    assert_eq!(cmds[1], hxg::ACTION_SCHED_CONTEXT); // hxg header: type request
    assert_eq!(cmds[1] & hxg::ACTION_MASK, hxg::ACTION_SCHED_CONTEXT);
    assert_eq!(cmds[2], 0); // guc id
    // Space accounting: head 0, tail 3 in 4096-dword ring.
    assert_eq!(h2g.space(0), 4096 - 3 - 1);

    // Drive the tail near the end and force a wrap.
    h2g.tail = hxg::CTB_H2G_BUFFER_DWORDS - 2;
    let outcome = h2g.write(&mut cmds, &action, 2, false).unwrap();
    assert_eq!(outcome, hxg::WriteOutcome::Wrapped { published_tail: 0 });
    assert_eq!(h2g.tail, 0);
    // Slack was zeroed.
    assert_eq!(cmds[(hxg::CTB_H2G_BUFFER_DWORDS - 1) as usize], 0);
    // Retry now fits at the start.
    let outcome = h2g.write(&mut cmds, &action, 2, false).unwrap();
    assert_eq!(
        outcome,
        hxg::WriteOutcome::Written { published_tail: 3 }
    );
}

#[test]
fn g2h_read_pops_messages_across_wrap() {
    let mut cmds = vec![0u32; hxg::CTB_G2H_BUFFER_DWORDS as usize];
    // Build a response message at ring position 10: fence 9, len 3.
    cmds[10] = (9 << 16) | 3;
    cmds[11] = (1 << 31) | (hxg::TYPE_RESPONSE_SUCCESS << 28);
    cmds[12] = 0xaa;
    cmds[13] = 0xbb;
    let mut g2h = hxg::G2h::new();
    g2h.head = 10;
    let mut out = [0u32; 260];
    let desc_tail = 14;
    let (msg, new_head) = g2h.read(&cmds, desc_tail, &mut out).unwrap();
    assert_eq!(msg.fence, 9);
    assert_eq!(msg.len_dwords, 3);
    assert_eq!(new_head, 14);
    assert_eq!(out[0] & hxg::TYPE, hxg::TYPE_RESPONSE_SUCCESS << 28);
    assert_eq!(out[1], 0xaa);
    // Empty ring yields nothing.
    assert!(g2h.read(&cmds, 14, &mut out).is_none());
}

#[test]
fn descriptor_field_offsets_match_ctb_abi() {
    // The publish paths in the kernel read and write through these shared
    // constants: head is consumer-owned, tail producer-owned. A drain that
    // publishes head into the tail slot corrupts the firmware's produce
    // position, which is exactly the failure these values must rule out.
    assert_eq!(hxg::CTB_DESC_HEAD, 0);
    assert_eq!(hxg::CTB_DESC_TAIL, 4);
    assert_eq!(hxg::CTB_DESC_STATUS, 8);
    assert!(hxg::CTB_DESC_HEAD != hxg::CTB_DESC_TAIL);
}

#[test]
fn g2h_multi_message_drain_tracks_head_across_every_pop() {
    // Mirror of exec::drain_g2h's loop shape: the descriptor tail is frozen
    // at the end of the firmware's burst while the host pops one message at
    // a time, publishing each new head. The invariant under test: head
    // advances exactly by the consumed lengths and lands on the tail only
    // after the final message - never before, never beyond.
    let mut cmds = vec![0u32; hxg::CTB_G2H_BUFFER_DWORDS as usize];
    let events: [(u16, &[u32]); 3] = [
        (7, &[0x1000_0001, 0xaaaa]),
        (8, &[0x1000_0002]),
        (9, &[0x1000_0003, 0xbbbb, 0xcccc, 0xdddd]),
    ];
    // Serialize firmware-style: ctb header dword then payload, back to back.
    let mut cursor = 0usize;
    let mut pop_heads = Vec::new();
    for &(fence, payload) in &events {
        cmds[cursor] = (u32::from(fence) << 16) | payload.len() as u32;
        for (i, &dword) in payload.iter().enumerate() {
            cmds[cursor + 1 + i] = dword;
        }
        cursor += 1 + payload.len();
        pop_heads.push(cursor as u32);
    }
    let desc_tail = cursor as u32;

    let mut g2h = hxg::G2h::new();
    let mut out = [0u32; 260];
    for (round, &(fence, payload)) in events.iter().enumerate() {
        let (msg, new_head) = g2h
            .read(&cmds, desc_tail, &mut out)
            .unwrap_or_else(|| panic!("message {} lost", round));
        assert_eq!(msg.fence, fence);
        assert_eq!(msg.len_dwords as usize, payload.len());
        for (i, &dword) in payload.iter().enumerate() {
            assert_eq!(out[i], dword, "payload mismatch in message {}", round);
        }
        assert_eq!(new_head, pop_heads[round]);
    }
    // Everything consumed: head equals tail, so the ring reports empty even
    // though the frozen descriptor tail is unchanged.
    assert_eq!(g2h.head, desc_tail);
    assert!(g2h.read(&cmds, desc_tail, &mut out).is_none());
}

#[test]
fn g2h_drain_across_wrap_preserves_message_boundaries() {
    // A message straddling the ring end must pop as one unit, and the
    // following message must start exactly where it ends. This exercises the
    // two-half copy with head positions near the wrap point.
    let size = hxg::CTB_G2H_BUFFER_DWORDS;
    let mut cmds = vec![0u32; size as usize];
    let start = size - 2; // header + first payload dword before the wrap
    let first: [u32; 4] = [0x1111, 0x2222, 0x3333, 0x4444];
    cmds[start as usize] = (5 << 16) | first.len() as u32;
    for (i, &dword) in first.iter().enumerate() {
        cmds[(start as usize + 1 + i) % size as usize] = dword;
    }
    let after_first = (start + 1 + first.len() as u32) % size;
    let second: [u32; 2] = [0x5555, 0x6666];
    cmds[after_first as usize] = (6 << 16) | second.len() as u32;
    for (i, &dword) in second.iter().enumerate() {
        cmds[(after_first as usize + 1 + i) % size as usize] = dword;
    }
    let desc_tail = (after_first + 1 + second.len() as u32) % size;

    let mut g2h = hxg::G2h::new();
    g2h.head = start;
    let mut out = [0u32; 260];
    let (msg, new_head) = g2h.read(&cmds, desc_tail, &mut out).unwrap();
    assert_eq!(msg.fence, 5);
    assert_eq!(new_head, after_first);
    for (i, &dword) in first.iter().enumerate() {
        assert_eq!(out[i], dword);
    }
    let (msg, new_head) = g2h.read(&cmds, desc_tail, &mut out).unwrap();
    assert_eq!(msg.fence, 6);
    assert_eq!(new_head, desc_tail);
    for (i, &dword) in second.iter().enumerate() {
        assert_eq!(out[i], dword);
    }
    assert!(g2h.read(&cmds, desc_tail, &mut out).is_none());
}

// ---------- MI encoders ----------

#[test]
fn proof_batch_is_dword_exact() {
    let pattern = [0x1337_c0deu32, 0x5eed_5eed];
    let mut batch = [0u32; 64];
    let len = mi::ProofBatch::emit(&mut batch, 0x40_0000, &pattern, 0x40_0100, 0x600d_f00d).unwrap();
    // arb disable + 2 stores*4 + flush*4 + arb enable + ui triple = 1+8+4+1+3
    assert_eq!(len, 17);
    assert_eq!(batch[0], mi::MI_ARB_ON_OFF | mi::MI_ARB_DISABLE);
    // First store: GGTT flag + length encoding, addr low/high, value.
    assert_eq!(batch[1], mi::MI_STORE_DATA_IMM | mi::MI_SDI_GGTT | 2);
    assert_eq!(batch[2], 0x40_0000);
    assert_eq!(batch[3], 0);
    assert_eq!(batch[4], 0x1337_c0de);
    assert_eq!(batch[6], 0x40_0004);
    assert_eq!(batch[8], 0x5eed_5eed);
    // Flush immediate store of the fence value.
    let flush = mi::MI_FLUSH_DW | mi::MI_FLUSH_DW_OP_STOREDW | mi::MI_FLUSH_IMM_DW;
    assert_eq!(batch[9], flush);
    assert_eq!(batch[10], 0x40_0100 | mi::MI_FLUSH_DW_USE_GTT);
    assert_eq!(batch[12], 0x600d_f00d);
    assert_eq!(batch[13], mi::MI_ARB_ON_OFF | mi::MI_ARB_ENABLE);
    assert_eq!(batch[14], mi::MI_USER_INTERRUPT);
    assert_eq!(batch[15], mi::MI_ARB_ON_OFF | mi::MI_ARB_ENABLE);
    assert_eq!(batch[16], mi::MI_ARB_CHECK);
}

// ---------- LRC construction ----------

#[test]
fn xcs_restore_stream_decodes_correctly() {
    let mut image = [0u32; 1024];
    let written = lrc::set_offsets(&mut image, lrc::offsets_table(lrc::EngineClass::Copy), regs::BLT_RING_BASE);
    assert!(written > 10);
    // First command: skip 1, then LRI(13, posted) header.
    assert_eq!(image[0], 0); // skipped slot
    let lri = image[1];
    assert_eq!(lri & 0xffc0_0000, mi::MI_LOAD_REGISTER_IMM & 0xffc0_0000);
    assert_ne!(lri & mi::MI_LRI_FORCE_POSTED, 0);
    // Thirteen registers follow as reg/value pairs.
    assert_eq!(image[2], regs::BLT_RING_BASE + 0x244);
    assert_eq!(image[4], regs::BLT_RING_BASE + 0x034); // RING_HEAD
    assert_eq!(image[6], regs::BLT_RING_BASE + 0x030); // RING_TAIL
    assert_eq!(image[8], regs::BLT_RING_BASE + 0x038); // RING_START
    assert_eq!(image[10], regs::BLT_RING_BASE + 0x03c); // RING_CTL
    // Second group: LRI(9) at index 29 (2 + 13*2 + 1(skip5 lands at 28+5))
    // Exact indexes verified through the context-control index constants:
    // CTX_RING_HEAD dword index in the image must hold RING_HEAD's value slot.
    assert_eq!(image[lrc::CTX_RING_HEAD - 1], regs::BLT_RING_BASE + 0x034);
    assert_eq!(image[lrc::CTX_RING_TAIL - 1], regs::BLT_RING_BASE + 0x030);
    assert_eq!(image[lrc::CTX_RING_START - 1], regs::BLT_RING_BASE + 0x038);
    assert_eq!(image[lrc::CTX_RING_CTL - 1], regs::BLT_RING_BASE + 0x03c);
    assert_eq!(image[lrc::CTX_BB_PER_CTX_PTR - 1], regs::BLT_RING_BASE + 0x1c0);
    // Batch end terminates the stream.
    assert_eq!(image[written - 1], mi::MI_BATCH_BUFFER_END | 1);
}

#[test]
fn lrc_image_layout_and_fields() {
    let layout = lrc::Layout::new(lrc::EngineClass::Copy);
    assert_eq!(layout.pages(), 7);
    assert_eq!(layout.pphwsp_offset(), 16 * 1024);
    assert_eq!(layout.regs_offset(), 16 * 1024 + 4096);
    let bo_ggtt = 0x20_0000u32;
    let mut mem = vec![0u8; layout.total_bytes];
    let tail = lrc::init_image(&mut mem, &layout, lrc::EngineClass::Copy, bo_ggtt, regs::BLT_RING_BASE);
    assert_eq!(tail, 8);
    // Initial ring content: arbitration enable pair.
    assert_eq!(
        u32::from_le_bytes(mem[0..4].try_into().unwrap()),
        mi::MI_ARB_ON_OFF | mi::MI_ARB_ENABLE
    );
    // Context image ring registers.
    let dword = |idx: usize| u32::from_le_bytes(
        mem[layout.regs_offset() + idx * 4..layout.regs_offset() + idx * 4 + 4]
            .try_into()
            .unwrap(),
    );
    assert_eq!(dword(lrc::CTX_RING_START), bo_ggtt);
    assert_eq!(dword(lrc::CTX_RING_HEAD), 0);
    assert_eq!(dword(lrc::CTX_RING_TAIL), 0);
    assert_eq!(
        dword(lrc::CTX_RING_CTL),
        lrc::ring_ctl_size(16 * 1024) | lrc::RING_VALID
    );
    assert_eq!(lrc::ring_ctl_size(16 * 1024), 12 * 1024);
    // Workaround batch points one-past-address (valid bit) at the last page.
    let wa = layout.wa_bb_offset() as u32;
    assert_eq!(dword(lrc::CTX_BB_PER_CTX_PTR), bo_ggtt + wa + 1);
    // Context control inhibits sync switch + restore, masked write.
    let cc = dword(lrc::CTX_CONTEXT_CONTROL);
    assert_eq!(cc, 0x0009_0009); // CTXT_SR_CTL mask + value, bits 3 and 0
    assert_eq!(dword(0x71), 0x0100_0000); // MTL saved MI_MODE clears STOP_RING
    let bits = lrc::CTX_CTRL_INHIBIT_SYN_CTX_SWITCH | lrc::CTX_CTRL_ENGINE_CTX_RESTORE_INHIBIT;
    assert_eq!(cc, (bits << 16) | bits);
    // Descriptor: valid + legacy 64b + PPHWSP address.
    let desc = lrc::descriptor(bo_ggtt, false);
    assert_eq!(lrc::descriptor(0x108a_0000, false), 0x108a_4019);
    assert_eq!(lrc::descriptor(0x108a_0000, true), 0x108a_4119);
    assert_eq!(desc & 1, 1);
    assert_eq!((desc >> 3) & 3, 3);
    assert_eq!(desc & !0xfff, u64::from(bo_ggtt) + 16 * 1024);
}

#[test]
fn ring_write_appends_and_pads_to_qword() {
    let layout = lrc::Layout::new(lrc::EngineClass::Copy);
    let mut ring = vec![0u8; layout.ring_bytes];
    // 3-dword write at tail 8 -> 12 bytes, padded to 16: new tail 24.
    let data = [0xaa, 0xbb, 0xcc];
    let tail = lrc::write_ring(&mut ring, layout.ring_bytes, 8, &data);
    assert_eq!(tail, 24);
    assert_eq!(u32::from_le_bytes(ring[8..12].try_into().unwrap()), 0xaa);
    assert_eq!(u32::from_le_bytes(ring[20..24].try_into().unwrap()), mi::MI_NOOP);
    // Even-qword write does not pad.
    let data = [1, 2];
    let tail = lrc::write_ring(&mut ring, layout.ring_bytes, tail, &data);
    assert_eq!(tail, 32);
    // Wrap: write near the end.
    let end = layout.ring_bytes as u32;
    let data = [9u32; 4];
    let tail = lrc::write_ring(&mut ring, layout.ring_bytes, end - 8, &data);
    assert_eq!(tail, 8); // 16 bytes from end-8 wraps to 8
    assert_eq!(u32::from_le_bytes(ring[(end - 8) as usize..][..4].try_into().unwrap()), 9);
    assert_eq!(u32::from_le_bytes(ring[0..4].try_into().unwrap()), 9);
}

// ---------- ADS ----------

fn test_engines() -> [ads::EngineInfo; 2] {
    [
        ads::EngineInfo {
            guc_class: 0,
            instance: 0,
            lrc_bytes: 14 * 4096,
            engine_state_bytes: 13 * 4096 - 384,
            regset: [
                ads::RegsetEntry { offset: 0x229c, flags: 0 },
                ads::RegsetEntry { offset: 0x2080, flags: 0 },
                ads::RegsetEntry { offset: 0x20a8, flags: 0 },
            ],
        },
        ads::EngineInfo {
            guc_class: 3,
            instance: 0,
            lrc_bytes: 2 * 4096,
            engine_state_bytes: 4096 - 384,
            regset: [
                ads::RegsetEntry { offset: 0x2229c, flags: 0 },
                ads::RegsetEntry { offset: 0x22080, flags: 0 },
                ads::RegsetEntry { offset: 0x220a8, flags: 0 },
            ],
        },
    ]
}

#[test]
fn ads_layout_sections_are_page_aligned() {
    let engines = test_engines();
    let layout = ads::AdsLayout::new(&engines, 0x801000).unwrap();
    assert_eq!(layout.golden_lrc_offset % 4096, 0);
    assert_eq!(layout.capture_offset % 4096, 0);
    assert_eq!(layout.private_data_offset % 4096, 0);
    // golden: render 14 pages + copy 2 pages = 16 pages after golden offset
    assert_eq!(layout.capture_offset, layout.golden_lrc_offset + 16 * 4096);
    assert_eq!(layout.private_data_offset, layout.capture_offset + 4096);
    assert_eq!(
        layout.total_bytes,
        layout.private_data_offset + 0x801000
    );
}

#[test]
fn ads_blob_content_landmarks() {
    let engines = test_engines();
    let layout = ads::AdsLayout::new(&engines, 0x801000).unwrap();
    let ggtt_base = 0x40_0000u32;
    let mut blob = vec![0u8; layout.golden_lrc_offset];
    ads::build(&mut blob, &layout, &engines, ggtt_base, 5).unwrap();
    let dword = |off: usize| u32::from_le_bytes(blob[off..off + 4].try_into().unwrap());

    // Enable masks: render class 0 and copy class 3 hold bit 0.
    let sysinfo = 4572 + 96;
    let masks = sysinfo + 16 * 32;
    assert_eq!(dword(masks), 1);
    assert_eq!(dword(masks + 3 * 4), 1);
    assert_eq!(dword(masks + 4), 0);
    // Mapping table: invalid (32) everywhere except the two engines.
    assert_eq!(blob[sysinfo], 0);
    assert_eq!(blob[sysinfo + 3 * 32], 0); // copy instance 0 maps to 0
    assert_eq!(blob[sysinfo + 1], 32);
    // Doorbell count in generic sysinfo slot 2.
    assert_eq!(dword(sysinfo + 16 * 32 + 16 * 4 + 8), 5);

    // Golden LRCA pointers: render first, copy after its 14 pages.
    let golden_lrca = 4572 - 4 - 64 - 64 - 4 - 4 - 4 + 4 * 5; // compute via struct offsets
    let _ = golden_lrca;
    // Use the exported constants indirectly: golden_context_lrca starts at
    // offset 4096+20+4 within guc_ads header.
    let glbase = 4096 + 20;
    assert_eq!(dword(glbase), ggtt_base + layout.golden_lrc_offset as u32);
    assert_eq!(
        dword(glbase + 3 * 4),
        ggtt_base + layout.golden_lrc_offset as u32 + 14 * 4096
    );
    // eng_state_size follows the 16 lrca entries.
    let essbase = glbase + 16 * 4;
    assert_eq!(dword(essbase), 13 * 4096 - 384);
    assert_eq!(dword(essbase + 3 * 4), 4096 - 384);

    // Capture slots all point at the null page.
    let null_capture = ggtt_base + layout.capture_offset as u32;
    let capture_instance = essbase + 16 * 4 + 8;
    for i in 0..32 {
        assert_eq!(dword(capture_instance + i * 4), null_capture);
    }

    // Regset entries for the copy engine: second engine, after render's three.
    let rs = layout.regset_offset;
    assert_eq!(dword(rs), 0x229c);
    assert_eq!(dword(rs + 16), 0x2080);
    assert_eq!(dword(rs + 32), 0x20a8);
    assert_eq!(dword(rs + 48), 0x2229c);
    assert_eq!(dword(rs + 64), 0x22080);
    assert_eq!(dword(rs + 80), 0x220a8);
    assert_eq!(dword(4), 3);
    assert_eq!(dword(3 * 32 * 8 + 4), 3);
    // The regset list slots in the header: class0inst0 at slot 0, class3 at 3*32*8.
    assert_eq!(dword(0), ggtt_base + layout.regset_offset as u32);
    assert_eq!(
        dword(3 * 32 * 8),
        ggtt_base + (layout.regset_offset + 48) as u32
    );

    // Private data pointer present, UM init zero.
    let private_field = 4096 + 20 + 64 + 64;
    assert_eq!(
        dword(private_field),
        ggtt_base + layout.private_data_offset as u32
    );
    assert_eq!(dword(private_field + 4), 0);
}

// ---------- boot sequence values ----------

#[test]
fn shim_flags_match_xelpg_expectations() {
    assert_eq!(bootseq::shim_flags(), (1 << 15) | (1 << 10) | (1 << 9) | (1 << 1));
}

#[test]
fn params_block_encodes_addresses_in_pages() {
    let params = bootseq::params(0x80_0000, 0x40_0000, 0x7d45, 0x04);
    // ADS: ggtt>>12 shifted left one into bits 21:1.
    assert_eq!(params[bootseq::CTL_ADS], (0x40_0000 >> 12) << 1);
    // Log: valid bit, buffer page in bits 31:12.
    assert_eq!(params[bootseq::CTL_LOG_PARAMS] & 1, 1);
    assert_eq!(params[bootseq::CTL_LOG_PARAMS] >> 12, 0x80_0000 >> 12);
    // Feature: lite restore only; SLPC stays off for the first proof.
    assert_eq!(params[bootseq::CTL_FEATURE], 1 << 4);
    assert_eq!(params[bootseq::CTL_DEVID], (0x7d45 << 16) | 4);
}

#[test]
fn load_done_decodes_terminal_states() {
    use bootseq::LoadState;
    // Ready: ukernel 0xf0 in bits 15:8.
    assert_eq!(load_done_ready(), LoadState::Ready);
    // In-progress states keep polling.
    assert_eq!(bootseq::load_done(0), LoadState::Progress);
    assert_eq!(
        bootseq::load_done(0x76 << 1), // bootrom jump passed, ukernel not ready
        LoadState::Progress
    );
    // Terminal bootrom RSA failure.
    match bootseq::load_done(0x50 << 1) {
        LoadState::Failed(raw) => assert_eq!(raw, 0x50 << 1),
        other => panic!("expected failure, got {:?}", other),
    }
    // Terminal ukernel init-data invalid.
    match bootseq::load_done(0x71 << 8) {
        LoadState::Failed(_) => {}
        other => panic!("expected failure, got {:?}", other),
    }
}

fn load_done_ready() -> bootseq::LoadState {
    bootseq::load_done(0xf0 << 8)
}

// ---------- GGTT hole allocator ----------

struct FakeTable {
    entries: std::collections::BTreeMap<u32, u64>,
}

impl ggtt::EntryTable for FakeTable {
    fn read(&mut self, index: u32) -> Option<u64> {
        Some(*self.entries.get(&index).unwrap_or(&0))
    }

    fn write(&mut self, index: u32, value: u64) -> bool {
        self.entries.insert(index, value);
        true
    }
}

#[test]
fn hole_allocator_never_touches_occupied_entries() {
    let mut table = FakeTable {
        entries: Default::default(),
    };
    // Scatter live entries: present bit set, distinct physical pages. Real
    // mappings never share one page, so they must stay untouchable.
    for (n, i) in [100u32, 101, 250, 4096].iter().enumerate() {
        table.entries.insert(*i, 0x10_0000 * (n as u64 + 1) | 1);
    }
    let mut bits = vec![0u8; 1024];
    let (mut alloc, stats) = ggtt::HoleAllocator::scan(&mut table, 0, 8192, &mut bits, None, 0).unwrap();
    assert_eq!(stats.scanned, 8192);
    assert_eq!(stats.live, 4);
    assert_eq!(stats.scratch, 0);
    assert_eq!(stats.allocatable, 8192 - 4);
    assert_eq!(stats.longest_free, 8192 - 4096 - 1);

    // Small allocation lands before the first occupied entry.
    let first = alloc.allocate(10).unwrap();
    assert_eq!(first.start, 0);
    // Second allocation continues after the first, never overlapping.
    let second = alloc.allocate(10).unwrap();
    assert!(second.start >= first.start + first.bytes as u64);
    // A large allocation must skip the fragmented low region entirely.
    let big = alloc.allocate(2000).unwrap();
    let big_start_entry = big.start / 4096;
    let big_end_entry = big_start_entry + 2000;
    for i in big_start_entry..big_end_entry {
        assert!(!table.entries.contains_key(&(i as u32)) || table.entries[&(i as u32)] == 0);
    }
    // No double allocation: bits are consumed.
    let third = alloc.allocate(10).unwrap();
    assert_ne!(third.start, first.start);
    assert_ne!(third.start, second.start);
}

#[test]
fn scratch_prefilled_ggtt_is_allocatable() {
    // The dominant scratch-fill pattern: thousands of entries with the
    // present bit set, all pointing at one shared dump page. No legitimate
    // mapping replicates like this, so the scratch class must be reusable.
    let mut table = FakeTable {
        entries: Default::default(),
    };
    let scratch_pte = 0x3_4000_0000 | 1; // present, one physical page
    for i in 0..6000u32 {
        table.entries.insert(i, scratch_pte);
    }
    // A few genuinely live entries interspersed: distinct pages, present.
    for i in [10u32, 2000, 5999] {
        table.entries.insert(i, 0x20_0000 * (i as u64 + 1) | 1);
    }
    let mut bits = vec![0u8; 1024];
    let (mut alloc, stats) = ggtt::HoleAllocator::scan(&mut table, 0, 8192, &mut bits, None, 0).unwrap();
    assert_eq!(stats.scratch_value, scratch_pte);
    assert_eq!(stats.scratch, 6000 - 3);
    assert_eq!(stats.live, 3);
    // Allocation succeeds over the scratch region but never covers the
    // live entries at 10, 2000 and 5999.
    let region = alloc.allocate(100).unwrap();
    let start_entry = region.start / 4096;
    assert!(start_entry + 100 <= 10 || start_entry > 10 && start_entry + 100 <= 2000 || start_entry > 2000);
    for live in [10u64, 2000, 5999] {
        assert!(live < start_entry || live >= start_entry + 100);
    }
}

#[test]
fn invalid_residue_is_reusable_but_live_entries_never_die() {
    // The documented Latitude boot state: every entry nonzero, most with
    // the present bit clear (inert garbage), some with it set. Present-clear
    // entries cannot back any active translation, so reuse is safe; scattered
    // present-set entries with distinct pages are live and never touched.
    let mut table = FakeTable {
        entries: Default::default(),
    };
    for i in 0..8192u32 {
        // Nonzero garbage with the present bit clear, varied content.
        table.entries.insert(i, 0xdead_0000 + u64::from(i) * 0x1000);
    }
    // Sprinkle live entries: present bit set, unique pages, no dominant value.
    for i in [500u32, 501, 1500, 4000, 4001, 7000] {
        table.entries.insert(i, 0x40_0000 * (i as u64 + 1) | 1);
    }
    let mut bits = vec![0u8; 1024];
    let (mut alloc, stats) = ggtt::HoleAllocator::scan(&mut table, 0, 8192, &mut bits, None, 0).unwrap();
    assert_eq!(stats.zero, 0);
    assert_eq!(stats.invalid, 8192 - 6);
    assert_eq!(stats.live, 6);
    assert_eq!(stats.scratch, 0);
    assert_eq!(stats.allocatable, 8192 - 6);
    // The ADS-sized contiguous hole this branch needs: the longest run
    // between live entries must host a 40-page object.
    assert!(stats.longest_free >= 40);
    let ads = alloc.allocate(40).unwrap();
    let start = ads.start / 4096;
    for live in [500u64, 501, 1500, 4000, 4001, 7000] {
        assert!(live < start || live >= start + 40);
    }
    // And nothing even larger fits anywhere: a full-table allocation fails
    // rather than overlapping live state.
    assert!(alloc.allocate(8192).is_none());
}

#[test]
fn uniform_fill_below_majority_stays_live() {
    // Anti-overreach guard: if a repeated present value does NOT dominate
    // the present entries, it is not scratch - no allocation may consume it.
    let mut table = FakeTable {
        entries: Default::default(),
    };
    // 100 entries of a repeated value but 200 distinct present entries.
    for i in 0..100u32 {
        table.entries.insert(i, 0x5_0000_0000 | 1);
    }
    for i in 100..300u32 {
        table.entries.insert(i, 0x30_0000 * u64::from(i) | 1);
    }
    let mut bits = vec![0u8; 1024];
    let (mut alloc, stats) = ggtt::HoleAllocator::scan(&mut table, 0, 8192, &mut bits, None, 0).unwrap();
    assert_eq!(stats.scratch, 0);
    assert_eq!(stats.scratch_value, 0);
    assert_eq!(stats.live, 300);
    let region = alloc.allocate(50).unwrap();
    // The allocation must start past the entire live prefix.
    assert!(region.start / 4096 >= 300);
}

#[test]
fn scanout_overlap_is_counted_and_preserved() {
    // Entries decoding into the scanout byte range are evidence that the
    // boot display scans through the GGTT. They carry distinct physical
    // pages, so they are live: counted, never allocated.
    let mut table = FakeTable {
        entries: Default::default(),
    };
    let fb_start = 0x4000_0000u64;
    let fb_end = fb_start + 1280 * 720 * 4;
    let mut phys = fb_start;
    let mut idx = 100u32;
    while phys < fb_end {
        table.entries.insert(idx, phys | 1);
        phys += 4096;
        idx += 1;
    }
    let mapped = idx - 100;
    let mut bits = vec![0u8; 1024];
    let (mut alloc, stats) =
        ggtt::HoleAllocator::scan(&mut table, 0, 8192, &mut bits, Some((fb_start, fb_end)), 0).unwrap();
    assert_eq!(stats.scanout_overlap, mapped);
    assert_eq!(stats.live, mapped);
    // Allocate around them: nothing may cover [100, 100+mapped).
    let region = alloc.allocate(50).unwrap();
    let start = region.start / 4096;
    assert!(start + 50 <= 100 || start >= 100 + u64::from(mapped));
}

#[test]
fn random_boot_residue_triggers_widening_and_still_preserves_scanout() {
    // The worst realistic boot state: every entry holds garbage, half with
    // the present bit set at random distinct pages. Conservative classes
    // fragment into tiny runs; the ADS fits only after widening. Scanout
    // entries stay untouchable even then.
    let mut table = FakeTable {
        entries: Default::default(),
    };
    let fb_start = 0x4000_0000u64;
    let fb_end = fb_start + 1280 * 720 * 4;
    let mut rng = 0x1234_5678_9abc_def0u64;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    for i in 0..8192u32 {
        // Distinct garbage physical pages outside the scanout range, the
        // present bit set roughly half the time.
        let phys = 0x8000_0000 + u64::from(i) * 4096;
        // Carry random reserved high bits as well as a random present bit.
        let value = phys | (next() & 0xffc0_0000_0000_0001) | (1 << 63);
        table.entries.insert(i, value);
    }
    // Overlay the true display mappings: consecutive scanout pages, present.
    let mut phys = fb_start;
    let mut idx = 200u32;
    while phys < fb_end {
        table.entries.insert(idx, phys | 1);
        phys += 4096;
        idx += 1;
    }
    let display_entries = idx - 200;
    let mut bits = vec![0u8; 1024];
    let (mut alloc, stats) = ggtt::HoleAllocator::scan(
        &mut table,
        0,
        8192,
        &mut bits,
        Some((fb_start, fb_end)),
        40,
    )
    .unwrap();
    assert!(stats.widened, "random residue must force the widened pass");
    assert_eq!(stats.scanout_overlap, display_entries);
    assert_eq!(stats.live, display_entries);
    // The ADS fits now, and never across the display entries.
    let ads = alloc.allocate(40).expect("widened scan must host the ADS");
    let start = ads.start / 4096;
    for live in 200u64..200 + u64::from(display_entries) {
        assert!(live < start || live >= start + 40);
    }
}

#[test]
fn conservative_scan_does_not_widen_unnecessarily() {
    let mut table = FakeTable {
        entries: Default::default(),
    };
    for i in [100u32, 200] {
        table.entries.insert(i, 0x20_0000 * (i as u64 + 1) | 1);
    }
    let mut bits = vec![0u8; 1024];
    let (_, stats) = ggtt::HoleAllocator::scan(&mut table, 0, 8192, &mut bits, None, 40).unwrap();
    assert!(!stats.widened);
    assert_eq!(stats.live, 2);
}

#[test]
fn pte_encoding_matches_xe_layout() {
    // present bit, PAT index in bits 52:53, 46-bit address mask.
    let pte = ggtt::encode_pte(0x1_2345_6000, ggtt::WB_PAT).unwrap();
    assert_eq!(pte & 1, 1);
    assert_eq!((pte >> 52) & 3, 3);
    assert_eq!(pte & 0x1_2345_6000, 0x1_2345_6000);
    // Addresses beyond bit 46 are rejected.
    assert!(ggtt::encode_pte(1u64 << 47, 0).is_none());
}

// ---------- end-to-end CT simulation ----------

/// Simulates host and firmware trading one register-context fast request and
/// one mode-done event across both rings entirely in memory.
#[test]
fn ct_roundtrip_in_memory() {
    let mut h2g_cmds = vec![0u32; hxg::CTB_H2G_BUFFER_DWORDS as usize];
    let mut g2h_cmds = vec![0u32; hxg::CTB_G2H_BUFFER_DWORDS as usize];
    let mut host_h2g = hxg::H2g::new();

    // Host writes a fast register request.
    let desc = 1 | (3 << 3) | 0x40_0000u64;
    let action = hxg::register_context_action(0, 3, 1, desc);
    let outcome = host_h2g.write(&mut h2g_cmds, &action, 0, false).unwrap();
    let hxg::WriteOutcome::Written { published_tail } = outcome else {
        panic!("expected written");
    };
    assert_eq!(published_tail, 13); // 12 payload + 1 header

    // "Firmware" reads the message at head 0.
    let mut fw = hxg::G2h {
        head: 0,
        size: hxg::CTB_H2G_BUFFER_DWORDS,
    };
    let mut out = [0u32; 260];
    let (msg, _head) = fw.read(&h2g_cmds, published_tail, &mut out).unwrap();
    assert_eq!(msg.len_dwords, 12);
    assert_eq!(out[0] & hxg::ACTION_MASK, hxg::ACTION_REGISTER_CONTEXT);
    assert_eq!(out[11], (desc >> 32) as u32);

    // Firmware posts a mode-done event in the g2h ring.
    // Use the actual GuC origin/type bits. H2g::write encodes host requests.
    g2h_cmds[..4].copy_from_slice(&[3, 0x9000_1002, 0, 1]);
    let published_tail = 4;

    // Host pops the event and matches it.
    let mut host_g2h = hxg::G2h::new();
    let (msg, new_head) = host_g2h.read(&g2h_cmds, published_tail, &mut out).unwrap();
    assert_eq!(msg.len_dwords, 3);
    assert_eq!(out[0] & hxg::ACTION_MASK, hxg::ACTION_SCHED_CONTEXT_MODE_DONE);
    assert_eq!(out[1], 0);
    assert_eq!(out[2], hxg::GUC_CONTEXT_ENABLE);
    assert_eq!(hxg::enable_result(&out[..3], 0), Some(Ok(())));
    assert_eq!(new_head, 4);
}

// ---------- MOCS and blitter encoders ----------

#[test]
fn mocs_table_matches_xe_mtl() {
    // Entry 9 is the uncached GO:mem index used for migration traffic.
    let (control, l3cc) = bootseq::MTL_MOCS[bootseq::MTL_UC_INDEX as usize];
    assert_eq!(control, (1 << 8) | (3 << 2)); // IG_PAT | L4_3_UC
    assert_eq!(l3cc, (1 << 6) | (1 << 4)); // GLBGO|UC, no LKUP on idx 6-9
    // Unused entries mirror index 1.
    assert_eq!(bootseq::MTL_MOCS[10], bootseq::MTL_MOCS[1]);
    // Global register layout: one control value per register.
    let (reg, value) = bootseq::mocs_global(9);
    assert_eq!(reg, 0x4000 + 9 * 4);
    assert_eq!(value, (1 << 8) | (3 << 2));
    // LNCF packing: two l3cc values per register, low entry first.
    let (reg, packed) = bootseq::mocs_lncf(4); // entries 8,9
    assert_eq!(reg, 0xb020 + 4 * 4);
    let low = bootseq::MTL_MOCS[8].1 as u32;
    let high = bootseq::MTL_MOCS[9].1 as u32;
    assert_eq!(packed, low | (high << 16));
}

#[test]
fn xy_fast_color_blt_layout() {
    let mut out = [0u32; 16];
    let len = mi::xy_fast_color_blt(&mut out, 0x80_0000, 5120, 640, 360, 0x00ff00ff, 9);
    assert_eq!(len, 16);
    assert_eq!((out[0] >> 22) & 0x7f, 0x44); // XY_FAST_COLOR_BLT opcode
    assert_eq!(out[0] & 0x3f, 14); // length field 16-2
    assert_eq!(out[0] & mi::XY_FAST_COLOR_BLT_DEPTH_32, mi::XY_FAST_COLOR_BLT_DEPTH_32);
    // MOCS index 9 in bits 27:21, pitch-1 low.
    assert_eq!((out[1] >> 21) & 0x7f, 9);
    assert_eq!(out[1] & 0xffff, 5119);
    assert_eq!(out[2], 0);
    assert_eq!(out[3], (360 << 16) | 640);
    assert_eq!(out[4], 0x80_0000);
    assert_eq!(out[5], 0);
    assert_eq!(out[6], 1 << 31); // system memory
    assert_eq!(out[7], 0x00ff00ff); // the fill color
    assert!(out[8..].iter().all(|&d| d == 0));
}

#[test]
fn xy_fast_copy_blt_dense_layout() {
    let mut out = [0u32; 10];
    let len = mi::xy_fast_copy_blt(&mut out, 0x40_0000, 0x80_0000, 2048);
    assert_eq!(len, 10);
    assert_eq!((out[0] >> 22) & 0x7f, 0x42); // opcode
    assert_eq!(out[0] & 0x3f, 8); // len 10-2
    // depth32 in bits 25:24, tile4 bits set, pitch in low bits.
    assert_eq!((out[1] >> 24) & 3, 3);
    assert_ne!(out[1] & (1 << 31), 0);
    assert_ne!(out[1] & (1 << 30), 0);
    assert_eq!(out[1] & 0xffff, 2048);
    assert_eq!(out[3], (1 << 16) | 512); // one row, width in pixels
    assert_eq!(out[4], 0x80_0000); // dst first
    assert_eq!(out[7], 2048); // src pitch
    assert_eq!(out[8], 0x40_0000); // src address
}

#[test]
fn xy_fast_copy_blt_full_frame_decomposition() {
    // 1280x720 dense frame: 900 pages exactly, one page-pitched command.
    let bytes = 720 * 1280 * 4u32;
    let mut out = [0u32; 40];
    let len = mi::xy_fast_copy_blt(&mut out, 0x40_0000, 0x80_0000, bytes);
    assert_eq!(len, 10);
    assert_eq!(out[1] & 0xffff, 4096); // page pitch
    assert_eq!(out[3] >> 16, 900); // rows
    assert_eq!(out[3] & 0xffff, 1024); // pitch in dwords
    assert_eq!(out[7], 4096); // src pitch
}

#[test]
fn xy_fast_copy_blt_oversize_plus_tail() {
    // Larger than one signed-16-bit pitch allows, with a sub-page tail:
    // bulk goes out page-pitched, the tail as a one-row linear copy.
    let bytes = 200_004u32;
    let mut out = [0u32; 40];
    let len = mi::xy_fast_copy_blt(&mut out, 0x40_0000, 0x80_0000, bytes);
    assert_eq!(len, 20); // two commands
    assert_eq!(out[1] & 0xffff, 4096);
    assert_eq!(out[3] >> 16, 48); // 48 pages = 196608 bytes
    // second command starts at dword 10, advanced by the chunk
    assert_eq!(out[10] & 0x3f, 8); // copy opcode length again
    assert_eq!(out[11] & 0xffff, 200_004 - 48 * 4096); // tail pitch = length
    assert_eq!(out[13] >> 16, 1); // one row
    assert_eq!(out[14], 0x80_0000 + 48 * 4096); // advanced dst
    assert_eq!(out[18], 0x40_0000 + 48 * 4096); // advanced src
}

#[test]
fn pipe_control_completion_matches_xe_render_packet() {
    // xe emit_pipe_imm_ggtt for a single queue: CS stall, global GTT,
    // QWORD post-sync immediate write, flush enable - exactly the six
    // dwords upstream emits at the end of every render/compute job.
    let mut out = [0u32; 6];
    let len = mi::emit_pipe_control_imm_ggtt(&mut out, 0x40_0180, 0xec5f_000d);
    assert_eq!(len, 6);
    assert_eq!(out[0], 0x7a00_0004);
    assert_eq!(out[1], 0x0110_4080);
    assert_eq!(out[2], 0x40_0180);
    assert_eq!(out[3], 0);
    assert_eq!(out[4], 0xec5f_000d);
    assert_eq!(out[5], 0);
}

#[test]
fn scanout_fence_has_its_own_address() {
    let mut packet = [0; 4];
    let slots = [mi::PROOF_SLOT, mi::SCANOUT_SLOT, mi::COPY_SLOT];
    assert_eq!(slots, [0x100, 0x110, 0x108]);
    for offset in slots {
        mi::emit_flush_imm_ggtt(&mut packet, 0x400000 + offset, 1, 0);
        assert_eq!(packet[1] & !mi::MI_FLUSH_DW_USE_GTT, 0x400000 + offset);
    }
}

#[test]
fn latitude_sixteen_rows_fit_the_pitch_field() {
    let mut out = [0; 20];
    let len = mi::xy_fast_copy_blt(&mut out, 0x400000, 0x800000, 16 * 5120);
    let mut bytes = 0;
    for cmd in out[..len].chunks_exact(10) {
        assert!(cmd[7] <= 65535);
        assert_eq!(cmd[1] & 0xffff, cmd[7]);
        bytes += cmd[7] * (cmd[3] >> 16);
    }
    assert_eq!(bytes, 16 * 5120);
}

#[test]
fn dense_desktop_merges_but_padded_dirty_rows_keep_both_offsets() {
    let all: Vec<_> = (0..720).map(|y| (y, 0, 1280)).collect();
    let plan = spans::plan_spans(&all, 1280, 720, 5120).unwrap();
    assert_eq!(plan, [spans::Copy { src: 0, dst: 0, bytes: 720 * 5120 }]);
    let plan = spans::plan_spans(&[(1, 0, 1280), (2, 0, 1280), (719, 1279, 1280)],
        1280, 720, 5376).unwrap();
    assert_eq!(plan.len(), 3);
    assert_eq!(plan[1], spans::Copy { src: 10240, dst: 10752, bytes: 5120 });
    assert_eq!(plan[2], spans::Copy { src: 720 * 5120 - 4, dst: 719 * 5376 + 5116, bytes: 4 });
    for bad in [(0, 0, 1281), (720, 0, 1), (0, 3, 2), (4, 5, 5)] {
        assert!(spans::plan_spans(&[bad], 1280, 720, 5120).is_none());
    }
    assert!(spans::plan_spans(&all, 1280, 720, 5116).is_none());
}

#[test]
fn bcs_pdp0_points_to_private_tables_and_resolves_noncontiguous_bar2() {
    let bar = 0x40_0000_0000;
    let vm = blt_vm::Layout::new(0x1_2345_6080, 5120 * 720, bar + 4096 + 16,
        1280, 720, 5120, bar, 256 << 20).unwrap();
    let mut mem = vec![0; vm.pages * 512];
    let phys = 0x2_0000_0000;
    let root = vm.build(phys, &mut mem, |i| 0x5000_0001 + u64::from(i) * 8192).unwrap();
    let layout = lrc::Layout::new(lrc::EngineClass::Copy);
    let mut image = vec![0; layout.total_bytes];
    lrc::init_image(&mut image, &layout, lrc::EngineClass::Copy, 0x10000000, regs::BLT_RING_BASE);
    lrc::set_pdp0(&mut image, &layout, root);
    let word = |idx: usize| {
        let at = layout.regs_offset() + idx * 4;
        u32::from_le_bytes(image[at..at+4].try_into().unwrap())
    };
    assert_eq!(word(0x30), regs::BLT_RING_BASE + 0x274);
    assert_eq!(word(0x32), regs::BLT_RING_BASE + 0x270);
    assert_eq!((u64::from(word(0x31)) << 32) | u64::from(word(0x33)), phys | 0x1b);
    let walk = |va: u32| {
        let mut entry = root;
        for shift in [39, 30, 21, 12] {
            let base = (entry & !4095) - phys;
            let idx = ((u64::from(va) >> shift) & 511) as usize;
            entry = mem[base as usize / 8 + idx];
            if entry & 1 == 0 { return None; }
        }
        Some((entry & !4095 | u64::from(va & 4095), entry & 4095))
    };
    assert_eq!(walk(vm.src), Some((0x1_2345_6080, 0x19)));
    assert_eq!(walk(vm.dst), Some((0x5000_2010, 0x13)));
    assert_eq!(walk(vm.dst + 899 * 4096), Some((0x5000_0010 + 900 * 8192, 0x13)));
    assert_eq!(walk(vm.dst - 4096), None);
    assert_eq!(walk(vm.dst + 901 * 4096), None);
    for bad in [0, 3, u64::MAX] {
        assert!(vm.build(phys, &mut mem, |_| bad).is_none());
    }
    assert!(blt_vm::Layout::new(0x1_2345_6080, 5120 * 720, bar + (256 << 20) - 4096,
        1280, 720, 5120, bar, 256 << 20).is_none());
}

#[test]
fn majority_fill_cannot_override_a_display_mapping() {
    let mut table = FakeTable { entries: (0..128).map(|i| (i, 0x80000001)).collect() };
    let mut bits = [0; 16];
    let (mut alloc, stats) = ggtt::HoleAllocator::scan(&mut table, 0, 128, &mut bits,
        Some((0x80000000, 0x80001000)), 8).unwrap();
    assert_eq!(stats.live, 128);
    assert!(alloc.allocate(1).is_none());
}

#[test]
fn live_ring_can_wrap_without_overwriting_the_consumer() {
    // Worst case is a page-pitched bulk command plus a short linear tail.
    let mut cmds = [0; 20];
    let dw = mi::xy_fast_copy_blt(&mut cmds, 0x200000, 0x800000, 65540);
    let batch = (spans::MAX_COPIES * dw + 8) * 4;
    assert!(batch <= lrc::RING_BYTES / 2);
    for tail in (0..lrc::RING_BYTES).step_by(8) {
        if tail + batch > lrc::RING_BYTES {
            assert!(batch < tail);
        }
    }
}

#[test]
fn guc_log_includes_header_before_advertised_regions() {
    let params = bootseq::params(0x800000, 0x900000, 0x7d45, 8);
    let log = params[bootseq::CTL_LOG_PARAMS];
    let crash = ((log >> 4) & 3) + 1;
    let event = ((log >> 6) & 15) + 1;
    let capture = ((log >> 10) & 3) + 1;
    assert_eq!(bootseq::EVENT_START_PAGE, 1 + crash as usize);
    assert_eq!(bootseq::LOG_PAGES, 1 + (crash + event + capture) as usize);
}

#[test]
fn fragmented_valid_mappings_outside_the_framebuffer_are_preserved() {
    let mut table = FakeTable {
        entries: (0..128).map(|i| (i, 0x80000000 + 4096 * u64::from(i) + u64::from(i & 1))).collect(),
    };
    let mut bits = [0; 16];
    let (mut alloc, stats) = ggtt::HoleAllocator::scan(&mut table, 0, 128, &mut bits,
        Some((0x40000000, 0x40400000)), 40).unwrap();
    assert!(stats.widened);
    assert_eq!(stats.live, 64);
    assert!(alloc.allocate(40).is_none());
    assert_eq!(alloc.allocate(1).unwrap().start, 0);
    assert_eq!(alloc.allocate(1).unwrap().start, 8192);
}

#[test]
fn meteor_lake_ring_setup_verifies_each_engine_before_submission() {
    let mut writes = Vec::new();
    let mut reads = Vec::new();
    let pages = [0x108c_0000, 0x108c_1000];
    let states = regs::prepare_rings(
        pages,
        |reg| {
            let preflight = reads.len() < 10;
            reads.push(reg);
            match reg {
                0x2209c | 0x209c if preflight => 0x100,
                _ if preflight => 0,
                0x2229c | 0x229c => 8,
                0x22080 => pages[0],
                0x2080 => pages[1],
                _ => 0,
            }
        },
        |reg, val| writes.push((reg, val)),
    ).unwrap();
    assert_eq!(writes, [
        (0x22098, u32::MAX), (0x22080, pages[0]),
        (0x2229c, 0x0008_0008), (0x2209c, 0x0100_0000),
        (0x2098, u32::MAX), (0x2080, pages[1]),
        (0x229c, 0x0008_0008), (0x209c, 0x0100_0000),
    ]);
    assert_eq!((reads[10], reads[15]), (0x2209c, 0x209c));
    assert!(states[0].ready(pages[0]));
    assert!(states[1].ready(pages[1]));
}

#[test]
fn ring_setup_refuses_live_invalid_or_aliased_state_without_writes() {
    let pages = [0x1000, 0x2000];
    for (reg, value, pair) in [
        (0x2203c, 0x3001, pages), (0x203c, 1, pages), (0x2209c, u32::MAX, pages),
        (0, 0, [0x1000, 0x1000]), (0, 0, [0, 0x2000]), (0, 0, [0x1000, 0x2004]),
    ] {
        assert!(regs::prepare_rings(pair, |r| if r == reg { value } else { 0 },
            |_, _| panic!("unexpected write")).is_err());
    }
}

#[test]
fn ring_setup_rolls_back_both_engines_on_stuck_render_stop_bit() {
    let mut writes = Vec::new();
    let mut reads = 0;
    let failed = regs::prepare_rings([0x1000, 0x2000], |reg| {
        reads += 1;
        match reg {
            0x2209c if reads <= 10 => 0x110,
            0x209c => 0x100, // STOP_RING never clears
            0x2229c if reads <= 10 => 0x40,
            0x2229c | 0x229c => 8,
            0x22080 if reads <= 10 => 0x3000,
            0x22080 => 0x1000,
            0x2080 if reads > 10 => 0x2000,
            _ => 0,
        }
    }, |reg, val| writes.push((reg, val))).unwrap_err();
    assert_eq!(failed.0, 0x2000);
    assert_eq!(&writes[8..], &[
        (0x209c, 0x0100_0100), (0x229c, 0x0008_0008), (0x2080, 0), (0x2098, 0),
        (0x2209c, 0x0100_0100), (0x2229c, 0x0008_0000), (0x22080, 0x3000), (0x22098, 0),
    ]);
}

#[test]
fn mode_done_checks_origin_type_context_and_runnable_state() {
    assert_eq!(hxg::enable_result(&[0x9000_1002, 0, 0], 0), Some(Err(0)));
    assert_eq!(hxg::enable_result(&[0x9000_1002, 0, 2], 0), Some(Err(2)));
    assert_eq!(hxg::enable_result(&[0x9000_1002, 0], 0), None);
    assert_eq!(hxg::enable_result(&[0x9000_1002, 1, 1], 0), None);
    for header in [0x1000_1002, 0xf000_1002, 0x9000_1008, 0x9000_1009] {
        assert_eq!(hxg::enable_result(&[header, 0, 1], 0), None);
    }
    for header in [0x9000_1008, 0x9000_1009, 0xe000_0004] {
        assert!(hxg::submission_error(header));
    }
    assert!(!hxg::submission_error(0x9000_1002));
}

#[test]
fn g2h_rejects_bad_tail_format_and_empty_payload_without_consuming() {
    let mut ring = hxg::G2h { head: 0, size: 4 };
    for (header, tail) in [(1, 4), (1, u32::MAX), (0x1001, 2), (0, 1), (3, 2)] {
        assert!(ring.read(&[header, 0, 0, 0], tail, &mut [0; 4]).is_none());
        assert_eq!(ring.head, 0);
    }
}
