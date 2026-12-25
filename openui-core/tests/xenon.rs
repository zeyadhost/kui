#![allow(dead_code)]

#[path = "../../kernel/src/arch/xenon/fdt.rs"]
mod fdt;

#[path = "../../kernel/src/arch/xenon/xenos.rs"]
mod xenos;

fn push_be32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn align4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

struct FdtBuilder {
    dt_struct: Vec<u8>,
    dt_strings: Vec<u8>,
}

impl FdtBuilder {
    fn new() -> Self {
        Self {
            dt_struct: Vec::new(),
            dt_strings: Vec::new(),
        }
    }

    fn string_offset(&mut self, name: &str) -> u32 {
        let off = self.dt_strings.len() as u32;
        self.dt_strings.extend_from_slice(name.as_bytes());
        self.dt_strings.push(0);
        off
    }

    fn begin_node(&mut self, name: &str) {
        push_be32(&mut self.dt_struct, 1);
        self.dt_struct.extend_from_slice(name.as_bytes());
        self.dt_struct.push(0);
        align4(&mut self.dt_struct);
    }

    fn end_node(&mut self) {
        push_be32(&mut self.dt_struct, 2);
    }

    fn prop(&mut self, name: &str, value: &[u8]) {
        let nameoff = self.string_offset(name);
        push_be32(&mut self.dt_struct, 3);
        push_be32(&mut self.dt_struct, value.len() as u32);
        push_be32(&mut self.dt_struct, nameoff);
        self.dt_struct.extend_from_slice(value);
        align4(&mut self.dt_struct);
    }

    fn prop_u32(&mut self, name: &str, v: u32) {
        self.prop(name, &v.to_be_bytes());
    }

    fn prop_str(&mut self, name: &str, s: &str) {
        let mut bytes = s.as_bytes().to_vec();
        bytes.push(0);
        self.prop(name, &bytes);
    }

    fn finish(mut self) -> Vec<u8> {
        push_be32(&mut self.dt_struct, 9);
        let off_mem_rsvmap: u32 = 40;
        let mem_rsvmap = [0u8; 16];
        let off_dt_struct = off_mem_rsvmap + mem_rsvmap.len() as u32;
        let size_dt_struct = self.dt_struct.len() as u32;
        let off_dt_strings = off_dt_struct + size_dt_struct;
        let size_dt_strings = self.dt_strings.len() as u32;
        let total_size = off_dt_strings + size_dt_strings;

        let mut blob = Vec::with_capacity(total_size as usize);
        push_be32(&mut blob, fdt::FDT_MAGIC);
        push_be32(&mut blob, total_size);
        push_be32(&mut blob, off_dt_struct);
        push_be32(&mut blob, off_dt_strings);
        push_be32(&mut blob, off_mem_rsvmap);
        push_be32(&mut blob, 17); // version
        push_be32(&mut blob, 16); // last_comp_version
        push_be32(&mut blob, 0); // boot_cpuid_phys
        push_be32(&mut blob, size_dt_strings);
        push_be32(&mut blob, size_dt_struct);
        blob.extend_from_slice(&mem_rsvmap);
        blob.extend_from_slice(&self.dt_struct);
        blob.extend_from_slice(&self.dt_strings);
        blob
    }
}

#[test]
fn xenos_tile_index_is_bijective_and_matches_libxenon_formula() {
    for (w, h) in [(640usize, 480usize), (1280usize, 720usize)] {
        let sw = xenos::tile_stride(w);
        let sh = xenos::tile_stride(h);
        let mut seen = vec![false; sw * sh];
        for y in 0..sh {
            for x in 0..sw {
                let idx = xenos::tile_index(x, y, sw);
                assert!(idx < seen.len(), "index {idx} out of range for ({x}, {y})");
                assert!(!seen[idx], "duplicate tile index {idx} at ({x}, {y})");
                seen[idx] = true;
            }
        }
        assert!(seen.into_iter().all(|v| v));
    }

    // Spot-check exact libxenon/Xenos 32x32 formula including the (y & 8) << 2 swizzle.
    assert_eq!(xenos::tile_index(0, 0, 640), 0);
    assert_eq!(xenos::tile_index(3, 0, 640), 3);
    assert_eq!(xenos::tile_index(0, 1, 640), 4);
    assert_eq!(xenos::tile_index(4, 0, 640), 8);
    assert_eq!(xenos::tile_index(0, 8, 640), 256 ^ 32);
    assert_eq!(xenos::tile_index(32, 0, 640), 1024);
    assert_eq!(xenos::tile_index(0, 32, 640), 32 * 640);
}

#[test]
fn xenos_pack_bgra_be_matches_memory_layout() {
    let packed = xenos::pack_bgra_be(0x0011_2233);
    assert_eq!(packed.to_be_bytes(), [0x33, 0x22, 0x11, 0xFF]);
    assert_eq!(xenos::decode_bgra_be(packed), 0x0011_2233);

    for color in [0x0000_0000, 0x00FF_FFFF, 0x0000_8080, 0x005C_ECCE, 0x00FF_B55B] {
        assert_eq!(xenos::decode_bgra_be(xenos::pack_bgra_be(color)), color);
    }
}

#[test]
fn xenos_validate_display_regs_bounds() {
    let ram = 512 * 1024 * 1024u64;
    let pal = xenos::validate_display_regs(0x1E00_0000, 640, 480, ram).unwrap();
    assert_eq!((pal.base, pal.width, pal.height, pal.stride_w, pal.stride_h), (0x1E00_0000, 640, 480, 640, 480));

    let hd = xenos::validate_display_regs(0x1E00_0000, 1280, 720, ram).unwrap();
    assert_eq!((hd.stride_w, hd.stride_h), (1280, 736));

    // Reject uninitialized, unaligned, out-of-range, or overflowing registers.
    assert!(xenos::validate_display_regs(0, 640, 480, ram).is_none());
    assert!(xenos::validate_display_regs(0x1E00_0000, 0, 0, ram).is_none());
    assert!(xenos::validate_display_regs(0xFFFF_FFFF, 640, 480, ram).is_none());
    assert!(xenos::validate_display_regs(0x1E00_0004, 640, 480, ram).is_none());
    assert!(xenos::validate_display_regs(0x1FF0_0000, 1280, 720, ram).is_none());
}

#[test]
fn xenos_blit_tiled_slice_round_trip() {
    let (w, h) = (96usize, 64usize);
    let mut src = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            src[y * w + x] = (((x * 3) as u32 & 0xFF) << 16)
                | (((y * 4) as u32 & 0xFF) << 8)
                | (((x ^ y) as u32) & 0xFF);
        }
    }
    let sw = xenos::tile_stride(w);
    let sh = xenos::tile_stride(h);
    let mut tiled = vec![0u32; sw * sh];
    xenos::blit_tiled_slice(&src, w, h, &mut tiled);

    for y in 0..h {
        for x in 0..w {
            let idx = xenos::tile_index(x, y, sw);
            assert_eq!(xenos::decode_bgra_be(tiled[idx]), src[y * w + x]);
        }
    }
}

#[test]
fn fdt_parses_xenon_device_tree() {
    let mut b = FdtBuilder::new();
    b.begin_node("");
    b.prop_u32("#address-cells", 2);
    b.prop_u32("#size-cells", 1);
    b.prop_str("model", "Xbox 360 Xenon");

    b.begin_node("chosen");
    b.prop_str("bootargs", "console=uart chrome=classic");
    b.end_node();

    b.begin_node("memory@0");
    let mut reg = Vec::new();
    reg.extend_from_slice(&0u64.to_be_bytes());
    reg.extend_from_slice(&(512 * 1024 * 1024u32).to_be_bytes());
    b.prop("reg", &reg);
    b.end_node();

    b.begin_node("cpus");
    for id in 0..6 {
        b.begin_node(&format!("PowerPC,Xenon@{id}"));
        b.prop_str("device_type", "cpu");
        b.prop_u32("timebase-frequency", 49_875_000);
        b.end_node();
    }
    b.end_node();

    b.end_node();
    let blob = b.finish();

    let info = fdt::parse(&blob).expect("valid Xenon FDT");
    assert_eq!(info.total_size as usize, blob.len());
    assert_eq!(info.model(), "Xbox 360 Xenon");
    assert_eq!(info.mem_base, 0);
    assert_eq!(info.mem_size, 512 * 1024 * 1024);
    assert_eq!(info.cpu_count, 6);
    assert_eq!(info.timebase_hz, 49_875_000);
    assert!(info.has_bootarg("chrome=classic"));
    assert!(!info.has_bootarg("chrome=compact"));
}

#[test]
fn fdt_rejects_corrupt_and_truncated_blobs() {
    assert!(fdt::parse(&[]).is_none());
    assert!(fdt::parse(&[0u8; 64]).is_none());

    let mut b = FdtBuilder::new();
    b.begin_node("");
    b.end_node();
    let mut blob = b.finish();
    assert!(fdt::parse(&blob).is_some());

    // Truncate
    assert!(fdt::parse(&blob[..blob.len() - 4]).is_none());
    // Corrupt magic
    blob[0] ^= 0xFF;
    assert!(fdt::parse(&blob).is_none());
}

extern crate alloc;

#[path = "../../kernel/src/arch/xenon/usb_desc.rs"]
mod usb_desc;

#[path = "../../kernel/src/arch/xenon/usb_hid.rs"]
mod usb_hid;

#[path = "../../kernel/src/arch/xenon/sound.rs"]
mod sound_mix;

#[path = "../../kernel/src/arch/xenon/ohci.rs"]
mod ohci_pure;

#[test]
fn usb_setup_packets_and_device_descriptor_are_little_endian() {
    let s = usb_desc::SetupPacket::get_descriptor(usb_desc::DESC_DEVICE, 0, 18);
    assert_eq!(s.bytes, [0x80, 6, 0, 1, 0, 0, 18, 0]); // wValue = (type << 8) | index, stored LE -> [index, type]
    assert_eq!(
        usb_desc::SetupPacket::get_descriptor(usb_desc::DESC_CONFIG, 3, 64).bytes,
        [0x80, 6, 3, 2, 0, 0, 64, 0]
    );

    let set_addr = usb_desc::SetupPacket::set_address(5);
    assert_eq!(set_addr.bytes, [0x00, 5, 5, 0, 0, 0, 0, 0]);

    let boot_kbd = usb_desc::SetupPacket::hid_set_boot_protocol(2);
    assert_eq!(boot_kbd.bytes, [0x21, 0x0B, 0, 0, 2, 0, 0, 0]);

    let mut dev = vec![0u8; 18];
    dev[0] = 18;
    dev[1] = 1;
    dev[7] = 64;
    dev[8..10].copy_from_slice(&0x045Eu16.to_le_bytes());
    dev[10..12].copy_from_slice(&0x028Eu16.to_le_bytes());
    let d = usb_desc::parse_device_descriptor(&dev).unwrap();
    assert_eq!((d.vid, d.pid, d.max_packet0), (0x045E, 0x028E, 64));

    // Truncated or wrong type rejected.
    assert!(usb_desc::parse_device_descriptor(&dev[..17]).is_none());
    let mut bad = dev.clone();
    bad[1] = 2;
    assert!(usb_desc::parse_device_descriptor(&bad).is_none());
}

fn build_hid_and_pad_config() -> Vec<u8> {
    let mut cfg = vec![
        9, 2, 0, 0, 4, 1, 0, 0x80, 50, // config header (total length filled below)
    ];
    // Interface 0: HID boot keyboard, 1 interrupt IN endpoint 0x81 MPS 8.
    cfg.extend_from_slice(&[9, 4, 0, 0, 1, 3, 1, 1, 0]);
    cfg.extend_from_slice(&[7, 5, 0x81, 3, 8, 0, 8]);
    // Interface 1: HID boot mouse, 1 interrupt IN endpoint 0x82 MPS 4.
    cfg.extend_from_slice(&[9, 4, 1, 0, 1, 3, 1, 2, 0]);
    cfg.extend_from_slice(&[7, 5, 0x82, 3, 4, 0, 10]);
    // Interface 2: Xbox 360 controller subclass 0x5D, endpoints 0x83 IN, 0x04 OUT.
    cfg.extend_from_slice(&[9, 4, 2, 0, 2, 0xFF, 0x5D, 0x01, 0]);
    cfg.extend_from_slice(&[7, 5, 0x83, 3, 20, 0, 4]);
    cfg.extend_from_slice(&[7, 5, 0x04, 3, 20, 0, 4]);
    let total = cfg.len() as u16;
    cfg[2..4].copy_from_slice(&total.to_le_bytes());
    cfg
}

#[test]
fn usb_config_descriptor_walks_interfaces_endpoints_and_guards_bad_lengths() {
    let cfg = build_hid_and_pad_config();
    let parsed = usb_desc::parse_config_descriptor(&cfg).unwrap();
    assert_eq!(parsed.config_value, 1);
    assert_eq!(parsed.interfaces.len(), 3);

    let kbd = &parsed.interfaces[0];
    assert!(kbd.is_boot_keyboard());
    assert!(!kbd.is_boot_mouse());
    assert_eq!(kbd.interrupt_in().unwrap().address, 0x81);
    assert_eq!(kbd.interrupt_in().unwrap().max_packet, 8);

    let mouse = &parsed.interfaces[1];
    assert!(mouse.is_boot_mouse());
    assert_eq!(mouse.interrupt_in().unwrap().address, 0x82);

    assert!(usb_desc::is_wired_pad(0x045E, 0x028E, &parsed.interfaces));
    assert!(usb_desc::is_wired_pad(0x1BAD, 0xF900, &parsed.interfaces));
    // Play & Charge cable alone (0x028F) is only rejected when it has no controller interface.
    assert!(!usb_desc::is_wired_pad(0x045E, 0x028F, &[]));
    assert!(usb_desc::is_wireless_receiver(0x045E, 0x0291));
    assert!(usb_desc::is_wireless_receiver(0x045E, 0x02AA));
    assert!(!usb_desc::is_wireless_receiver(0x045E, 0x028E));

    // bLength == 0 entry must not loop forever or over-read.
    let mut malformed = cfg.clone();
    malformed[9] = 0;
    malformed[10] = 0;
    let _ = usb_desc::parse_config_descriptor(&malformed);
    assert!(usb_desc::parse_config_descriptor(&cfg[..8]).is_none());
}

#[test]
fn hid_keyboard_decodes_shift_caps_ctrl_arrows_and_key_edges() {
    use usb_hid::InputKey::*;
    let mut kbd = usb_hid::KeyboardDecoder::new();

    // Press 'a' (0x04): emits 'a' once; holding it emits nothing more.
    assert_eq!(kbd.feed(&[0, 0, 4, 0, 0, 0, 0, 0]), vec![Char('a')]);
    assert!(kbd.feed(&[0, 0, 4, 0, 0, 0, 0, 0]).is_empty());
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());

    // Shift + 'a' = 'A'.
    assert_eq!(kbd.feed(&[2, 0, 4, 0, 0, 0, 0, 0]), vec![Char('A')]);
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());

    // CapsLock toggle then 'b' (0x05) -> 'B'; Shift+CapsLock 'b' -> 'b'.
    assert!(kbd.feed(&[0, 0, 0x39, 0, 0, 0, 0, 0]).is_empty());
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());
    assert_eq!(kbd.feed(&[0, 0, 5, 0, 0, 0, 0, 0]), vec![Char('B')]);
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());
    assert_eq!(kbd.feed(&[2, 0, 5, 0, 0, 0, 0, 0]), vec![Char('b')]);
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());

    // Ctrl+A = SelectAll, Shift+Left = SelectLeft.
    assert_eq!(kbd.feed(&[1, 0, 4, 0, 0, 0, 0, 0]), vec![SelectAll]);
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());
    assert_eq!(kbd.feed(&[2, 0, 0x50, 0, 0, 0, 0, 0]), vec![SelectLeft]);
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());

    // Phantom rollover keys ignored, digits/symbols mapped.
    assert!(kbd.feed(&[0, 0, 1, 2, 3, 0, 0, 0]).is_empty());
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());
    assert_eq!(kbd.feed(&[2, 0, 0x1E, 0x2D, 0, 0, 0, 0]), vec![Char('!'), Char('_')]);
    assert!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]).is_empty());

    // GUI key tapped alone emits Super on release.
    assert!(kbd.feed(&[8, 0, 0, 0, 0, 0, 0, 0]).is_empty());
    assert_eq!(kbd.feed(&[0, 0, 0, 0, 0, 0, 0, 0]), vec![Super]);
}

#[test]
fn hid_mouse_and_xbox360_pads_decode_reports_and_map_edges() {
    let m = usb_hid::parse_mouse_report(&[0x05, 0xF6, 0x0A, 0xFF]).unwrap(); // left+middle, dx=-10, dy=+10, wheel=-1
    assert_eq!((m.dx, m.dy, m.wheel), (-10, 10, -1));
    assert!(m.left && m.middle && !m.right);
    assert!(usb_hid::parse_mouse_report(&[1, 2]).is_none());

    // Wired 20-byte controller packet: b[2] buttons, b[3] buttons2, b[4] LT, b[5] RT, b[6..14] sticks LE.
    let mut wired = [0u8; 20];
    wired[0] = 0x00;
    wired[1] = 0x14;
    wired[2] = 0x10 | 0x01; // start + dpad up
    wired[3] = 0x10 | 0x01; // A + LB
    wired[4] = 128;
    wired[5] = 255;
    wired[6..8].copy_from_slice(&16384i16.to_le_bytes());
    wired[8..10].copy_from_slice(&(-16384i16).to_le_bytes());
    let pkt = usb_hid::decode_pad_report(&wired, false).unwrap();
    let usb_hid::PadPacket::State(p) = pkt else { panic!("expected pad state"); };
    assert!(p.start && p.dpad_up && p.a && p.lb && !p.b);
    assert_eq!((p.lt, p.rt, p.lx, p.ly), (128, 255, 16384, -16384));
    let keys = usb_hid::map_pad_to_keys(&usb_hid::PadState::new(), &p);
    assert!(keys.contains(&usb_hid::InputKey::Super));
    assert!(keys.contains(&usb_hid::InputKey::Up));
    // Holding the same buttons next poll must not re-fire edge keys.
    assert!(usb_hid::map_pad_to_keys(&p, &p).is_empty());

    // Wireless packet with 0x13 tag at byte 5 shifts payload by 4.
    let mut wireless = [0u8; 32];
    wireless[5] = 0x13;
    wireless[4 + 3] = 0x20; // B
    let wp = usb_hid::decode_pad_report(&wireless, true).unwrap();
    let usb_hid::PadPacket::State(wstate) = wp else { panic!("expected wireless pad state"); };
    assert!(wstate.b);
    assert_eq!(usb_hid::decode_pad_report(&[0x08, 0x00, 0, 0, 0, 0], true), Some(usb_hid::PadPacket::Disconnected));

    // Stick deadzone and scaling.
    assert_eq!(usb_hid::stick_delta(0), 0);
    assert_eq!(usb_hid::stick_delta(5000), 0);
    assert!(usb_hid::stick_delta(30000) > 0);
    assert!(usb_hid::stick_delta(-30000) < 0);
}

#[test]
fn ohci_pure_register_helpers_are_exact() {
    assert_eq!(ohci_pure::port_status_reg(1), 0x54);
    assert_eq!(ohci_pure::port_status_reg(2), 0x58);
    assert_eq!(ohci_pure::OHCI_TARGETS, [0xEA002000, 0xEA004000]);
    assert_eq!(ohci_pure::OHCI_PCI_CONFIG, [0xD0120000, 0xD0128000]);
    assert!(ohci_pure::is_stall(4));
    assert!(!ohci_pure::is_stall(0));
}

#[test]
fn sound_voice_rendering_is_stereo_le_and_expires_on_time() {
    let mut voices = [sound_mix::Voice::default(); 4];
    voices[0].start(440, 100, 0, 10);
    assert!(voices[0].active);
    assert!(voices[0].end_ms >= 110);

    let mut buf = [0u8; 480 * 4];
    let frames = sound_mix::render_frames(&mut voices, &mut buf, 10);
    assert_eq!(frames, 480);
    assert!(buf.chunks_exact(4).all(|f| f[0] == f[2] && f[1] == f[3])); // left == right channel
    assert!(buf.iter().any(|&b| b != 0));

    // After end_ms (10 + 100 = 110) all voices deactivate.
    let mut silent = [0u8; 16];
    sound_mix::render_frames(&mut voices, &mut silent, 500);
    assert!(silent.iter().all(|&b| b == 0));
}
