//! Enumerate devices on xHCI root ports, including composite HID and storage.
#[path = "storage.rs"]
pub(in crate::drivers) mod storage;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use super::{
    mmio_read32, mmio_write32, ps2, Trb, XhciState, OP_PORTSC_BASE, OP_USBSTS, PORT_RW, STS_HCH,
};
use crate::arch::pic_pit;
use crate::mm::{phys_to_virt, pmm};

const RING_LEN: usize = 32;
const BUFFER_OFFSET: u64 = 1024;
const MAX_CONFIG: usize = 1024;
const PORT_RESET: u32 = 1 << 4;

pub(super) struct DmaPage(u64);

impl DmaPage {
    pub(super) fn new() -> Option<Self> {
        pmm::alloc_dma32(1).map(Self)
    }

    pub(super) fn phys(&self) -> u64 {
        self.0
    }

    pub(super) fn set_u64(&self, index: usize, value: u64) {
        unsafe { write_volatile((phys_to_virt(self.0) as *mut u64).add(index), value) };
    }

    fn set_u32(&self, offset: usize, value: u32) {
        unsafe { write_volatile(phys_to_virt(self.0).add(offset).cast::<u32>(), value) };
    }
}

impl Drop for DmaPage {
    fn drop(&mut self) {
        pmm::free_contiguous(self.0, 1);
    }
}

pub(super) struct Ring {
    page: DmaPage,
    next: usize,
    cycle: bool,
}

impl Ring {
    pub(super) fn new() -> Option<Self> {
        Some(Self {
            page: DmaPage::new()?,
            next: 0,
            cycle: true,
        })
    }

    pub(super) fn phys(&self) -> u64 {
        self.page.phys()
    }

    fn buffer(&self) -> u64 {
        self.phys() + BUFFER_OFFSET
    }

    fn enqueue(&mut self, param: u64, status: u32, control: u32) -> u64 {
        let phys = self.phys();
        let index = self.next;
        let cycle = u32::from(self.cycle);
        if index == RING_LEN - 2 {
            // Install the link before making the last data TRB visible.
            write_trb(phys, index + 1, phys, 0, (6 << 10) | (1 << 1) | cycle);
            self.next = 0;
            self.cycle = !self.cycle;
        } else {
            self.next += 1;
        }
        write_trb(phys, index, param, status, control | cycle);
        phys + index as u64 * 16
    }
}

fn write_trb(phys: u64, index: usize, param: u64, status: u32, control: u32) {
    let address = unsafe { (phys_to_virt(phys) as *mut Trb).add(index) };
    unsafe {
        write_volatile(core::ptr::addr_of_mut!((*address).param), param);
        write_volatile(core::ptr::addr_of_mut!((*address).status), status);
        fence(Ordering::Release);
        write_volatile(core::ptr::addr_of_mut!((*address).control), control);
    }
}

#[derive(Clone, Copy)]
enum DeviceKind {
    Keyboard,
    Mouse,
    Tablet,
}

#[derive(Clone, Copy)]
struct Endpoint {
    interface: u8,
    index: u8,
    packet: u16,
    interval: u8,
    kind: DeviceKind,
}

fn boot_interfaces(config: &[u8], speed: u8) -> Option<Vec<Endpoint>> {
    if config.get(1) != Some(&2) || config.first().copied().unwrap_or(0) < 9 {
        return None;
    }
    let mut endpoints: Vec<Endpoint> = Vec::new();
    let mut interface = None;
    let mut rest = config;
    while !rest.is_empty() {
        let length = usize::from(rest[0]);
        if length < 2 || length > rest.len() {
            return None;
        }
        let (descriptor, tail) = rest.split_at(length);
        rest = tail;
        match descriptor[1] {
            4 => {
                interface = match descriptor.get(2..8) {
                    Some([id, 0, _, 3, 1, 1]) => Some((*id, DeviceKind::Keyboard)),
                    Some([id, 0, _, 3, 1, 2]) => Some((*id, DeviceKind::Mouse)),
                    Some([id, 0, _, 3, 0, 0]) => Some((*id, DeviceKind::Tablet)),
                    _ => None,
                };
            }
            5 if length >= 7 && descriptor[2] & 0xF0 == 0x80 && descriptor[3] & 3 == 3 => {
                let Some((interface_id, kind)) = interface.take() else {
                    continue;
                };
                let address = descriptor[2] & 15;
                let packet = u16::from_le_bytes([descriptor[4], descriptor[5]]);
                let minimum = match kind {
                    DeviceKind::Keyboard => 8,
                    DeviceKind::Mouse => 3,
                    DeviceKind::Tablet => 5,
                };
                if address == 0
                    || !(minimum..=64).contains(&packet)
                    || descriptor[6] == 0
                    || (speed == 3 && descriptor[6] > 16)
                    || endpoints.iter().any(|ep| ep.index == address * 2 + 1)
                {
                    continue;
                }
                let interval = if speed == 3 {
                    descriptor[6] - 1
                } else {
                    (u32::from(descriptor[6]) * 8).ilog2() as u8
                };
                endpoints.push(Endpoint {
                    interface: interface_id,
                    index: address * 2 + 1,
                    packet,
                    interval,
                    kind,
                });
            }
            _ => {}
        }
    }
    Some(endpoints)
}

struct InputEndpoint {
    spec: Endpoint,
    ring: Ring,
    pending: u64,
    buttons: u8,
    has_wheel: bool,
    keys: [u8; 6],
    modifiers: u8,
    super_held: bool,
    super_tap: bool,
}

impl InputEndpoint {
    fn schedule(&mut self, doorbell: u64) {
        self.pending = self.ring.enqueue(
            self.ring.buffer(),
            u32::from(self.spec.packet),
            (1 << 10) | (1 << 5) | (1 << 2),
        );
        fence(Ordering::Release);
        unsafe { mmio_write32(doorbell, u32::from(self.spec.index)) };
    }

    fn complete(&mut self, event: Trb, doorbell: u64) {
        if event.param != self.pending {
            return;
        }
        let remaining = (event.status & 0xFF_FFFF) as usize;
        let length = usize::from(self.spec.packet).saturating_sub(remaining);
        if !matches!(event.status >> 24, 1 | 13) {
            self.buttons = 0;
            return;
        }
        let data = phys_to_virt(self.ring.buffer());
        match self.spec.kind {
            DeviceKind::Tablet if length >= 5 => unsafe {
                self.buttons = read_volatile(data) & 7;
                let axis = |i| {
                    u16::from_le_bytes([read_volatile(data.add(i)), read_volatile(data.add(i + 1))])
                };
                let wheel = if self.has_wheel && length >= 6 {
                    read_volatile(data.add(5)) as i8
                } else {
                    0
                };
                ps2::usb_absolute(axis(1), axis(3), wheel);
            },
            DeviceKind::Mouse if length >= 3 => unsafe {
                self.buttons = read_volatile(data) & 7;
                ps2::usb_mouse_motion(
                    read_volatile(data.add(1)) as i8,
                    read_volatile(data.add(2)) as i8,
                    if length >= 4 { read_volatile(data.add(3)) as i8 } else { 0 },
                );
            },
            DeviceKind::Keyboard if length >= 8 => {
                let modifiers = unsafe { read_volatile(data) };
                let keys = core::array::from_fn(|i| unsafe { read_volatile(data.add(i + 2)) });
                let super_held = modifiers & 0x88 != 0;
                if super_held && !self.super_held {
                    self.super_tap = true;
                }
                if super_held && (modifiers & !0x88 != 0 || keys != [0; 6]) {
                    self.super_tap = false;
                }
                if !super_held && self.super_held && self.super_tap {
                    ps2::super_tap();
                }
                self.super_held = super_held;
                ps2::usb_modifiers(modifiers);
                for bit in 0..8 {
                    let mask = 1 << bit;
                    if modifiers & mask != self.modifiers & mask {
                        ps2::usb_raw_modifier(bit, modifiers & mask != 0);
                    }
                }
                self.modifiers = modifiers;

                // HID reports the whole pressed set rather than transition
                // events. Phantom rollover reports are treated as a release of
                // every key so a game cannot keep moving after missed input.
                let current = if keys.iter().any(|&key| (1..=3).contains(&key)) {
                    [0; 6]
                } else {
                    keys
                };
                for &key in self.keys.iter().filter(|&&key| key != 0) {
                    if !current.contains(&key) {
                        ps2::usb_raw_key(key, false);
                    }
                }
                for (index, &key) in current.iter().enumerate() {
                    if key != 0
                        && !self.keys.contains(&key)
                        && !current[..index].contains(&key)
                    {
                        ps2::usb_raw_key(key, true);
                        if !super_held {
                            ps2::usb_key(key, modifiers);

                        }
                    }
                }
                self.keys = current;
            }
            _ => {}
        }
        self.schedule(doorbell);
    }
}

pub(super) struct UsbDevice {
    port: u8,
    slot: u8,
    _output: DmaPage,
    input: DmaPage,
    control: Ring,
    endpoints: Vec<InputEndpoint>,
    storage: Option<storage::MassStorage>,
}

impl UsbDevice {
    fn new(port: u8, slot: u8) -> Option<Self> {
        Some(Self {
            port,
            slot,
            _output: DmaPage::new()?,
            input: DmaPage::new()?,
            control: Ring::new()?,
            endpoints: Vec::new(),
            storage: None,
        })
    }
}

impl XhciState {
    fn ring_doorbell(&self, slot: u8, index: u32) {
        fence(Ordering::Release);
        unsafe { mmio_write32(self.doorbells + u64::from(slot) * 4, index) };
    }

    fn dispatch_input(&mut self, event: Trb) {
        if kind(&event) != 32 {
            return;
        }
        let slot = (event.control >> 24) as u8;
        let endpoint = ((event.control >> 16) & 31) as u8;
        if let Some(input) = self
            .devices
            .iter_mut()
            .find(|dev| dev.slot == slot)
            .and_then(|dev| {
                dev.endpoints
                    .iter_mut()
                    .find(|ep| ep.spec.index == endpoint)
            })
        {
            input.complete(event, self.doorbells + u64::from(slot) * 4);
        }
    }

    fn wait_for_event(&mut self, matches: impl Fn(&Trb) -> bool) -> Option<Trb> {
        let start = pic_pit::uptime_ms();
        for _ in 0..4_000_000 {
            if let Some(event) = self.pop_event() {
                if matches(&event) {
                    return Some(event);
                }
                self.dispatch_input(event);
            } else {
                core::hint::spin_loop();
            }
            if pic_pit::uptime_ms().saturating_sub(start) > 250 {
                break;
            }
        }
        None
    }

    fn command(&mut self, command: u32, slot: u8, param: u64) -> Option<Trb> {
        if self.stopped {
            return None;
        }
        let address = self
            .command
            .enqueue(param, 0, (command << 10) | (u32::from(slot) << 24));
        self.ring_doorbell(0, 0);
        let Some(event) = self.wait_for_event(|event| kind(event) == 33 && event.param == address)
        else {
            self.stopped = true;
            crate::serial_println!("[USB] xHCI command {command} timed out");
            return None;
        };
        if event.status >> 24 == 1 {
            Some(event)
        } else {
            crate::serial_println!(
                "[USB] xHCI command {command} returned {}",
                event.status >> 24
            );
            None
        }
    }

    fn control(&mut self, device: &mut UsbDevice, request: [u8; 8]) -> Option<Vec<u8>> {
        let length = usize::from(u16::from_le_bytes([request[6], request[7]]));
        if length > MAX_CONFIG || (length != 0 && request[0] & 0x80 == 0) {
            return None;
        }
        let buffer = device.control.buffer();
        unsafe { core::ptr::write_bytes(phys_to_virt(buffer), 0, length) };
        let transfer_type = if length > 0 { 3 } else { 0 };
        device.control.enqueue(
            u64::from_le_bytes(request),
            8,
            (2 << 10) | (1 << 6) | (transfer_type << 16),
        );
        let data = (length > 0).then(|| {
            device
                .control
                .enqueue(buffer, length as u32, (3 << 10) | (1 << 16) | (1 << 2))
        });
        let status =
            device
                .control
                .enqueue(0, 0, (4 << 10) | (1 << 5) | (u32::from(length == 0) << 16));
        self.ring_doorbell(device.slot, 1);
        let mut actual = length;
        for _ in 0..2 {
            let event = self.wait_for_event(|event| {
                kind(event) == 32
                    && (event.control >> 24) as u8 == device.slot
                    && ((event.control >> 16) & 31) == 1
            })?;
            match (event.param, event.status >> 24) {
                (address, 1) if address == status => {
                    return Some(
                        (0..actual)
                            .map(|offset| unsafe {
                                read_volatile(phys_to_virt(buffer).add(offset))
                            })
                            .collect(),
                    );
                }
                (address, 13) if Some(address) == data => {
                    actual = length.checked_sub((event.status & 0xFF_FFFF) as usize)?;
                }
                _ => return None,
            }
        }
        None
    }

    fn make_endpoint_context(
        &self,
        device: &UsbDevice,
        index: u8,
        ring: &Ring,
        packet: u16,
        interval: u8,
    ) {
        let control = index == 1;
        let offset = self.context_size * (usize::from(index) + 1);
        let ep_type = if control { 4 } else { 7 };
        device.input.set_u32(offset, u32::from(interval) << 16);
        device.input.set_u32(
            offset + 4,
            (u32::from(packet) << 16) | (ep_type << 3) | (3 << 1),
        );
        let dequeue = ring.phys() | 1;
        device.input.set_u32(offset + 8, dequeue as u32);
        device.input.set_u32(offset + 12, (dequeue >> 32) as u32);
        device.input.set_u32(
            offset + 16,
            if control {
                8
            } else {
                (u32::from(packet) << 16) | u32::from(packet)
            },
        );
    }

    fn initialize_device(&mut self, device: &mut UsbDevice, speed: u8) -> Option<()> {
        let slot = device.slot;
        let initial_packet = match speed {
            3 => 64,
            4..=5 => 512,
            _ => 8,
        };
        unsafe {
            write_volatile(
                (phys_to_virt(self.dcbaa) as *mut u64).add(usize::from(slot)),
                device._output.phys(),
            )
        };
        device.input.set_u32(4, 3); // Slot and endpoint zero add flags.
        device
            .input
            .set_u32(self.context_size, (u32::from(speed) << 20) | (1 << 27));
        device
            .input
            .set_u32(self.context_size + 4, u32::from(device.port) << 16);
        self.make_endpoint_context(device, 1, &device.control, initial_packet, 0);
        self.command(11, slot, device.input.phys())?;

        let identity = self.control(device, [0x80, 6, 0, 1, 0, 0, 8, 0])?;
        let packet = match (speed, *identity.get(7)?) {
            (4..=5, 9) => 512,
            (1..=3, n @ (8 | 16 | 32 | 64)) => u16::from(n),
            _ => return None,
        };
        if packet != initial_packet {
            device.input.set_u32(4, 2);
            self.make_endpoint_context(device, 1, &device.control, packet, 0);
            self.command(13, slot, device.input.phys())?;
        }
        let header = self.control(device, [0x80, 6, 0, 2, 0, 0, 9, 0])?;
        let length = u16::from_le_bytes(header.get(2..4)?.try_into().ok()?);
        if !(9..=MAX_CONFIG as u16).contains(&length) {
            return None;
        }
        let [lo, hi] = length.to_le_bytes();
        let config = self.control(device, [0x80, 6, 0, 2, 0, 0, lo, hi])?;
        let mut endpoints = boot_interfaces(&config, speed)?;
        let storage = storage::MassStorage::parse(&config, speed);
        if endpoints.is_empty() && storage.is_none() {
            return None;
        }
        self.control(device, [0, 9, *config.get(5)?, 0, 0, 0, 0, 0])?;
        endpoints.sort_by_key(|spec| matches!(spec.kind, DeviceKind::Keyboard));

        let mut add_flags = 1;
        let mut last_index = 1;
        for spec in endpoints {
            let ring = Ring::new()?;
            let has_wheel = if matches!(spec.kind, DeviceKind::Tablet) {
                // Only accept this absolute-pointer report layout. Avoid
                // putting non-boot HID interfaces into keyboard mode.
                let Some(report) =
                    self.control(device, [0x81, 6, 0, 0x22, spec.interface, 0, 0, 1])
                else {
                    continue;
                };
                let axes=b"\x09\x30\x09\x31\x15\x00\x26\xff\x7f\x35\x00\x46\xff\x7f\x75\x10\x95\x02\x81\x02";
                let Some(axes_pos) = report.windows(axes.len()).position(|s| s == axes) else {
                    continue;
                };
                if !report.starts_with(b"\x05\x01\x09\x02\xa1\x01") || report.contains(&0x85) {
                    continue;
                }
                let tail = &report[axes_pos + axes.len()..];
                let tail = tail.strip_prefix(b"\x05\x01").unwrap_or(tail);
                tail.strip_prefix(b"\x09\x38\x15\x81\x25\x7f")
                    .map(|rest| rest.strip_prefix(b"\x35\x00\x45\x00").unwrap_or(rest))
                    .is_some_and(|rest| {
                        rest.starts_with(b"\x75\x08\x95\x01\x81\x06")
                            || rest.starts_with(b"\x95\x01\x75\x08\x81\x06")
                    })
            } else {
                if self
                    .control(device, [0x21, 0x0B, 0, 0, spec.interface, 0, 0, 0])
                    .is_none()
                {
                    continue;
                }
                false
            };
            self.make_endpoint_context(device, spec.index, &ring, spec.packet, spec.interval);
            add_flags |= 1u32 << spec.index;
            last_index = last_index.max(spec.index);
            device.endpoints.push(InputEndpoint {
                spec,
                ring,
                pending: 0,
                buttons: 0,
                has_wheel,
                keys: [0; 6],
                modifiers: 0,
                super_held: false,
                super_tap: false,
            });
        }
        if let Some(mass) = storage {
            let (flags, last) = mass.configure(device, self.context_size);
            if flags & add_flags != 0 {
                return None;
            }
            add_flags |= flags;
            last_index = last_index.max(last);
            // Rings must stay attached until the Disable Slot completes.
            device.storage = Some(mass);
        }
        if device.endpoints.is_empty() && device.storage.is_none() {
            return None;
        }
        device.input.set_u32(4, add_flags);
        device.input.set_u32(
            self.context_size,
            (u32::from(speed) << 20) | (u32::from(last_index) << 27),
        );
        self.command(12, slot, device.input.phys())?;
        if let Some(mass) = device.storage.as_mut() {
            if !mass.identify(self, slot) && device.endpoints.is_empty() {
                return None;
            }
        }
        for endpoint in &mut device.endpoints {
            endpoint.schedule(self.doorbells + u64::from(slot) * 4);
            let label = match endpoint.spec.kind {
                DeviceKind::Mouse => "mouse",
                DeviceKind::Tablet => "absolute tablet",
                DeviceKind::Keyboard => "keyboard",
            };
            crate::serial_println!("[USB] Boot {label} on root port {}", device.port);
        }
        Some(())
    }

    fn attach(&mut self, port: u8) {
        let address = self.op_base + OP_PORTSC_BASE + (u64::from(port) - 1) * 16;
        let mut status = unsafe { mmio_read32(address) };
        if status & 2 == 0 {
            unsafe { mmio_write32(address, (status & PORT_RW) | PORT_RESET) };
            let start = pic_pit::uptime_ms();
            for _ in 0..4_000_000 {
                status = unsafe { mmio_read32(address) };
                if status & PORT_RESET == 0 || pic_pit::uptime_ms().saturating_sub(start) > 150 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        let speed = ((status >> 10) & 15) as u8;
        if status & 3 != 3 || !matches!(speed, 1..=5) {
            return;
        }
        let Some(event) = self.command(9, 0, 0) else {
            return;
        };
        let slot = (event.control >> 24) as u8;
        if slot == 0 || slot > self.enabled_slots {
            return;
        }
        let Some(mut device) = UsbDevice::new(port, slot) else {
            self.command(10, slot, 0);
            return;
        };
        if self.initialize_device(&mut device, speed).is_some() {
            self.devices.push(device);
        } else {
            self.release(device);
        }
    }

    fn release(&mut self, device: UsbDevice) {
        let slot = device.slot;
        if self.command(10, slot, 0).is_some() {
            unsafe {
                write_volatile(
                    (phys_to_virt(self.dcbaa) as *mut u64).add(usize::from(slot)),
                    0,
                )
            };
        } else {
            self.stopped = true;
            core::mem::forget(device); // The host may still own the slot's DMA buffers.
        }
    }

    // The first scan marks a port probed before attach succeeds. Only rearm
    // unbound ports. Never reset an existing device or reuse a stopped slot.
    #[cfg(feature = "wifi-probe")]
    pub(super) fn retry_unbound(&mut self) {
        if !self.running || self.stopped {
            return;
        }
        let connected = self.scan_ports();
        for index in 0..self.port_count {
            if !self.devices.iter().any(|d| d.port == self.ports[index].port) {
                self.probed[index] = false;
            }
        }
        // Each poll attempts at most one new attachment.
        for _ in 0..connected.max(1) {
            self.poll_devices();
            if !self.running || self.stopped {
                break;
            }
        }
    }

    pub(super) fn poll_devices(&mut self) -> u8 {
        self.running = unsafe { mmio_read32(self.op_base + OP_USBSTS) } & STS_HCH == 0;
        if !self.running {
            return 0;
        }
        for _ in 0..super::EVENT_RING_SIZE {
            let Some(event) = self.pop_event() else { break };
            self.dispatch_input(event);
        }
        self.scan_ports();
        for index in (0..self.devices.len()).rev() {
            if !self.ports[usize::from(self.devices[index].port - 1)].connected {
                let device = self.devices.swap_remove(index);
                self.release(device);
            }
        }
        for index in 0..self.port_count {
            if !self.ports[index].connected {
                self.probed[index] = false;
            }
        }
        if !self.stopped {
            if let Some(index) = (0..self.port_count)
                .find(|&index| self.ports[index].connected && !self.probed[index])
            {
                self.probed[index] = true;
                self.attach(self.ports[index].port);
            }
        }
        self.devices
            .iter()
            .flat_map(|device| &device.endpoints)
            .fold(0, |buttons, endpoint| buttons | endpoint.buttons)
    }
}

fn kind(event: &Trb) -> u32 {
    (event.control >> 10) & 63
}
