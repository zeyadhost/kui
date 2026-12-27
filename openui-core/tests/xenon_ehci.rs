//! USB 2.0 transport tests. The optional qtest run uses a disposable VM and no host devices.
#![allow(dead_code)]
extern crate alloc;
#[path = "../../kernel/src/arch/xenon/fat32.rs"]
mod fat32;
#[path = "../../kernel/src/arch/xenon/usb_browser.rs"]
mod usb_browser;
#[path = "../../kernel/src/arch/xenon/ehci.rs"]
mod ehci;
#[path = "../../kernel/src/arch/xenon/usb_desc.rs"]
mod usb_desc;
#[path = "../../kernel/src/arch/xenon/usb_disk.rs"]
mod usb_disk;
#[path = "../../kernel/src/arch/xenon/wifi.rs"]
mod wifi;
#[path = "../../kernel/src/arch/xenon/crypto.rs"]
mod crypto;
#[path = "../../kernel/src/arch/xenon/wpa2.rs"]
mod wpa2;
#[path = "../../kernel/src/arch/xenon/net.rs"]
mod net;
#[path = "../../kernel/src/arch/xenon/http.rs"]
mod http;
#[path = "../../kernel/src/arch/xenon/wifi_net.rs"]
mod wifi_net;
#[path = "wifi_sim/mod.rs"]
mod wifi_sim;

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
    assert!(zlp.ok && zlp.bytes == 0 && zlp.packets == 1, "ZLP toggles data PID once");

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
            let (text, mut disk) = result.unwrap();
            assert_eq!(disk.sectors, 4096);
            assert!(text.contains("sector 0 read, signature 55aa"), "{text}");
            assert!(saw_read10);
            assert!(capacity_calls >= 2, "skipped CSW path must retry capacity");
            use usb_disk::Request;
            assert!(disk
                .io(Request::Write(4096, &[0; 512]), |_, _| panic!(
                    "out of bounds"
                ))
                .is_err());
            // A short OUT phase must retire the transport. Another command
            // could otherwise be interpreted as the remainder of this sector.
            let mut calls = 0;
            let result = disk.io(Request::Write(1234, &[7; 512]), |ep, bytes| {
                calls += 1;
                assert_eq!(ep, pipes.output());
                if calls == 1 {
                    assert_eq!(bytes[12], 0);
                    assert_eq!(bytes[15], 0x2a);
                    assert_eq!(&bytes[17..21], &1234u32.to_be_bytes());
                    assert_eq!(bytes[23], 1);
                    Some(31)
                } else {
                    assert_eq!(bytes, &[7; 512]);
                    Some(511)
                }
            });
            assert!(result.is_err());
            assert_eq!(calls, 2);
            assert!(disk.io(Request::Flush, |_, _| panic!("offline")).is_err());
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
            0x00d9 | 0x0028 => {
                inbox.push_back(cmd_response(seq, cmd, 0, &[]));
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

    fn usb_guest(dir: &std::path::Path) -> (Guest, Controller) {
        let mut bios = [0; 65536];
        bios[65520..65524].copy_from_slice(&[0xfa, 0xf4, 0xeb, 0xfd]); // cli, hlt, jmp back
        std::fs::write(dir.join("idle.bin"), bios).unwrap();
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
            dir.to_owned(),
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
        (vm, bus)
    }

    #[test]
    #[ignore = "requires QEMU usb-storage, Python, dosfstools and mtools"]
    fn write_fat32_usb() {
        use std::fs;
        use std::io::{Read, Seek, SeekFrom};
        let dir = std::env::temp_dir().join(format!("kui-write-fat32-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let image = dir.join("test.img");
        let boot_size = 128 << 20;
        fs::File::create(&image)
            .unwrap()
            .set_len(boot_size)
            .unwrap();
        let scripts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts");
        let setup = r#"
import runpy, sys
from pathlib import Path
from xenon_data import add_data_partition
p = Path(sys.argv[1])
runpy.run_path("package-xenon.py")["write_mbr"](p)
add_data_partition(p)
"#;
        assert!(Command::new("python3")
            .current_dir(scripts)
            .args(["-c", setup])
            .arg(&image)
            .status()
            .unwrap()
            .success());
        let mut file = fs::File::open(&image).unwrap();
        let mut mbr = [0; 512];
        file.read_exact(&mut mbr).unwrap();
        let (_vm, mut bus) = usb_guest(&dir);
        let mut log = vec![];
        let disk = ehci::probe(&mut bus, 0, &mut log)
            .disk
            .unwrap_or_else(|| panic!("{log:?}"));
        let host = ehci::open_live_boxed(bus, [false; 32]).unwrap();
        let media = ehci::Storage {
            host: std::rc::Rc::new(std::cell::RefCell::new(host)),
            disk,
        };
        let mut browser = usb_browser::Browser::new(Some(Box::new(media)));
        let mut output = vec![];
        assert!(browser
            .command("write boot.txt no", 80, &mut output)
            .is_err());
        for cmd in [
            "use data",
            "create empty.txt",
            "write memo.txt original",
            "write memo.txt replacement",
            "confirm",
            "rename memo.txt \"My new document.txt\"",
            "cat My new document.txt",
            "rm empty.txt",
            "confirm",
            "ls",
            "use boot",
        ] {
            browser
                .command(cmd, 80, &mut output)
                .unwrap_or_else(|e| panic!("{cmd}: {e}"));
        }
        assert!(output.iter().any(|s| s == "replacement"));
        assert!(browser.command("rm xenon.elf", 80, &mut output).is_err());
        file.rewind().unwrap();
        let mut buf = [0; 8192];
        file.read_exact(&mut buf[..512]).unwrap();
        assert_eq!(&buf[..512], &mbr);
        let mut rest = (&mut file).take(boot_size - 512);
        loop {
            let n = rest.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            assert!(buf[..n].iter().all(|&b| b == 0));
        }
        file.seek(SeekFrom::Start(boot_size)).unwrap();
        let part = dir.join("data.img");
        std::io::copy(&mut file, &mut fs::File::create(&part).unwrap()).unwrap();
        assert!(Command::new("fsck.fat")
            .arg("-n")
            .arg(&part)
            .status()
            .unwrap()
            .success());
        let read = |name: &str| {
            Command::new("mtype")
                .arg("-i")
                .arg(&part)
                .arg(name)
                .output()
                .unwrap()
        };
        assert_eq!(read("::/My new document.txt").stdout, b"replacement");
        assert!(!read("::/memo.txt").status.success());
        assert!(!read("::/empty.txt").status.success());
    }
    #[test]
    #[ignore = "requires QEMU usb-storage, mkfs.fat and mtools"]
    fn browse_fat32_usb() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("kui-usb-fat32-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let image = dir.join("test.img");
        fs::File::create(&image).unwrap().set_len(64 << 20).unwrap();
        let text = "Read only USB storage on Xenon.\n".repeat(50);
        fs::write(dir.join("input"), &text).unwrap();
        for (tool, args) in [
            ("mkfs.fat", vec!["-F", "32", "test.img"]),
            ("mmd", vec!["-i", "test.img", "::/Demo files"]),
            ("mcopy", vec!["-i", "test.img", "input", "::/Demo files/Read this document.txt"]),
        ] {
            assert!(Command::new(tool).current_dir(&dir).args(args).status().unwrap().success());
        }
        let original = fs::read(&image).unwrap();
        let (_vm, mut bus) = usb_guest(&dir);
        let mut log = vec![];
        let devices = ehci::probe(&mut bus, 0, &mut log);
        let disk = devices.disk.unwrap_or_else(|| panic!("USB disk missing: {log:?}"));
        let host = ehci::open_live_boxed(bus, [false; 32]).unwrap();
        let mut media = ehci::Storage { host: std::rc::Rc::new(std::cell::RefCell::new(host)), disk };
        let mut fs = fat32::Volume::mount(&mut media).unwrap();
        let root = fs.list("/").unwrap();
        assert_eq!(root[0].name, "Demo files");
        let entries = fs.list("/Demo files").unwrap();
        assert_eq!(entries[0].name, "Read this document.txt");
        let alias = format!("/{}/{}", root[0].alias.as_ref().unwrap(), entries[0].alias.as_ref().unwrap());
        assert_eq!(fs.read_file("/DEMO FILES/Read this document.txt").unwrap(), text.as_bytes());
        assert_eq!(fs.read_file(&alias).unwrap(), text.as_bytes());
        assert!(fs.read_file("/Demo files/missing").is_err());
        let mut browser = usb_browser::Browser::new(Some(Box::new(media)));
        let mut output = vec![];
        for cmd in ["ls", "cd Demo files", "pwd", "cat Read this document.txt", "cd ..", "pwd"] {
            browser.command(cmd, 80, &mut output).unwrap();
        }
        assert_eq!(output[2], "/Demo files");
        assert_eq!(output[3], "/Demo files");
        assert_eq!(output[4..54], text.lines().collect::<Vec<_>>());
        assert_eq!(output.last().unwrap(), "/");
        assert!(fs::read(image).unwrap() == original, "USB disk changed during read");
    }

    fn mixed_bus(truncated: bool, boot_rom: bool) {
        let dir = std::env::temp_dir().join(format!(
            "kui-ehci-{}-{}",
            std::process::id(),
            boot_rom as u8 * 2 + truncated as u8
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut disk = vec![0; 2 * 1024 * 1024];
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        std::fs::write(dir.join("test.img"), &disk).unwrap();
        let (vm, mut bus) = usb_guest(&dir);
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

    use super::wifi_sim;

    use std::sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        Arc,
    };
    use std::time::Instant;
    use wifi_net::WifiNetManager;
    use wifi_sim::SimMarvell;

    fn redir_send(s: &mut UnixStream, kind: u32, id: u32, bytes: &[u8]) {
        for n in [kind, bytes.len() as u32, id] {
            s.write_all(&n.to_le_bytes()).unwrap();
        }
        s.write_all(bytes).unwrap();
        s.flush().unwrap();
    }


    fn usbredir_radio_loop(mut s: UnixStream, mut sim: SimMarvell, stop: Arc<AtomicBool>) -> SimMarvell {
        s.set_nonblocking(true).unwrap();
        let mut rx_buf: Vec<u8> = Vec::new();
        // Pending bulk-IN URBs waiting for device data (simulates real NAK behavior, never ZLPs).
        let mut pending_in: Vec<(u8, u32, Vec<u8>, u64)> = Vec::new();
        let mut recent_replies: Vec<(u32, u8, Vec<u8>, u64)> = Vec::new();
        let mut known_eps: Vec<(u32, u8)> = Vec::new();
        let send_cancelled = |s: &mut UnixStream, rid: u32, ep: u8| {
            let reply = [ep, 1u8, 0, 0, 0, 0, 0, 0]; // status = usb_redir_cancelled (1)
            redir_send(s, 101, rid, &reply);
        };
        let start = Instant::now();

        // Initial device announcements (same 12-byte usb-redir header framing as negotiated caps 0x12).
        assert_eq!(recv_blocking_first(&mut s).0, 0);
        s.set_nonblocking(true).unwrap();
        s.set_read_timeout(None).unwrap();
        let mut hello = [0u8; 68];
        hello[64] = 0x12;
        redir_send(&mut s, 0, 0, &hello);
        let mut interfaces = [0u8; 132];
        interfaces[0] = 1;
        interfaces[36..].fill(255);
        redir_send(&mut s, 4, 0, &interfaces);
        let mut endpoints = [0u8; 160];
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
        redir_send(&mut s, 5, 0, &endpoints);
        redir_send(&mut s, 1, 0, &[2, 255, 255, 255, 0x5e, 4, 0x65, 7, 0, 1]);

        let device = [18u8, 1, 0, 2, 255, 255, 255, 64, 0x5e, 4, 0x65, 7, 0, 1, 1, 2, 3, 1];
        let mut config = vec![9u8, 2, 46, 0, 1, 1, 0, 128, 50, 9, 4, 0, 0, 4, 255, 255, 255, 0];
        for ep in [0x01u8, 0x81, 0x02, 0x82] {
            config.extend_from_slice(&[7, 5, ep, 2, 0, 2, 0]);
        }

        while !stop.load(AtomicOrdering::Relaxed) {
            let mut chunk = [0u8; 8192];
            match s.read(&mut chunk) {
                Ok(0) => break, // VM closed socket.
                Ok(n) => rx_buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("usb-redir socket read failed: {e}"),
            }
            sim.now_ms = start.elapsed().as_millis() as u64;

            loop {
                if rx_buf.len() < 12 {
                    break;
                }
                let kind = u32::from_le_bytes([rx_buf[0], rx_buf[1], rx_buf[2], rx_buf[3]]);
                let len = u32::from_le_bytes([rx_buf[4], rx_buf[5], rx_buf[6], rx_buf[7]]) as usize;
                let id = u32::from_le_bytes([rx_buf[8], rx_buf[9], rx_buf[10], rx_buf[11]]);
                if len > 65_536 {
                    panic!("bad usb-redir message length {len}");
                }
                if rx_buf.len() < 12 + len {
                    break;
                }
                let msg = rx_buf[12..12 + len].to_vec();
                rx_buf.drain(..12 + len);

                match kind {
                    3 => {
                        // Port reset during chapter-9 enumeration.
                        sim.clear_cmd_inbox();
                        pending_in.clear();
                    }
                    21 => {
                        // usb_redir_cancel_data_packet: acknowledge with usb_redir_cancelled.
                        if let Some(pos) = pending_in.iter().position(|(_, rid, _, _)| *rid == id) {
                            let (ep, _, _, _) = pending_in.remove(pos);
                            known_eps.retain(|(rid2, _)| *rid2 != id);
                            send_cancelled(&mut s, id, ep);
                        } else if let Some(pos) = recent_replies.iter().rposition(|(rid, _, _, _)| *rid == id) {
                            let (_, ep, frame, _) = recent_replies.remove(pos);
                            // Data reply crossed cancel on the socket: frame was not consumed, requeue it.
                            sim.requeue_front(ep, frame);
                        } else {
                            let ep = known_eps.iter().find(|(rid, _)| *rid == id).map(|(_, e)| *e).unwrap_or(0x81);
                            known_eps.retain(|(rid, _)| *rid != id);
                            send_cancelled(&mut s, id, ep);
                        }
                    }
                    6 => {
                        redir_send(&mut s, 8, id, &[0, msg[0]]);
                    }
                    100 => {
                        assert!(msg.len() >= 10);
                        let mut head = msg[..10].to_vec();
                        head[3] = 0; // success
                        let req = msg[1];
                        let wlen = u16::from_le_bytes([msg[8], msg[9]]) as usize;
                        if req == 9 || req == 1 {
                            head[8..10].copy_from_slice(&0u16.to_le_bytes());
                            redir_send(&mut s, 100, id, &head);
                        } else if req == 6 {
                            let kind_d = msg[5];
                            let src: &[u8] = if kind_d == 1 { &device } else { &config };
                            let take = wlen.min(src.len());
                            head[8..10].copy_from_slice(&(take as u16).to_le_bytes());
                            let mut reply = head;
                            reply.extend_from_slice(&src[..take]);
                            redir_send(&mut s, 100, id, &reply);
                        } else {
                            head[8..10].copy_from_slice(&0u16.to_le_bytes());
                            redir_send(&mut s, 100, id, &head);
                        }
                    }
                    101 => {
                        assert!(msg.len() >= 8);
                        let ep = msg[0];
                        if ep & 0x80 == 0 {
                            let plen = u16::from_le_bytes([msg[2], msg[3]]) as usize;
                            assert_eq!(msg.len(), 8 + plen);
                            sim.bulk_out_raw(ep, &msg[8..]);
                            let mut reply = msg[..8].to_vec();
                            reply[1] = 0;
                            redir_send(&mut s, 101, id, &reply);
                        } else {
                            // Hold URB until real frame data is due (no fake ZLPs); never leak an old pending URB.
                            let old_same_ep: Vec<(u32, u8)> = pending_in.iter().filter(|(e, _, _, _)| *e == ep).map(|(_, rid, _, _)| (*rid, ep)).collect();
                            pending_in.retain(|(e, _, _, _)| *e != ep);
                            for (old_id, old_ep) in old_same_ep {
                                send_cancelled(&mut s, old_id, old_ep);
                            }
                            known_eps.push((id, ep));
                            if known_eps.len() > 256 {
                                known_eps.remove(0);
                            }
                            pending_in.push((ep, id, msg[..8].to_vec(), start.elapsed().as_millis() as u64));
                        }
                    }
                    _ => {
                        // Ignore non-data bookkeeping packets.
                    }
                }
            }
            sim.now_ms = start.elapsed().as_millis() as u64;
            sim.pump_timers();
            let snapshot = pending_in.clone();
            for (ep, rid, hdr, _) in snapshot {
                if let Some(frame) = sim.bulk_in_pop(ep) {
                    pending_in.retain(|(e, r, _, _)| !(*e == ep && *r == rid));
                    recent_replies.retain(|(_, _, _, t)| start.elapsed().as_millis() as u64 - *t < 120);
                    recent_replies.push((rid, ep, frame.clone(), start.elapsed().as_millis() as u64));
                    let n = frame.len();
                    let mut reply = vec![ep, 0, (n & 0xff) as u8, ((n >> 8) & 0xff) as u8];
                    reply.extend_from_slice(&hdr[4..8]);
                    reply.extend_from_slice(&frame);
                    redir_send(&mut s, 101, rid, &reply);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        sim
    }

    fn recv_blocking_first(s: &mut UnixStream) -> (u32, u32, Vec<u8>) {
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut hdr = [0u8; 12];
        s.read_exact(&mut hdr).unwrap();
        let u = |o: usize| u32::from_le_bytes([hdr[o], hdr[o + 1], hdr[o + 2], hdr[o + 3]]);
        let (kind, n, id) = (u(0), u(4), u(8));
        let mut body = vec![0u8; n as usize];
        s.read_exact(&mut body).unwrap();
        s.set_read_timeout(None).unwrap();
        (kind, id, body)
    }

    struct LiveEh<'a> {
        host: &'a mut ehci::Host<'static, Controller>,
        addr: u8,
    }

    impl wifi::RadioBus for LiveEh<'_> {
        fn bulk(&mut self, ep: u8, data: &mut [u8], timeout_ms: usize) -> Option<usize> {
            self.host.bulk_xfer(self.addr, ep, 512, timeout_ms.clamp(1, 60), data)
        }
        fn delay_ms(&mut self, ms: u64) {
            std::thread::sleep(Duration::from_millis(ms.min(5)));
        }
    }

    #[test]
    #[ignore = "requires qemu-system-x86_64 with usb-redir"]
    fn wifi_networking_ehci() {
        for key_api_major in [2u8, 1u8] {
            let dir = std::env::temp_dir().join(format!("kui-ehci-wifi-{}-{}", std::process::id(), key_api_major));
            std::fs::create_dir_all(&dir).unwrap();
            let mut bios = [0u8; 65536];
            bios[65520..65524].copy_from_slice(&[0xfa, 0xf4, 0xeb, 0xfd]);
            std::fs::write(dir.join("idle.bin"), bios).unwrap();
            let mut disk = vec![0u8; 2 * 1024 * 1024];
            disk[510..512].copy_from_slice(&[0x55, 0xaa]);
            std::fs::write(dir.join("test.img"), &disk).unwrap();

            let mut vm = Guest(
                Command::new("qemu-system-x86_64")
                    .current_dir(&dir)
                    .args([
                        "-machine", "pc,accel=tcg",
                        "-nodefaults",
                        "-display", "none",
                        "-nic", "none",
                        "-bios", "idle.bin",
                        "-qtest", "unix:bus,server=on,wait=off",
                        "-qtest-log", "/dev/null",
                        "-device", "ich9-usb-ehci1,id=hc,bus=pci.0,addr=04.0",
                        "-drive", "file=test.img,format=raw,if=none,id=d",
                        "-device", "usb-storage,drive=d,bus=hc.0,port=3",
                        "-chardev", "socket,id=radio,path=wireless,server=on,wait=off",
                        "-device", "usb-redir,chardev=radio,id=wifi,bus=hc.0,port=1",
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
            socket.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut bus = Controller(BufReader::new(socket));
            for cmd in [
                "outl 0xcf8 0x80002010",
                "outl 0xcfc 0xea003000",
                "outl 0xcf8 0x80002004",
                "outw 0xcfc 6",
            ] {
                bus.cmd(cmd);
            }

            let peer = UnixStream::connect(dir.join("wireless")).unwrap();
            peer.set_nonblocking(true).unwrap();
            let mut sim = SimMarvell::new();
            sim.key_api_major = key_api_major;
            let stop = Arc::new(AtomicBool::new(false));
            let stop_t = Arc::clone(&stop);
            let server = std::thread::spawn(move || usbredir_radio_loop(peer, sim, stop_t));

            Controller::delay(500);
            let mut boot_log = vec![];
            let boot_info = ehci::probe(&mut bus, 0, &mut boot_log);
            println!("=== boot Wi-Fi on EHCI (key api {key_api_major}) ===\n{}", boot_log.join("\n"));
            assert!(boot_log.iter().any(|x| x.contains("booted flash firmware")), "radio did not boot flash: {boot_log:#?}");
            assert!(boot_log.iter().any(|x| x.contains("disk (read only): 2 MiB, sector 0 read, signature 55aa")), "disk failed alongside Wi-Fi: {boot_log:#?}");
            let info = boot_info.radio.expect("boot radio info must be exported for live Wi-Fi manager");
            assert_eq!(info.key_api_major, key_api_major, "key API version parsed from GET_HW_SPEC TLV");
            assert_eq!(info.mac, wifi_sim::OUR_MAC);

            // Re-open EHCI for live Wi-Fi network manager WITHOUT resetting controller or ports.
            let mut host = ehci::open_live_boxed(bus, info.toggles)
                .expect("live EHCI host must open cleanly after probe");
            let t_start = Instant::now();
            let now_fn = || t_start.elapsed().as_millis() as u64;
            let mut mgr = WifiNetManager::new(
                info.mac,
                info.cmd_out,
                info.cmd_in,
                info.data_out,
                info.data_in,
                info.key_api_major,
                info.aps,
                now_fn(),
            );

            {
                let mut adapter = LiveEh { host: &mut host, addr: info.device_addr };
                // 1. Live non-blocking rescan over EP1.
                mgr.start_scan(now_fn()).unwrap();
                let t0 = Instant::now();
                loop {
                    let n = now_fn();
                    mgr.poll(&mut adapter, n);
                    if !mgr.status().busy {
                        break;
                    }
                    assert!(t0.elapsed().as_millis() < 20_000, "live scan timed out: {:?} logs={:?}", mgr.status(), mgr.log_lines);
                    std::thread::sleep(Duration::from_millis(3));
                }
                assert_eq!(mgr.networks().len(), 2, "live scan found 2 simulated lab APs");

                // 2. WPA2 association, 4-way handshake and key installation over EHCI bulk EP2.
                let wpa_idx = mgr.networks().iter().position(|a| a.bssid == wifi_sim::WPA_BSSID).unwrap();
                mgr.connect(wpa_idx, "", wifi_sim::SECRET_PASS, now_fn(), 0x4242).unwrap();
                let t0 = Instant::now();
                loop {
                    let n = now_fn();
                    mgr.poll(&mut adapter, n);
                    if mgr.status().ip_bound {
                        break;
                    }
                    assert!(t0.elapsed().as_millis() < 40_000, "WPA2+DHCP over EHCI timed out: status={} detail={} logs={:?}", mgr.status().phase, mgr.status().detail, mgr.log_lines);
                    std::thread::sleep(Duration::from_millis(3));
                }
                assert_eq!(mgr.status().ip_text, "192.168.50.50");
                println!("WPA2 connect + DHCP OK over EHCI: IP={}", mgr.status().ip_text);

                // 3. Auto gateway ping after DHCP (plus explicit manual ping).
                let t0 = Instant::now();
                while mgr.status().gateway_ping_ms.is_none() {
                    let n = now_fn();
                    mgr.poll(&mut adapter, n);
                    assert!(t0.elapsed().as_millis() < 10_000, "auto gateway ping failed over EHCI: {}", mgr.status().ping_note);
                    std::thread::sleep(Duration::from_millis(3));
                }
                println!("Gateway ping over Wi-Fi EHCI OK: {} ms", mgr.status().gateway_ping_ms.unwrap());

                // 4. HTTP fetch OpenUI by IPv4 literal over TCP on Wi-Fi data endpoint.
                mgr.start_fetch("http://192.168.50.1:8080/openui", now_fn(), &mut adapter).unwrap();
                let t0 = Instant::now();
                let mut fetched = None;
                while fetched.is_none() {
                    let n = now_fn();
                    mgr.poll(&mut adapter, n);
                    fetched = mgr.take_fetched_oui();
                    assert!(t0.elapsed().as_millis() < 30_000, "HTTP OpenUI fetch over EHCI failed: note={} logs={:?}", mgr.status().fetch_note, mgr.log_lines);
                    std::thread::sleep(Duration::from_millis(3));
                }
                let (_title, src) = fetched.unwrap();
                let mut parser = openui_core::StreamingParser::new();
                parser.push_chunk(&src).unwrap();
                parser.finish().unwrap();
                assert!(parser.program.statements.len() >= 20);
                println!("HTTP OpenUI fetch #1 over EHCI OK ({} bytes)", src.len());

                // 5. Second sequential TCP session by DNS hostname (tests fresh TCP ports/ISNs and DNS).
                mgr.start_fetch("http://openui.lab:8080/openui", now_fn(), &mut adapter).unwrap();
                let t0 = Instant::now();
                let mut fetched2 = None;
                while fetched2.is_none() {
                    let n = now_fn();
                    mgr.poll(&mut adapter, n);
                    fetched2 = mgr.take_fetched_oui();
                    assert!(t0.elapsed().as_millis() < 30_000, "HTTP OpenUI fetch #2 by DNS failed: note={}", mgr.status().fetch_note);
                    std::thread::sleep(Duration::from_millis(3));
                }
                println!("HTTP OpenUI fetch #2 by DNS over EHCI OK");

                // 6. Disconnect and join the open network cleanly on the same live EHCI session.
                mgr.disconnect(&mut adapter, now_fn());
                let open_idx = mgr.networks().iter().position(|a| a.bssid == wifi_sim::OPEN_BSSID).unwrap();
                mgr.connect(open_idx, "", "", now_fn(), 99).unwrap();
                let t0 = Instant::now();
                loop {
                    let n = now_fn();
                    mgr.poll(&mut adapter, n);
                    if mgr.status().ip_bound {
                        break;
                    }
                    assert!(t0.elapsed().as_millis() < 25_000, "open join after WPA2 failed: {}", mgr.status().detail);
                    std::thread::sleep(Duration::from_millis(3));
                }
                println!("Open network join after disconnect over EHCI OK (key api {key_api_major})");
            }

            stop.store(true, AtomicOrdering::Relaxed);
            let sim_result = server.join().unwrap();
            assert_eq!(std::fs::read(dir.join("test.img")).unwrap(), disk, "disk image changed during Wi-Fi session");
            drop(vm);
            assert!(sim_result.m4_ok, "simulated AP never received valid M4");
            assert!(sim_result.ptk_match_ok, "PTK key installed into radio matches handshake");
            assert!(sim_result.gtk_match_ok, "GTK key installed into radio matches handshake");
            assert!(sim_result.keys_installed >= 2);
        }
    }

}
