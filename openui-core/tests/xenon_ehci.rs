//! USB 2.0 transport tests. The optional qtest run uses a disposable VM and no host devices.
#![allow(dead_code)]
extern crate alloc;
#[path = "../../kernel/src/arch/xenon/ehci.rs"]
mod ehci;
#[path = "../../kernel/src/arch/xenon/usb_desc.rs"]
mod usb_desc;
#[path = "../../kernel/src/arch/xenon/usb_disk.rs"]
mod usb_disk;
#[path = "../../kernel/src/arch/xenon/wifi.rs"]
mod wifi;

use ehci::{Bus, DMA_BYTES};

#[derive(Default)]
struct Stub {
    writes: Vec<(usize, u32)>,
    caps: u32,
}

impl Bus for Stub {
    fn read(&mut self, off: usize) -> u32 {
        match off {
            0 => self.caps,
            4 => 5,
            0x24 => 1 << 12,
            0x20 => 2,
            _ => 0,
        }
    }

    fn write(&mut self, off: usize, v: u32) {
        self.writes.push((off, v));
    }
    fn delay(_: u64) {}
    fn dma(&self) -> u32 {
        0x200000
    }
    fn publish(&mut self, _: &[u8; DMA_BYTES]) {
        panic!("DMA before controller ready")
    }
    fn collect(&mut self, _: &mut [u8; DMA_BYTES]) {
        panic!("DMA before controller ready")
    }
}

#[test]
fn stub_and_stuck_controllers_never_submit_dma() {
    let mut bus = Stub::default();
    let mut log = vec![];
    ehci::probe(&mut bus, 0, &mut log);
    assert!(bus.writes.is_empty());
    bus.caps = 0x01000020;
    ehci::probe(&mut bus, 1, &mut log);
    assert!(log[1].contains("reset timeout"));
    assert_eq!(bus.writes, [(0x28, 0), (0x20, 0), (0x20, 2)]);
}

fn disk_config() -> Vec<u8> {
    vec![
        9, 2, 32, 0, 1, 1, 0, 128, 50, 9, 4, 0, 0, 2, 8, 6, 0x50, 0, 7, 5, 0x81, 2, 0, 2, 0, 7, 5,
        2, 2, 0, 2, 0,
    ]
}

#[test]
fn bulk_token_outcome_decoding() {
    // Clean completion of 8 bytes requested with short packet window of 512:
    // residual (left) = 504.
    let ok_short = (504u32 << 16) | 0x8000;
    let out = ehci::bulk_outcome(ok_short, 512, 512, true);
    assert!(out.ok && !out.halt && out.bytes == 8 && out.packets == 1);

    // Clean ZLP: left == qtd_len and ACTIVE clear.
    let zlp = ehci::bulk_outcome(512u32 << 16, 512, 512, true);
    assert!(zlp.ok && zlp.bytes == 0 && zlp.packets == 0);

    // Bit 0 PING set by controller does not count as an error.
    let with_ping = ehci::bulk_outcome((0u32 << 16) | 1, 512, 512, false);
    assert!(with_ping.ok && with_ping.bytes == 512 && with_ping.packets == 1);

    // Timeout with ACTIVE still set is not a halt, and NAK-only does not toggle.
    let naks = ehci::bulk_outcome(0x80 | (512u32 << 16), 512, 512, true);
    assert!(!naks.ok && !naks.halt && naks.packets == 0);

    // STALL sets HALT and clears ACTIVE.
    let stalled = ehci::bulk_outcome(0x40 | (8u32 << 16), 8, 512, true);
    assert!(!stalled.ok && stalled.halt);
}

#[test]
fn disk_transport_handles_skipped_data_csw_and_rejects_bad_csw() {
    let cfg = usb_desc::parse_config_descriptor(&disk_config()).unwrap();
    let pipes = usb_disk::pipes(&cfg).unwrap();

    // First READ CAPACITY gets a skipped-data unit-attention CSW (13 bytes in
    // place of the 8-byte data stage). Our probe must absorb that CSW without
    // overflow, run REQUEST SENSE, and succeed on retry.
    for inject in [None, Some("status"), Some("tag"), Some("residue"), Some("short")] {
        let mut first_cap_seen = false;
        let mut last_tag = 0u32;
        let mut capacity_calls = 0;
        let mut saw_read10 = false;
        // PENDING = (opcode, step): step 0 = data stage, step 1 = CSW stage.
        let mut pending = (0u16, 1u8);
        let result = usb_disk::inspect(
            pipes,
            |ep, payload| {
                if ep == pipes.output() {
                    assert_eq!(payload.len(), 31);
                    assert_eq!(&payload[..4], b"USBC");
                    last_tag = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                    let len = u32::from_le_bytes(payload[8..12].try_into().unwrap()) as usize;
                    assert_eq!(payload[12], if len == 0 { 0 } else { 0x80 });
                    pending = (u16::from(payload[15]), if len == 0 { 1 } else { 0 });
                    return Some(31);
                }
                assert_eq!(ep, pipes.input());
                let (op, step) = pending;
                if step == 1 {
                    assert!(payload.len() >= 13);
                    payload[..13].fill(0);
                    payload[..4].copy_from_slice(b"USBS");
                    let tag = if op == 0x25 && inject == Some("tag") {
                        last_tag.wrapping_add(1)
                    } else {
                        last_tag
                    };
                    payload[4..8].copy_from_slice(&tag.to_le_bytes());
                    payload[8] = u8::from(op == 0x25 && inject == Some("residue"));
                    payload[12] = if op == 0x25 && inject == Some("status") { 2 } else { 0 };
                    return Some(13);
                }
                // Data stage: usb_disk always hands a 512-byte buffer.
                assert_eq!(payload.len(), 512, "IN data uses 512-byte buffer (op {op:#x})");
                for b in payload.iter_mut() {
                    *b = 0;
                }
                pending = (op, 1);
                match op {
                    0x12 => Some(36),
                    0x03 => {
                        payload[2] = 6;
                        Some(18)
                    }
                    0x25 => {
                        capacity_calls += 1;
                        if !first_cap_seen && inject.is_none() {
                            first_cap_seen = true;
                            // Skipped data stage: CSW with status=1 replaces data.
                            payload[..13].copy_from_slice(&{
                                let mut c = [0u8; 13];
                                c[..4].copy_from_slice(b"USBS");
                                c[4..8].copy_from_slice(&last_tag.to_le_bytes());
                                c[8..12].copy_from_slice(&8u32.to_le_bytes());
                                c[12] = 1;
                                c
                            });
                            pending = (0x25, 1);
                            return Some(13);
                        }
                        first_cap_seen = true;
                        payload[..8].copy_from_slice(&[0, 0, 0x0f, 0xff, 0, 0, 2, 0]);
                        Some(if inject == Some("short") { 4 } else { 8 })
                    }
                    0x28 => {
                        saw_read10 = true;
                        payload[510] = 0x55;
                        payload[511] = 0xaa;
                        Some(512)
                    }
                    other => panic!("unexpected data stage for {other:#x}"),
                }
            },
            |_| {},
        );

        if inject.is_some() {
            assert!(result.is_err(), "bad CSW {inject:?} accepted: {result:?}");
            assert!(!saw_read10, "sector 0 read after bad READ CAPACITY");
        } else {
            let text = result.unwrap();
            assert!(text.contains("sector 0 read, signature 55aa"), "{text}");
            assert!(saw_read10);
            assert!(capacity_calls >= 2, "skipped CSW path must retry capacity");
        }
    }
}

#[test]
fn disk_pipe_validation_unchanged() {
    let mut config = disk_config();
    for (index, value) in [
        (4, 2),
        (14, 0xff),
        (15, 5),
        (16, 0x62),
        (20, 0x80),
        (27, 0x82),
        (30, 0),
    ] {
        let mut bad = config.clone();
        bad[index] = value;
        assert!(usb_disk::pipes(&usb_desc::parse_config_descriptor(&bad).unwrap()).is_none());
    }
    config[9] = 0;
    assert!(usb_desc::parse_config_descriptor(&config).is_none());
}

#[test]
fn oversized_configuration_stops_after_the_header() {
    let result = usb_desc::configuration(2, 64, |addr, _, _, bytes| {
        assert_eq!(addr, 2);
        bytes.copy_from_slice(&[9, 2, 1, 2, 1, 1, 0, 128, 50]);
        Some(9)
    });
    assert!(result.is_none());
}

#[cfg(unix)]
mod qtest {
    use super::*;
    use std::{
        collections::VecDeque,
        fmt::Write as _,
        io::{BufRead, BufReader, ErrorKind, Read, Write},
        os::unix::net::UnixStream,
        process::{Child, Command},
        time::Duration,
    };

    struct Guest(Child, std::path::PathBuf);
    impl Drop for Guest {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    struct Controller(BufReader<UnixStream>);
    impl Controller {
        fn cmd(&mut self, command: &str) -> String {
            writeln!(self.0.get_mut(), "{command}").unwrap();
            let mut reply = String::new();
            self.0.read_line(&mut reply).unwrap();
            assert!(reply.starts_with("OK"), "{command}: {reply}");
            reply[2..].trim().trim_start_matches("0x").to_owned()
        }
    }

    impl Bus for Controller {
        fn read(&mut self, off: usize) -> u32 {
            let v = self.cmd(&format!("readl 0x{:x}", 0xea003000usize + off));
            u32::from_str_radix(&v, 16).unwrap()
        }
        fn write(&mut self, off: usize, v: u32) {
            self.cmd(&format!("writel 0x{:x} 0x{v:x}", 0xea003000usize + off));
        }
        fn delay(ms: u64) {
            std::thread::sleep(Duration::from_millis(ms))
        }
        fn dma(&self) -> u32 {
            0x200000
        }
        fn publish(&mut self, bytes: &[u8; DMA_BYTES]) {
            let mut cmd = format!("write 0x{:x} {} 0x", self.dma(), bytes.len());
            for b in bytes {
                write!(cmd, "{b:02x}").unwrap();
            }
            self.cmd(&cmd);
        }
        fn collect(&mut self, bytes: &mut [u8; DMA_BYTES]) {
            let reply = self.cmd(&format!("read 0x{:x} {}", self.dma(), bytes.len()));
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = u8::from_str_radix(&reply[2 * i..2 * i + 2], 16).unwrap();
            }
        }
    }

    // usb-redir protocol (12-byte headers: cap_64bits_ids not negotiated).
    fn send(s: &mut UnixStream, kind: u32, id: u32, bytes: &[u8]) {
        for n in [kind, bytes.len() as u32, id] {
            s.write_all(&n.to_le_bytes()).unwrap();
        }
        s.write_all(bytes).unwrap();
        s.flush().unwrap();
    }

    fn recv(s: &mut UnixStream) -> Option<(u32, u32, Vec<u8>)> {
        let mut hdr = [0u8; 12];
        match s.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe
                ) =>
            {
                return None
            }
            Err(e) => panic!("usb-redir header read: {e}"),
        }
        let w = |o: usize| u32::from_le_bytes([hdr[o], hdr[o + 1], hdr[o + 2], hdr[o + 3]]);
        let (kind, n, id) = (w(0), w(4), w(8));
        assert!(n < 65_536, "usb-redir length {n}");
        let mut body = vec![0u8; n as usize];
        s.read_exact(&mut body).unwrap();
        Some((kind, id, body))
    }

    fn u16_at(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([b[at], b[at + 1]])
    }

    fn cmd_response(seq: u16, cmd: u16, result: u16, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; 12 + body.len()];
        out[..4].copy_from_slice(&wifi::USB_TYPE_CMD.to_le_bytes());
        out[4..6].copy_from_slice(&(cmd | 0x8000).to_le_bytes());
        out[6..8].copy_from_slice(&((8 + body.len()) as u16).to_le_bytes());
        out[8..10].copy_from_slice(&seq.to_le_bytes());
        out[10..12].copy_from_slice(&result.to_le_bytes());
        out[12..].copy_from_slice(body);
        out
    }

    fn sample_bss(ch: u8, secured: bool) -> Vec<u8> {
        let ssid = format!("LabNet-{ch}");
        let mut ie = vec![0u8, ssid.len() as u8];
        ie.extend_from_slice(ssid.as_bytes());
        ie.extend_from_slice(&[3, 1, ch]);
        if secured {
            ie.extend_from_slice(&[48, 2, 1, 0]);
        }
        let mut entry = Vec::new();
        entry.extend_from_slice(&[0x02, 0x1b, 0x2d, 0x77, 0x88, ch]);
        entry.push(35 + ch); // RSSI magnitude
        entry.extend_from_slice(&[0u8; 8]);
        entry.extend_from_slice(&100u16.to_le_bytes());
        entry.extend_from_slice(&(if secured { 0x0011u16 } else { 0x0001u16 }).to_le_bytes());
        entry.extend_from_slice(&ie);
        let mut out = Vec::new();
        out.extend_from_slice(&(entry.len() as u16).to_le_bytes());
        out.extend_from_slice(&entry);
        out
    }

    fn handle_radio_bulk_out(boot_rom: bool, booted: &mut bool, inbox: &mut VecDeque<Vec<u8>>, frame: &[u8]) {
        assert!(frame.len() >= 8, "short radio bulk OUT {}", frame.len());
        if frame.starts_with(b"MRVL") {
            assert!(boot_rom && !*booted, "MRVL sent to running firmware!");
            *booted = true;
            inbox.push_back(vec![2, 0, 0, 0, 0, 0, 0, 0]);
            inbox.push_back(vec![0xce, 0xfa, 0xef, 0xbe, 7, 0, 0, 0]);
            return;
        }
        let cmd = u16_at(frame, 4);
        let seq = u16_at(frame, 8);
        match cmd {
            0x00a9 => {
                if boot_rom && !*booted {
                    inbox.push_back(vec![1, 0, 0, 0, 0, 0, 0, 0]);
                } else {
                    inbox.push_back(cmd_response(seq, 0x00a9, 0, &[]));
                }
            }
            0x0003 => {
                let mut body = vec![0u8; 63];
                body[8..14].copy_from_slice(&[0x00, 0x1b, 0x2d, 0x12, 0x34, 0x56]);
                body[18..22].copy_from_slice(&0x0506_0708u32.to_le_bytes());
                inbox.push_back(cmd_response(seq, 0x0003, 0, &body));
            }
            0x0006 => {
                assert_eq!(u16_at(frame, 25), 0x0101);
                let len = u16_at(frame, 27) as usize;
                let mut entries = Vec::new();
                for off in (29..29 + len).step_by(7) {
                    let ch = frame[off + 1];
                    entries.push(sample_bss(ch, ch % 2 == 0));
                }
                let body_len: usize = entries.iter().map(Vec::len).sum();
                let mut body = Vec::new();
                body.extend_from_slice(&(body_len as u16).to_le_bytes());
                body.push(entries.len() as u8);
                for e in entries {
                    body.extend_from_slice(&e);
                }
                inbox.push_back(cmd_response(seq, 0x0006, 0, &body));
            }
            other => panic!("unexpected radio command {other:#x}"),
        }
    }

    // Synthetic Marvell 045e:0765 USB transport model (endpoints 1/81, 2/82) speaking
    // real usb-redir control and bulk packets to QEMU's EHCI controller.
    fn radio(mut s: UnixStream, truncated: bool, boot_rom: bool) {
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        assert_eq!(recv(&mut s).unwrap().0, 0);
        let mut hello = [0; 68];
        hello[64] = 0x12; // connect-device-version + ep_info_max_packet_size
        send(&mut s, 0, 0, &hello);
        let mut interfaces = [0; 132];
        interfaces[0] = 1;
        interfaces[36..].fill(255);
        send(&mut s, 4, 0, &interfaces);
        let mut endpoints = [0; 160];
        endpoints[..32].fill(255);
        for (i, kind, size) in [
            (0, 0, 64u16),
            (16, 0, 64),
            (1, 2, 512),
            (17, 2, 512),
            (2, 2, 512),
            (18, 2, 512),
        ] {
            endpoints[i] = kind;
            endpoints[96 + 2 * i..98 + 2 * i].copy_from_slice(&size.to_le_bytes());
        }
        send(&mut s, 5, 0, &endpoints);
        send(&mut s, 1, 0, &[2, 255, 255, 255, 0x5e, 4, 0x65, 7, 0, 1]);
        let device = [
            18, 1, 0, 2, 255, 255, 255, 64, 0x5e, 4, 0x65, 7, 0, 1, 1, 2, 3, 1,
        ];
        let mut config = vec![
            9u8, 2, 46, 0, 1, 1, 0, 128, 50, 9, 4, 0, 0, 4, 255, 255, 255, 0,
        ];
        for ep in [0x01u8, 0x81, 0x02, 0x82] {
            config.extend_from_slice(&[7, 5, ep, 2, 0, 2, 0]);
        }

        let mut booted = false;
        let mut inbox: VecDeque<Vec<u8>> = VecDeque::new();
        while let Some((ty, id, msg)) = recv(&mut s) {
            match ty {
                3 => {
                    // USB port reset: drop stale pre-reset replies, keep flash boot state.
                    inbox.clear();
                }
                6 => {
                    // set_configuration -> configuration_status (status=0).
                    send(&mut s, 8, id, &[0, msg[0]]);
                }
                100 => {
                    assert!(msg.len() >= 10);
                    let mut head = msg[..10].to_vec();
                    head[3] = 0; // usb_redir_success
                    let req = msg[1];
                    let wlen = u16_at(&msg, 8) as usize;
                    if req == 9 || req == 1 {
                        // SET_CONFIGURATION or CLEAR_FEATURE handled without data here.
                        head[8..10].copy_from_slice(&0u16.to_le_bytes());
                        send(&mut s, 100, id, &head);
                        continue;
                    }
                    assert_eq!(req, 6, "unexpected control request {req:#x}");
                    assert_eq!(msg[2] & 0x80, 0x80);
                    let kind = msg[5];
                    let bytes: &[u8] = match kind {
                        1 => &device,
                        2 => &config,
                        other => panic!("unexpected descriptor {other}"),
                    };
                    let mut take = wlen.min(bytes.len());
                    if truncated && kind == 1 && take == 18 {
                        take = 7;
                    }
                    head[8..10].copy_from_slice(&(take as u16).to_le_bytes());
                    let mut reply = head;
                    reply.extend_from_slice(&bytes[..take]);
                    send(&mut s, 100, id, &reply);
                }
                101 => {
                    assert!(msg.len() >= 8);
                    let ep = msg[0];
                    let plen = u16_at(&msg, 2) as usize;
                    if ep & 0x80 == 0 {
                        assert_eq!(msg.len(), 8 + plen, "bulk OUT payload mismatch");
                        handle_radio_bulk_out(boot_rom, &mut booted, &mut inbox, &msg[8..]);
                        let mut reply = msg[..8].to_vec();
                        reply[1] = 0;
                        send(&mut s, 101, id, &reply);
                    } else {
                        let frame = inbox.pop_front().unwrap_or_default();
                        let n = frame.len();
                        let mut reply = vec![ep, 0, (n & 0xff) as u8, (n >> 8) as u8];
                        reply.extend_from_slice(&msg[4..8]);
                        reply.extend_from_slice(&frame);
                        send(&mut s, 101, id, &reply);
                    }
                }
                other => panic!("unexpected usb-redir packet type {other}"),
            }
        }
    }

    #[test]
    #[ignore = "requires qemu-system-x86_64 with usb-redir"]
    fn enumerate_usb2() {
        mixed_bus(true, true);
        mixed_bus(false, true);
        mixed_bus(false, false);
    }

    fn mixed_bus(truncated: bool, boot_rom: bool) {
        let dir = std::env::temp_dir().join(format!(
            "kui-ehci-{}-{}",
            std::process::id(),
            boot_rom as u8 * 2 + truncated as u8
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bios = [0; 65536];
        bios[65520..65524].copy_from_slice(&[0xfa, 0xf4, 0xeb, 0xfd]); // cli, hlt, jmp back
        std::fs::write(dir.join("idle.bin"), bios).unwrap();
        let mut disk = vec![0; 2 * 1024 * 1024];
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        std::fs::write(dir.join("test.img"), &disk).unwrap();
        let mut vm = Guest(
            Command::new("qemu-system-x86_64")
                .current_dir(&dir)
                .args([
                    "-machine",
                    "pc,accel=tcg",
                    "-nodefaults",
                    "-display",
                    "none",
                    "-nic",
                    "none",
                    "-bios",
                    "idle.bin",
                    "-qtest",
                    "unix:bus,server=on,wait=off",
                    "-qtest-log",
                    "/dev/null",
                    "-device",
                    "ich9-usb-ehci1,id=hc,bus=pci.0,addr=04.0",
                    "-device",
                    "pci-ohci,id=hid,addr=05.0,masterbus=hc.0,firstport=0,num-ports=6",
                    "-device",
                    "usb-kbd,usb_version=1,bus=hc.0,port=2",
                    "-drive",
                    "file=test.img,format=raw,if=none,id=d",
                    "-device",
                    "usb-storage,drive=d,bus=hc.0,port=3",
                    "-chardev",
                    "socket,id=radio,path=wireless,server=on,wait=off",
                    "-device",
                    "usb-redir,chardev=radio,id=wifi,bus=hc.0,port=1",
                ])
                .spawn()
                .unwrap(),
            dir.clone(),
        );
        let mut socket = None;
        for _ in 0..100 {
            if let Ok(s) = UnixStream::connect(dir.join("bus")) {
                socket = Some(s);
                break;
            }
            assert!(vm.0.try_wait().unwrap().is_none());
            Controller::delay(20);
        }
        let socket = socket.unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut bus = Controller(BufReader::new(socket));
        for cmd in [
            "outl 0xcf8 0x80002010",
            "outl 0xcfc 0xea003000",
            "outl 0xcf8 0x80002004",
            "outw 0xcfc 6",
        ] {
            bus.cmd(cmd);
        }
        for cmd in [
            "outl 0xcf8 0x80002810",
            "outl 0xcfc 0xea002000",
            "outl 0xcf8 0x80002804",
            "outw 0xcfc 6",
        ] {
            bus.cmd(cmd);
        }
        let peer = UnixStream::connect(dir.join("wireless")).unwrap();
        let responder = std::thread::spawn(move || radio(peer, truncated, boot_rom));
        Controller::delay(500); // usb-redir attach debounce
        let mut log = vec![];
        ehci::probe(&mut bus, 0, &mut log);
        println!("=== mixed_bus truncated={truncated} boot_rom={boot_rom} ===\n{}", log.join("\n"));
        if truncated {
            assert!(log
                .iter()
                .any(|x| x.contains("ehci0.1 HS device descriptor failed")));
            assert!(!log.iter().any(|x| x.contains("Wi-Fi")));
            assert!(!log.iter().any(|x| x.starts_with("wifi:")));
        } else {
            assert!(log
                .iter()
                .any(|x| x.contains("045e:0765 rev=0100 class=ff Wi-Fi internal")));
            assert!(
                log.iter().any(|x| {
                    x.contains("wifi: booted flash firmware") || x.contains("wifi: flash firmware already running")
                }),
                "Wi-Fi firmware bring-up failed: {log:#?}"
            );
            assert!(log.iter().any(|x| x.contains("mac 00:1b:2d:12:34:56")));
            assert!(log.iter().any(|x| x.contains("wifi: scan found 11 network(s)")), "{log:#?}");
            assert!(!log.iter().any(|x| x.contains("MRVL write failed")));
        }
        let hid = u32::from_str_radix(&bus.cmd("readl 0xea002058"), 16).unwrap();
        assert_ne!(hid & 1, 0, "full-speed keyboard missing at OHCI port 2");
        assert!(log
            .iter()
            .any(|x| x.starts_with("ehci0.3 HS ") && x.contains("rev=")));
        assert!(log
            .iter()
            .any(|x| x.contains("08/06/50") && x.contains("bulk:512")));
        assert!(log
            .iter()
            .any(|x| x.contains("2 MiB, sector 0 read, signature 55aa")), "disk probe failed: {log:#?}");
        assert_eq!(std::fs::read(dir.join("test.img")).unwrap(), disk);
        drop(vm);
        responder.join().unwrap();
    }
}
