//! Bare-metal USB 3.0 xHCI (eXtensible Host Controller Interface) PCI driver.
//!
//! Discovers PCI class `0x0C/0x03/0x30` (e.g., QEMU `qemu-xhci` `1B36:000D`), maps its
//! MMIO BAR0 uncacheable, resets and initializes DCBAA, Command Ring, Event Ring + ERST,
//! starts the host controller, scans all Root Hub `PORTSC` registers, and polls the Event Ring.

use alloc::vec::Vec;
use core::hint::spin_loop;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};
use spin::Mutex;

use crate::arch::gdt_idt::without_interrupts;
use crate::drivers::pci::PciDevice;
use crate::mm::{paging, phys_to_virt, pmm};

const XHCI_MMIO_MAP_SIZE: usize = 64 * 1024;
const EVENT_RING_SIZE: usize = 64;
const MAX_TRACKED_PORTS: usize = 64;
const WAIT_SPIN_LIMIT: usize = 1_000_000;

// Operational register offsets from `op_base`.
const OP_USBCMD: u64 = 0x00;
const OP_USBSTS: u64 = 0x04;
const OP_CRCR: u64 = 0x18;
const OP_DCBAAP: u64 = 0x30;
const OP_CONFIG: u64 = 0x38;
const OP_PORTSC_BASE: u64 = 0x400;

// USBCMD bits
const CMD_RS: u32 = 1 << 0;
const CMD_HCRST: u32 = 1 << 1;
const CMD_INTE: u32 = 1 << 2;

// USBSTS bits
const STS_HCH: u32 = 1 << 0;
const STS_EINT: u32 = 1 << 3;
const STS_CNR: u32 = 1 << 11;

// Interrupter 0 register offsets from `ir0_base = mmio_base + rtsoff + 0x20`.
const IR_IMAN: u64 = 0x00;
const IR_IMOD: u64 = 0x04;
const IR_ERSTSZ: u64 = 0x08;
const IR_ERSTBA: u64 = 0x10;
const IR_ERDP: u64 = 0x18;

const IMAN_IP: u32 = 1 << 0;
const IMAN_IE: u32 = 1 << 1;
const ERDP_EHB: u64 = 1 << 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct ErstEntry {
    ring_segment_base: u64,
    ring_segment_size: u16,
    _rsvd0: u16,
    _rsvd1: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Trb {
    param: u64,
    status: u32,
    control: u32,
}

#[derive(Debug, Clone)]
pub struct UsbPortInfo {
    pub port: u8,
    pub connected: bool,
    pub enabled: bool,
    pub speed: u8,
    pub speed_name: &'static str,
}

#[derive(Debug, Clone)]
pub struct XhciInfo {
    pub present: bool,
    pub hci_version: u16,
    pub max_slots: u8,
    pub max_ports: u8,
    pub connected_ports: u8,
    pub running: bool,
    pub events_seen: u64,
    pub ports: Vec<UsbPortInfo>,
}

struct XhciState {
    present: bool,
    op_base: u64,
    ir0_base: u64,
    hci_version: u16,
    max_slots: u8,
    max_ports: u8,
    running: bool,
    evt_ring_phys: u64,
    evt_dequeue: usize,
    evt_ccs: bool,
    events_seen: u64,
    port_count: usize,
    ports: [PortSnapshot; MAX_TRACKED_PORTS],
}

#[derive(Clone, Copy)]
struct PortSnapshot {
    port: u8,
    connected: bool,
    enabled: bool,
    speed: u8,
}

impl PortSnapshot {
    const fn empty() -> Self {
        Self {
            port: 0,
            connected: false,
            enabled: false,
            speed: 0,
        }
    }
}

impl XhciState {
    const fn empty() -> Self {
        Self {
            present: false,
            op_base: 0,
            ir0_base: 0,
            hci_version: 0,
            max_slots: 0,
            max_ports: 0,
            running: false,
            evt_ring_phys: 0,
            evt_dequeue: 0,
            evt_ccs: true,
            events_seen: 0,
            port_count: 0,
            ports: [PortSnapshot::empty(); MAX_TRACKED_PORTS],
        }
    }

    fn scan_ports(&mut self) -> u8 {
        let count = (self.max_ports as usize).min(MAX_TRACKED_PORTS);
        self.port_count = count;
        let mut connected_ports = 0u8;
        for i in 0..count {
            let port_num = (i + 1) as u8;
            let portsc = unsafe { mmio_read32(self.op_base + OP_PORTSC_BASE + (i as u64) * 0x10) };
            let connected = (portsc & (1 << 0)) != 0;
            let enabled = (portsc & (1 << 1)) != 0;
            let speed = ((portsc >> 10) & 0xF) as u8;
            if connected {
                connected_ports = connected_ports.saturating_add(1);
            }
            self.ports[i] = PortSnapshot {
                port: port_num,
                connected,
                enabled,
                speed,
            };
        }
        connected_ports
    }

    fn drain_events(&mut self) {
        if !self.present || self.evt_ring_phys == 0 {
            return;
        }
        let ring_ptr = phys_to_virt(self.evt_ring_phys) as *const Trb;
        let mut advanced = false;

        // Bound to one full ring pass per poll so a misbehaving controller can never hang.
        for _ in 0..EVENT_RING_SIZE {
            let trb = unsafe { read_volatile(ring_ptr.add(self.evt_dequeue)) };
            let trb_cycle = (trb.control & 1) != 0;
            if trb_cycle != self.evt_ccs {
                break;
            }
            self.events_seen = self.events_seen.saturating_add(1);
            self.evt_dequeue += 1;
            if self.evt_dequeue >= EVENT_RING_SIZE {
                self.evt_dequeue = 0;
                self.evt_ccs = !self.evt_ccs;
            }
            advanced = true;
        }

        if advanced {
            let new_erdp = self.evt_ring_phys + (self.evt_dequeue as u64) * 16;
            unsafe {
                // Write updated dequeue pointer and clear Event Handler Busy (EHB, RW1C).
                mmio_write64(self.ir0_base + IR_ERDP, (new_erdp & !0xF) | ERDP_EHB);
                // Clear USBSTS.EINT (RW1C) and IMAN.IP (RW1C) while preserving IMAN.IE.
                let sts = mmio_read32(self.op_base + OP_USBSTS);
                if (sts & STS_EINT) != 0 {
                    mmio_write32(self.op_base + OP_USBSTS, STS_EINT);
                }
                mmio_write32(self.ir0_base + IR_IMAN, IMAN_IP | IMAN_IE);
            }
        }
    }

    fn to_info(&self) -> XhciInfo {
        let mut ports = Vec::with_capacity(self.port_count);
        let mut connected_ports = 0u8;
        for i in 0..self.port_count {
            let p = self.ports[i];
            if p.connected {
                connected_ports = connected_ports.saturating_add(1);
            }
            ports.push(UsbPortInfo {
                port: p.port,
                connected: p.connected,
                enabled: p.enabled,
                speed: p.speed,
                speed_name: speed_name(p.speed),
            });
        }
        XhciInfo {
            present: self.present,
            hci_version: self.hci_version,
            max_slots: self.max_slots,
            max_ports: self.max_ports,
            connected_ports,
            running: self.running,
            events_seen: self.events_seen,
            ports,
        }
    }
}

static STATE: Mutex<XhciState> = Mutex::new(XhciState::empty());

#[inline(always)]
unsafe fn mmio_read32(addr: u64) -> u32 {
    read_volatile(addr as *const u32)
}

#[inline(always)]
unsafe fn mmio_write32(addr: u64, val: u32) {
    write_volatile(addr as *mut u32, val);
}

#[inline(always)]
unsafe fn mmio_write64(addr: u64, val: u64) {
    // Low dword followed by high dword per xHCI spec Table 5-4 / QEMU 32-bit MMIO compliance.
    mmio_write32(addr, (val & 0xFFFF_FFFF) as u32);
    mmio_write32(addr + 4, (val >> 32) as u32);
}

fn speed_name(speed: u8) -> &'static str {
    match speed {
        1 => "Full (12 Mbps)",
        2 => "Low (1.5 Mbps)",
        3 => "High (480 Mbps)",
        4 => "Super (5 Gbps)",
        5 => "Super+ (10 Gbps)",
        _ => "None",
    }
}

fn wait_until<F: Fn() -> bool>(cond: F) -> bool {
    for _ in 0..WAIT_SPIN_LIMIT {
        if cond() {
            return true;
        }
        spin_loop();
    }
    cond()
}

/// Discovers, resets, and initializes an xHCI USB 3.0 Host Controller on PCI.
pub fn init(pci_devices: &[PciDevice]) -> XhciInfo {
    let Some(dev) = pci_devices
        .iter()
        .find(|d| d.class_code == 0x0C && d.subclass == 0x03 && d.prog_if == 0x30)
    else {
        crate::serial_println!("[kui] xHCI: no USB 3.0 xHCI controller found on PCI");
        return info();
    };

    dev.enable_bus_master_mmio();
    let bar0 = dev.read_bar(0);
    if bar0.is_io || bar0.base == 0 {
        crate::serial_println!(
            "[kui] xHCI: invalid BAR0 ({:#x}, is_io={}) on {:04x}:{:04x}",
            bar0.base,
            bar0.is_io,
            dev.vendor_id,
            dev.device_id
        );
        return info();
    }

    let base = paging::map_mmio(bar0.base, XHCI_MMIO_MAP_SIZE);

    let (cap_length, hci_version, max_slots, max_ports, rtsoff) = unsafe {
        let cap0 = mmio_read32(base + 0x00);
        let cap_length = (cap0 & 0xFF) as u64;
        let hci_version = ((cap0 >> 16) & 0xFFFF) as u16;
        let hcsparams1 = mmio_read32(base + 0x04);
        let max_slots = (hcsparams1 & 0xFF) as u8;
        let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
        let rtsoff = (mmio_read32(base + 0x18) & !0x1F) as u64;
        (cap_length, hci_version, max_slots, max_ports, rtsoff)
    };

    if cap_length == 0 || cap_length > 0x1000 || hci_version == 0xFFFF {
        crate::serial_println!(
            "[kui] xHCI: invalid capability registers (cap_len={:#x}, ver={:#06x})",
            cap_length,
            hci_version
        );
        return info();
    }

    let op = base + cap_length;
    let ir0 = base + rtsoff + 0x20;

    // 1. Halt host controller (clear USBCMD.RS) and wait for USBSTS.HCH == 1.
    unsafe {
        let cmd = mmio_read32(op + OP_USBCMD);
        mmio_write32(op + OP_USBCMD, cmd & !CMD_RS);
    }
    let _ = wait_until(|| unsafe { (mmio_read32(op + OP_USBSTS) & STS_HCH) != 0 });

    // 2. Reset host controller (set USBCMD.HCRST) and wait for HCRST == 0 && CNR == 0.
    unsafe {
        let cmd = mmio_read32(op + OP_USBCMD);
        mmio_write32(op + OP_USBCMD, cmd | CMD_HCRST);
    }
    let reset_ok = wait_until(|| unsafe {
        (mmio_read32(op + OP_USBCMD) & CMD_HCRST) == 0
            && (mmio_read32(op + OP_USBSTS) & STS_CNR) == 0
    });
    if !reset_ok {
        crate::serial_println!("[kui] xHCI: warning: controller reset timed out");
    }

    // 3. Allocate zeroed 4 KiB DMA structures: DCBAA, Command Ring, Event Ring, ERST.
    let (Some(dcbaa_phys), Some(cmd_ring_phys), Some(evt_ring_phys), Some(erst_phys)) = (
        pmm::alloc_frame(),
        pmm::alloc_frame(),
        pmm::alloc_frame(),
        pmm::alloc_frame(),
    ) else {
        crate::serial_println!("[kui] xHCI: failed to allocate DMA frames");
        return info();
    };

    // Populate ERST entry 0 pointing to the Event Ring (64 TRBs).
    unsafe {
        let erst = phys_to_virt(erst_phys) as *mut ErstEntry;
        write_volatile(
            erst,
            ErstEntry {
                ring_segment_base: evt_ring_phys,
                ring_segment_size: EVENT_RING_SIZE as u16,
                _rsvd0: 0,
                _rsvd1: 0,
            },
        );
    }
    fence(Ordering::SeqCst);

    // 4. Program CONFIG, DCBAAP, CRCR, and Interrupter 0 Event Ring registers.
    let enabled_slots = max_slots.min(32);
    unsafe {
        mmio_write32(op + OP_CONFIG, enabled_slots as u32);
        mmio_write64(op + OP_DCBAAP, dcbaa_phys);
        // RCS = 1 (bit 0) matches our zeroed Command Ring initial cycle state.
        mmio_write64(op + OP_CRCR, (cmd_ring_phys & !0x3F) | 1);

        // Configure Interrupter 0: ERSTSZ -> ERDP -> ERSTBA -> IMAN.
        mmio_write32(ir0 + IR_IMOD, 0);
        mmio_write32(ir0 + IR_ERSTSZ, 1);
        mmio_write64(ir0 + IR_ERDP, evt_ring_phys & !0xF);
        mmio_write64(ir0 + IR_ERSTBA, erst_phys & !0x3F);
        mmio_write32(ir0 + IR_IMAN, IMAN_IP | IMAN_IE);

        // 5. Start controller (RS | INTE) and wait for HCH == 0.
        mmio_write32(op + OP_USBCMD, CMD_RS | CMD_INTE);
    }
    let running = wait_until(|| unsafe { (mmio_read32(op + OP_USBSTS) & STS_HCH) == 0 });

    // Brief settle spin so QEMU delivers initial Port Status Change events into Event Ring.
    for _ in 0..10_000 {
        spin_loop();
    }

    let snapshot = without_interrupts(|| {
        let mut st = STATE.lock();
        st.present = true;
        st.op_base = op;
        st.ir0_base = ir0;
        st.hci_version = hci_version;
        st.max_slots = max_slots;
        st.max_ports = max_ports;
        st.running = running;
        st.evt_ring_phys = evt_ring_phys;
        st.evt_dequeue = 0;
        st.evt_ccs = true;
        st.events_seen = 0;
        st.drain_events();
        let _ = st.scan_ports();
        st.to_info()
    });

    crate::serial_println!(
        "[kui] xHCI: {:04x}:{:04x} v{:x}.{:02x} @ {:#x} | slots={} ports={} connected={} running={} events={}",
        dev.vendor_id,
        dev.device_id,
        hci_version >> 8,
        hci_version & 0xFF,
        bar0.base,
        snapshot.max_slots,
        snapshot.max_ports,
        snapshot.connected_ports,
        snapshot.running,
        snapshot.events_seen
    );
    for p in &snapshot.ports {
        if p.connected {
            crate::serial_println!(
                "[kui] xHCI:   Root Port {}: CONNECTED enabled={} speed={}",
                p.port,
                p.enabled,
                p.speed_name
            );
        }
    }

    snapshot
}

/// Polls root hub port status registers and drains any pending Event Ring TRBs.
pub fn poll() {
    without_interrupts(|| {
        let mut st = STATE.lock();
        if !st.present {
            return;
        }
        st.running = unsafe { (mmio_read32(st.op_base + OP_USBSTS) & STS_HCH) == 0 };
        st.drain_events();
        let _ = st.scan_ports();
    });
}

/// Returns a snapshot of the xHCI controller and root hub port state.
pub fn info() -> XhciInfo {
    without_interrupts(|| STATE.lock().to_info())
}
