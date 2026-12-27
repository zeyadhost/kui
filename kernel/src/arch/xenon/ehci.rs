//! Boot-time high-speed USB on Xenon. One asynchronous queue per controller.
//! No periodic schedule, hubs, split transactions or interrupts.
use super::usb_desc::{self, SetupPacket};
use alloc::{format, rc::Rc, string::String, vec::Vec};
use core::cell::RefCell;

const CMD: usize = 0;
const STATUS: usize = 4;
const INTR: usize = 8;
const SEGMENT: usize = 0x10;
const ASYNC_LIST: usize = 0x18;
const ROUTE: usize = 0x40;
const PORT: usize = 0x44;
const RUN: u32 = 1;
const RESET: u32 = 2;
const ASYNC: u32 = 1 << 5;
const TRANSFER_DONE: u32 = 1;
const TRANSFER_ERROR: u32 = 1 << 1;
const HOST_ERROR: u32 = 1 << 4;
const HALTED: u32 = 1 << 12;
const SCHEDULE: u32 = 1 << 15;
const CONNECT: u32 = 1;
const ENABLE: u32 = 4;
const RESET_PORT: u32 = 1 << 8;
const POWER: u32 = 1 << 12;
const COMPANION: u32 = 1 << 13;

// One 4 KiB-aligned physical page. Descriptors sit above the whole 68-byte QH
// (including hw_buf_hi), and every transfer fits below the first 4 KiB boundary
// from PAYLOAD so only hw_buf[0] is ever needed.
const FIRST: usize = 96;
const DATA: usize = 128;
const STATUS_TD: usize = 160;
const SETUP: usize = 192;
const PAYLOAD: usize = 256;
pub const MAX_BULK: usize = 2048;
pub const DMA_BYTES: usize = PAYLOAD + MAX_BULK;

const HALT_TD: u32 = 1 << 6;

fn toggle_index(ep: u8) -> usize {
    ((ep & 0x0f) as usize) * 2 + ((ep >> 7) as usize)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulkOutcome {
    pub ok: bool,
    pub bytes: usize,
    pub packets: usize,
    pub halt: bool,
}

/// Interpret a finished (or cleanly stopped) bulk qTD token.
pub fn bulk_outcome(token: u32, qtd_len: usize, mps: usize, _input: bool) -> BulkOutcome {
    // Status bits 2..7: MMF, XACT, BABBLE, DBE, HALT, ACTIVE. Bit 0 (PING) and
    // bit 1 (STS split state) are not bulk completion errors.
    let flags = token & 0xfc;
    let left = ((token >> 16) & 0x7fff) as usize;
    let done = qtd_len.saturating_sub(left).min(qtd_len);
    // Clean completion with 0 residual bytes consumed is a received ZLP (which
    // toggles data PID once). Timeout with ACTIVE still set and 0 bytes is NAK-only.
    let packets = if done == 0 {
        if flags == 0 { 1 } else { 0 }
    } else {
        done.div_ceil(mps.max(1))
    };
    BulkOutcome {
        ok: flags == 0,
        bytes: done,
        packets,
        halt: token & HALT_TD != 0,
    }
}
const END: u32 = 1;
const ACTIVE: u32 = 1 << 7;
const IOC: u32 = 1 << 15;
const DATA1: u32 = 1 << 31;
const PID_IN: u32 = 1 << 8;
const PID_SETUP: u32 = 2 << 8;

// Offsets passed to the bus are relative to the capability registers.
// publish/collect only run with the schedule stopped.
pub trait Bus {
    fn read(&mut self, offset: usize) -> u32;
    fn write(&mut self, offset: usize, value: u32);
    fn delay(ms: u64);
    fn dma(&self) -> u32;
    fn publish(&mut self, bytes: &[u8; DMA_BYTES]);
    fn collect(&mut self, bytes: &mut [u8; DMA_BYTES]);
}

pub struct Host<'a, B> {
    bus: &'a mut B,
    op: usize,
    stuck: bool,
    // Per-endpoint-address data toggle (OUT and IN of the same number kept apart).
    bulk_toggles: [bool; 32],
    found: Devices,
    pub last_bulk_token: u32,
    pub last_bulk_sts: u32,
}

#[derive(Default)]
pub struct Devices {
    pub radio: Option<BootRadioInfo>,
    pub disk: Option<BootDisk>,
}

pub struct BootDisk {
    addr: u8,
    device: super::usb_disk::Device,
    toggles: [bool; 32],
}

// Disk commands and background polling run sequentially on the desktop thread.
// Share one live queue so a failed schedule halt is visible to every device.
pub type LiveHost<B> = Rc<RefCell<Host<'static, B>>>;

pub struct Storage<B: 'static> {
    pub host: LiveHost<B>,
    pub disk: BootDisk,
}

impl<B: Bus> super::fat32::Media for Storage<B> {
    fn sectors(&self) -> u32 {
        self.disk.device.sectors
    }

    fn read(&mut self, lba: u32, out: &mut [u8; 512]) -> Result<(), &'static str> {
        self.io(super::usb_disk::Request::Read(lba, out))
    }

    fn write(&mut self, lba: u32, data: &[u8; 512]) -> Result<(), &'static str> {
        self.io(super::usb_disk::Request::Write(lba, data))
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.io(super::usb_disk::Request::Flush)
    }
}

impl<B: Bus> Storage<B> {
    fn io(&mut self, request: super::usb_disk::Request<'_>) -> Result<(), &'static str> {
        let mut host = self.host.try_borrow_mut().map_err(|_| "USB controller busy")?;
        let disk = &mut self.disk;
        // A shared controller can have two devices with the same endpoint
        // numbers. The data toggles belong to the device, not to the queue.
        core::mem::swap(&mut host.bulk_toggles, &mut disk.toggles);
        let result = disk.device.io(request, |ep, data| {
            host.bulk_xfer(disk.addr, ep, 512, 500, data)
        });
        core::mem::swap(&mut host.bulk_toggles, &mut disk.toggles);
        result
    }
}

/// Information handed to the live Wi-Fi manager after boot-time bring-up.
/// All fields are owned so the EHCI bus can be re-opened for live polling.
pub struct BootRadioInfo {
    pub device_addr: u8,
    pub cmd_out: u8,
    pub cmd_in: u8,
    pub data_out: u8,
    pub data_in: u8,
    pub mac: [u8; 6],
    pub key_api_major: u8,
    pub aps: Vec<super::wifi::AccessPoint>,
    pub toggles: [bool; 32],
}

fn put(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn descriptor(buf: &mut [u8], offset: usize, next: u32, token: u32, data: u32) {
    put(buf, offset, next);
    put(buf, offset + 4, next);
    put(buf, offset + 8, token | (3 << 10) | ACTIVE);
    put(buf, offset + 12, data);
}

impl<B: Bus> Host<'_, B> {
    fn read(&mut self, reg: usize) -> u32 {
        self.bus.read(self.op + reg)
    }

    fn write(&mut self, reg: usize, value: u32) {
        self.bus.write(self.op + reg, value)
    }

    fn wait(&mut self, reg: usize, mask: u32, expected: u32, ms: usize) -> bool {
        for _ in 0..ms {
            let v = self.read(reg);
            if v != u32::MAX && v & mask == expected {
                return true;
            }
            B::delay(1);
        }
        false
    }

    fn start(&mut self, ports: usize) -> Result<(), &'static str> {
        self.write(INTR, 0);
        self.write(CMD, 0);
        if !self.wait(STATUS, HALTED, HALTED, 20) {
            return Err("halt timeout");
        }
        self.write(CMD, RESET);
        if !self.wait(CMD, RESET, 0, 100) {
            return Err("reset timeout");
        }
        self.write(INTR, 0);
        if self.bus.read(8) & 1 != 0 {
            self.write(SEGMENT, 0);
        }
        self.write(CMD, RUN);
        if !self.wait(STATUS, HALTED, 0, 20) {
            return Err("run timeout");
        }
        self.write(ROUTE, 1);
        for i in 0..ports {
            self.write(PORT + i * 4, POWER);
        }
        B::delay(100);
        Ok(())
    }

    fn high_speed(&mut self, port: usize) -> bool {
        let s = self.read(port);
        // Empty ports also belong to OHCI for keyboard/pad hotplug.
        if s & CONNECT != 0 && (s >> 10) & 3 != 1 {
            self.write(port, POWER | RESET_PORT);
            B::delay(60);
            self.write(port, POWER);
            if self.wait(port, RESET_PORT, 0, 20) {
                B::delay(15);
                if self.read(port) & (CONNECT | ENABLE | COMPANION) == CONNECT | ENABLE {
                    return true;
                }
            }
        }
        self.write(port, POWER | COMPANION);
        false
    }

    // Returns true once the async schedule is confirmed stopped and the DMA
    // page has been collected, so callers can inspect qTD/overlay tokens.
    fn submit(
        &mut self,
        addr: u8,
        ep: u8,
        mps: u16,
        buf: &mut [u8; DMA_BYTES],
        timeout_ms: usize,
    ) -> bool {
        if self.stuck {
            return false;
        }
        let base = self.bus.dma();
        // A circular list of one high-speed QH. Like Linux EHCI, bulk endpoints
        // keep hardware-maintained data toggle (QH_TOGGLE_CTL = 0) in QH overlay
        // hw_token (byte 24, already set by caller); control takes toggle from qTD.
        let toggle_ctl = if ep == 0 { 1 << 14 } else { 0 };
        put(buf, 0, base | 2);
        put(
            buf,
            4,
            (4 << 28)
                | (u32::from(mps) << 16)
                | (1 << 15)
                | toggle_ctl
                | (2 << 12)
                | (u32::from(ep & 15) << 8)
                | u32::from(addr),
        );
        put(buf, 8, 1 << 30);
        put(buf, 12, 0);
        put(buf, 16, base + FIRST as u32);
        put(buf, 20, END);
        self.bus.publish(buf);
        self.write(STATUS, 0x3f);
        self.write(ASYNC_LIST, base);
        self.write(CMD, RUN | ASYNC);
        if !self.wait(STATUS, SCHEDULE, SCHEDULE, 100) {
            self.stuck = true;
            return false;
        }
        for _ in 0..timeout_ms {
            let status = self.read(STATUS);
            if status & (HALTED | HOST_ERROR | TRANSFER_ERROR | TRANSFER_DONE) != 0 {
                break;
            }
            B::delay(1);
        }
        self.write(CMD, RUN);
        if !self.wait(STATUS, SCHEDULE, 0, 100) {
            // Never recycle a page still owned by a controller.
            self.stuck = true;
            return false;
        }
        // Leave ASYNC_LIST registered at our page (Linux never zeroes ASYNCLISTADDR
        // between transactions); it is only updated at controller reset.
        self.bus.collect(buf);
        true
    }

    fn control(&mut self, addr: u8, mps: u16, setup: SetupPacket, out: &mut [u8]) -> Option<usize> {
        let len = out.len();
        if mps != 64
            || len > 512
            || (len > 0 && setup.bytes[0] & 0x80 == 0)
            || setup.bytes[6..] != (len as u16).to_le_bytes()
        {
            return None;
        }
        let mut buf = [0; DMA_BYTES];
        let base = self.bus.dma();
        buf[SETUP..SETUP + 8].copy_from_slice(&setup.bytes);
        let status = base + STATUS_TD as u32;
        let next = if len == 0 { status } else { base + DATA as u32 };
        descriptor(
            &mut buf,
            FIRST,
            next,
            PID_SETUP | (8 << 16),
            base + SETUP as u32,
        );
        if len != 0 {
            descriptor(
                &mut buf,
                DATA,
                status,
                DATA1 | PID_IN | ((len as u32) << 16),
                base + PAYLOAD as u32,
            );
        }
        let pid = if len == 0 { PID_IN } else { 0 };
        descriptor(&mut buf, STATUS_TD, END, DATA1 | IOC | pid, 0);
        if !self.submit(addr, 0, mps, &mut buf, 250)
            || !retired(&buf, FIRST)
            || !retired(&buf, STATUS_TD)
            || (len > 0 && !retired(&buf, DATA))
        {
            return None;
        }
        out.copy_from_slice(&buf[PAYLOAD..PAYLOAD + len]);
        Some(len)
    }

    fn clear_endpoint_halt(&mut self, addr: u8, ep: u8) {
        if self.stuck {
            return;
        }
        let _ = self.control(
            addr,
            64,
            SetupPacket::new(0x02, usb_desc::REQ_CLEAR_FEATURE, 0, u16::from(ep), 0),
            &mut [],
        );
        self.bulk_toggles[toggle_index(ep)] = false;
    }

    #[allow(dead_code)] // Live host health diagnostic used by tests and supervisors.
    pub fn is_stuck(&self) -> bool {
        self.stuck
    }

    pub fn bulk_xfer(
        &mut self,
        addr: u8,
        ep: u8,
        mps: usize,
        timeout_ms: usize,
        bytes: &mut [u8],
    ) -> Option<usize> {
        self.last_bulk_token = 0;
        self.last_bulk_sts = self.read(STATUS);
        if ep & 0x0f == 0 || mps == 0 || mps > MAX_BULK || bytes.is_empty() || bytes.len() > MAX_BULK {
            self.last_bulk_token = 0xe000_0001;
            return None;
        }
        let tidx = toggle_index(ep);
        let toggle = self.bulk_toggles[tidx];
        let input = ep & 0x80 != 0;
        // For short IN requests (e.g. 8-byte capacity or 13-byte CSW) give the
        // controller a full max-packet-sized window so a skipped-data CSW or
        // short packet can never overflow the buffer; short packets end the qTD.
        let qtd_len = if input {
            bytes.len().max(mps).min(MAX_BULK)
        } else {
            bytes.len()
        };
        let mut buf = [0; DMA_BYTES];
        if !input {
            buf[PAYLOAD..PAYLOAD + bytes.len()].copy_from_slice(bytes);
        }
        let mut token = IOC | ((qtd_len as u32) << 16);
        if input {
            token |= PID_IN;
        }
        if toggle {
            token |= DATA1;
        }
        descriptor(&mut buf, FIRST, END, token, self.bus.dma() + PAYLOAD as u32);
        put(&mut buf, 24, if toggle { DATA1 } else { 0 });
        if !self.submit(addr, ep, mps as u16, &mut buf, timeout_ms) {
            self.bulk_toggles[tidx] = false;
            self.last_bulk_token = 0xe000_0002;
            self.last_bulk_sts = self.read(STATUS);
            return None;
        }
        // While QH's current pointer still names FIRST, HC's live token state
        // (including HALT and residual length) is in QH overlay hw_token at 24.
        let base = self.bus.dma() as usize;
        let overlay_next = u32::from_le_bytes(buf[16..20].try_into().unwrap()) as usize;
        let token_now = if overlay_next & !0x1f == base + FIRST {
            u32::from_le_bytes(buf[24..28].try_into().unwrap())
        } else {
            u32::from_le_bytes(buf[FIRST + 8..FIRST + 12].try_into().unwrap())
        };
        let outcome = bulk_outcome(token_now, qtd_len, mps, input);
        self.last_bulk_token = token_now;
        self.last_bulk_sts = self.read(STATUS);
        if outcome.halt {
            // Device halted endpoint: CLEAR_FEATURE resets device toggle to 0.
            self.clear_endpoint_halt(addr, ep);
            return None;
        }
        if outcome.packets & 1 == 1 {
            self.bulk_toggles[tidx] = !toggle;
        }
        if !outcome.ok {
            // Pure NAK timeout (nothing ACKed into DMA) transfers no packet and leaves
            // toggle unchanged. If bytes did arrive into DMA before schedule stop, they
            // were ACKed on the wire (toggle advanced), so deliver them rather than
            // dropping silently; upper-layer framing/checksums validate completeness.
            if !input || outcome.bytes == 0 {
                return None;
            }
        }
        let n = outcome.bytes.min(bytes.len());
        if input {
            bytes[..n].copy_from_slice(&buf[PAYLOAD..PAYLOAD + n]);
        }
        Some(n)
    }

    fn bot_reset(&mut self, addr: u8, pipes: super::usb_disk::Pipes) {
        // USB Mass Storage Bulk-Only Reset (0xFF) then ClearHalt on both pipes,
        // matching Linux usb_stor_Bulk_reset (transport.c).
        let _ = self.control(
            addr,
            64,
            SetupPacket::new(0x21, 0xFF, 0, u16::from(pipes.interface()), 0),
            &mut [],
        );
        B::delay(100);
        for ep in [pipes.output(), pipes.input()] {
            self.clear_endpoint_halt(addr, ep);
            self.bulk_toggles[toggle_index(ep)] = false;
        }
    }

    fn device(&mut self, addr: u8, name: &str, log: &mut Vec<String>) -> bool {
        let Some(dev) =
            usb_desc::identify(addr, true, |a, m, s, b| self.control(a, m, s, b), B::delay)
        else {
            let status = self.read(STATUS);
            log.push(format!(
                "{name} device descriptor failed, status={status:04x}"
            ));
            return false;
        };
        log.push(format!("{name} {}", dev.label()));
        let Some(cfg) = usb_desc::configuration(addr, 64, |a, m, s, b| self.control(a, m, s, b))
        else {
            log.push(format!("{name} configuration unavailable"));
            return true;
        };
        cfg.describe(log);
        if let Some(pipes) =
            super::usb_disk::pipes(&cfg).filter(|_| matches!(dev.device_class, 0 | 8))
        {
            let setup = SetupPacket::set_configuration(cfg.config_value);
            if self.control(addr, 64, setup, &mut []).is_none() {
                log.push(format!("{name} disk configuration failed"));
                return true;
            }
            B::delay(10);
            self.bot_reset(addr, pipes);
            let first = super::usb_disk::inspect(
                pipes,
                |ep, buf| self.bulk_xfer(addr, ep, 512, 1000, buf),
                B::delay,
            );
            let result = if first.is_ok() {
                first
            } else {
                self.bot_reset(addr, pipes);
                super::usb_disk::inspect(
                    pipes,
                    |ep, buf| self.bulk_xfer(addr, ep, 512, 1000, buf),
                    B::delay,
                )
            };
            match result {
                Ok((summary, device)) => {
                    log.push(format!("  disk (read only): {summary}"));
                    if self.found.disk.is_none() {
                        self.found.disk = Some(BootDisk { addr, device, toggles: self.bulk_toggles });
                    }
                }
                Err(e) => log.push(format!("  disk (read only): {e}")),
            }
        }
        if dev.vid == super::wifi::VENDOR_ID && dev.pid == super::wifi::PRODUCT_ID {
            let data_eps = super::wifi::data_endpoints(&cfg);
            if let Some((out_ep, in_ep)) = super::wifi::command_endpoints(&cfg) {
                let setup = SetupPacket::set_configuration(cfg.config_value);
                if self.control(addr, 64, setup, &mut []).is_some() {
                    B::delay(50);
                    let summary = {
                        let mut adapter = RadioAdapter { host: self, addr };
                        super::wifi::bring_up(&mut adapter, out_ep, in_ep, log)
                    };
                    if summary.running {
                        if let Some((d_out, d_in)) = data_eps {
                            self.found.radio = Some(BootRadioInfo {
                                device_addr: addr,
                                cmd_out: out_ep,
                                cmd_in: in_ep,
                                data_out: d_out,
                                data_in: d_in,
                                mac: summary.mac.unwrap_or([0x02, 0x58, 0x78, 0x88, 0x01, addr]),
                                key_api_major: summary.key_api_major,
                                aps: summary.aps,
                                toggles: self.bulk_toggles,
                            });
                        } else {
                            log.push(String::from("wifi: data endpoints missing; live manager disabled"));
                        }
                    }
                } else {
                    log.push(format!("{name} radio configuration failed"));
                }
            } else {
                log.push(String::from("wifi: command endpoints missing"));
            }
        }
        true
    }
}

// Reject halted, active, partial and transaction-error qTDs. All current
// requests have exact lengths, including the short descriptor prefix.
fn retired(buf: &[u8], td: usize) -> bool {
    residual(buf, td) == Some(0)
}

fn residual(buf: &[u8], td: usize) -> Option<usize> {
    let token = u32::from_le_bytes(buf[td + 8..td + 12].try_into().unwrap());
    (token & 0xfc == 0).then_some(((token >> 16) & 0x7fff) as usize)
}

pub fn probe(bus: &mut impl Bus, index: usize, log: &mut Vec<String>) -> Devices {
    let caps = bus.read(0);
    let op = (caps & 0xff) as usize;
    let ports = (bus.read(4) & 15) as usize;
    if !(0x10..=0x80).contains(&op)
        || op & 3 != 0
        || caps >> 16 != 0x100
        || !(1..=8).contains(&ports)
        || bus.dma() & 4095 != 0
        || bus.dma() == 0
    {
        log.push(format!(
            "ehci{index}: caps={caps:08x} ports={ports}, skipped"
        ));
        return Devices::default();
    }
    let mut host = Host {
        bus,
        op,
        stuck: false,
        bulk_toggles: [false; 32],
        found: Devices::default(),
        last_bulk_token: 0,
        last_bulk_sts: 0,
    };
    if let Err(e) = host.start(ports) {
        log.push(format!("ehci{index}: {e}"));
        return Devices::default();
    }
    let mut found = 0;
    let mut connected: u8 = 0;
    for i in 0..ports {
        let port = PORT + 4 * i;
        if host.read(port) & CONNECT != 0 {
            connected |= 1 << i;
        }
        if host.high_speed(port) {
            found += 1;
            host.bulk_toggles.fill(false);
            let name = format!("ehci{index}.{} HS", i + 1);
            if !host.device((i + 1) as u8, &name, log) {
                // Don't leave a failed device at address zero during the next reset.
                host.write(port, POWER);
                if !host.wait(port, ENABLE, 0, 10) {
                    host.stuck = true;
                }
            }
            if host.stuck {
                host.write(ROUTE, 0);
                host.write(CMD, 0);
                log.push(format!(
                    "ehci{index}: queue or port timeout, returned to OHCI"
                ));
                return Devices::default();
            }
        }
    }
    log.push(format!(
        "ehci{index}: {ports} ports, connected={connected:02x}, {found} high-speed"
    ));
    host.found
}

/// Re-open an already running EHCI controller for non-blocking live I/O without
/// resetting ports or endpoints. Restores the bulk data toggles exported from probe.
pub fn open_live_boxed<B: Bus + 'static>(bus: B, toggles: [bool; 32]) -> Option<Host<'static, B>> {
    let leaked: &'static mut B = alloc::boxed::Box::leak(alloc::boxed::Box::new(bus));
    let caps = leaked.read(0);
    let op = (caps & 0xff) as usize;
    if !(0x10..=0x80).contains(&op) || caps == u32::MAX {
        return None;
    }
    if leaked.read(op + STATUS) & HALTED != 0 {
        return None;
    }
    Some(Host {
        bus: leaked,
        op,
        stuck: false,
        bulk_toggles: toggles,
        found: Devices::default(),
        last_bulk_token: 0,
        last_bulk_sts: 0,
    })
}

struct RadioAdapter<'a, 'b, B: Bus> {
    host: &'a mut Host<'b, B>,
    addr: u8,
}

impl<B: Bus> super::wifi::RadioBus for RadioAdapter<'_, '_, B> {
    fn bulk(&mut self, ep: u8, data: &mut [u8], timeout_ms: usize) -> Option<usize> {
        self.host.bulk_xfer(self.addr, ep, 512, timeout_ms, data)
    }

    fn delay_ms(&mut self, ms: u64) {
        B::delay(ms);
    }
}
