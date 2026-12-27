//! USB chapter-9 setup packets and configuration descriptor parsing.
//!
//! Pure byte-slice helpers (no MMIO) so host unit tests verify them directly.

use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;

pub const REQ_CLEAR_FEATURE: u8 = 1;
pub const REQ_SET_ADDRESS: u8 = 5;
pub const REQ_GET_DESCRIPTOR: u8 = 6;
pub const REQ_SET_CONFIGURATION: u8 = 9;
pub const REQ_SET_IDLE: u8 = 0x0A;
pub const REQ_SET_PROTOCOL: u8 = 0x0B;

pub const DESC_DEVICE: u8 = 1;
pub const DESC_CONFIG: u8 = 2;

pub const HID_CLASS: u8 = 3;
pub const HID_SUBCLASS_BOOT: u8 = 1;
pub const HID_PROTOCOL_KEYBOARD: u8 = 1;
pub const HID_PROTOCOL_MOUSE: u8 = 2;
pub const ENDPOINT_ATTR_INTERRUPT: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupPacket {
    pub bytes: [u8; 8],
}

impl SetupPacket {
    pub const fn new(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> Self {
        let v = value.to_le_bytes();
        let i = index.to_le_bytes();
        let l = length.to_le_bytes();
        Self {
            bytes: [request_type, request, v[0], v[1], i[0], i[1], l[0], l[1]],
        }
    }

    pub fn get_descriptor(descriptor_type: u8, index: u8, length: u16) -> Self {
        Self::new(
            0x80,
            REQ_GET_DESCRIPTOR,
            u16::from(descriptor_type) << 8 | u16::from(index),
            0,
            length,
        )
    }

    pub fn set_address(address: u8) -> Self {
        Self::new(0x00, REQ_SET_ADDRESS, u16::from(address), 0, 0)
    }

    pub fn set_configuration(value: u8) -> Self {
        Self::new(0x00, REQ_SET_CONFIGURATION, u16::from(value), 0, 0)
    }

    pub fn hid_report_descriptor(interface: u8, length: u16) -> Self {
        Self::new(0x81, REQ_GET_DESCRIPTOR, 0x2200, u16::from(interface), length)
    }

    pub fn hid_set_protocol(interface: u8, report: bool) -> Self {
        Self::new(0x21, REQ_SET_PROTOCOL, u16::from(report), u16::from(interface), 0)
    }

    pub fn hid_set_idle(interface: u8) -> Self {
        Self::new(0x21, REQ_SET_IDLE, 0, u16::from(interface), 0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceDescriptor {
    pub vid: u16,
    pub pid: u16,
    pub revision: u16,
    pub device_class: u8,
    pub max_packet0: u16,
}

pub fn parse_device_descriptor(bytes: &[u8]) -> Option<DeviceDescriptor> {
    if bytes.len() < 18 || bytes[0] < 18 || bytes[1] != DESC_DEVICE {
        return None;
    }
    let vid = u16::from_le_bytes([bytes[8], bytes[9]]);
    let pid = u16::from_le_bytes([bytes[10], bytes[11]]);
    Some(DeviceDescriptor {
        vid,
        pid,
        revision: u16::from_le_bytes([bytes[12], bytes[13]]),
        device_class: bytes[4],
        max_packet0: u16::from(bytes[7]).max(8),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndpointInfo {
    pub address: u8,
    pub attributes: u8,
    pub max_packet: u16,
    pub interval: u8,
}

impl EndpointInfo {
    pub fn is_in(self) -> bool {
        self.address & 0x80 != 0
    }

    pub fn number(self) -> u8 {
        self.address & 0x0F
    }

    pub fn is_interrupt(self) -> bool {
        self.attributes & 0x03 == ENDPOINT_ATTR_INTERRUPT
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceInfo {
    pub number: u8,
    pub alternate: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub hid_report_len: u16,
    pub endpoints: Vec<EndpointInfo>,
}

impl InterfaceInfo {
    pub fn interrupt_in(&self) -> Option<EndpointInfo> {
        self.endpoints
            .iter()
            .copied()
            .find(|ep| ep.is_interrupt() && ep.is_in())
    }

    pub fn interrupt_out(&self) -> Option<EndpointInfo> {
        self.endpoints
            .iter()
            .copied()
            .find(|ep| ep.is_interrupt() && !ep.is_in())
    }

    pub fn is_boot_keyboard(&self) -> bool {
        self.class == HID_CLASS
            && self.subclass == HID_SUBCLASS_BOOT
            && self.protocol == HID_PROTOCOL_KEYBOARD
            && self.alternate == 0
    }

    pub fn is_boot_mouse(&self) -> bool {
        self.class == HID_CLASS
            && self.subclass == HID_SUBCLASS_BOOT
            && self.protocol == HID_PROTOCOL_MOUSE
            && self.alternate == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigInfo {
    pub config_value: u8,
    pub interface_count: u8,
    pub interfaces: Vec<InterfaceInfo>,
}

/// Endpoint zero changes address once SET_ADDRESS's status stage completes.
/// Keep the sequence independent of OHCI so it can run against a strict USB device.
pub fn enumerate(
    address: u8,
    mut transfer: impl FnMut(u8, u16, SetupPacket, &mut [u8]) -> Option<usize>,
    mut delay_ms: impl FnMut(u64),
) -> Option<(DeviceDescriptor, ConfigInfo)> {
    let dev = identify(address, false, &mut transfer, &mut delay_ms)?;
    let cfg = configuration(address, dev.max_packet0, &mut transfer)?;
    transfer(address, dev.max_packet0, SetupPacket::set_configuration(cfg.config_value), &mut [])?;
    delay_ms(10);
    Some((dev, cfg))
}

// Keep identification separate from binding. A driver can report the device
// even if the configuration is too large, without enabling an unknown device.
pub fn identify(
    address: u8,
    high_speed: bool,
    mut transfer: impl FnMut(u8, u16, SetupPacket, &mut [u8]) -> Option<usize>,
    mut delay_ms: impl FnMut(u64),
) -> Option<DeviceDescriptor> {
    if !(1..=127).contains(&address) {
        return None;
    }
    let mut dev = [0; 18];
    let initial = if high_speed { 64 } else { 8 };
    let get = |size| SetupPacket::get_descriptor(DESC_DEVICE, 0, size);
    if transfer(0, initial, get(8), &mut dev[..8])? != 8
        || dev[..2] != [18, DESC_DEVICE]
        || !matches!(dev[7], 8 | 16 | 32 | 64)
        || (high_speed && dev[7] != 64)
    {
        return None;
    }
    let mps = u16::from(dev[7]);
    transfer(0, mps, SetupPacket::set_address(address), &mut [])?;
    delay_ms(10);
    let n = transfer(address, mps, get(18), &mut dev)?;
    let desc = parse_device_descriptor(dev.get(..n)?)?;
    (desc.max_packet0 == mps).then_some(desc)
}

pub fn configuration(
    address: u8,
    mps: u16,
    mut transfer: impl FnMut(u8, u16, SetupPacket, &mut [u8]) -> Option<usize>,
) -> Option<ConfigInfo> {
    let mut config = [0; 512];
    let get = |size| SetupPacket::get_descriptor(DESC_CONFIG, 0, size);
    if transfer(address, mps, get(9), &mut config[..9])? != 9
        || config[..2] != [9, DESC_CONFIG]
    {
        return None;
    }
    let total = u16::from_le_bytes([config[2], config[3]]);
    if total < 9 {
        return None;
    }
    let bytes = config.get_mut(..usize::from(total))?;
    if transfer(address, mps, get(total), bytes)? != bytes.len()
        || bytes[2..4] != total.to_le_bytes()
    {
        return None;
    }
    parse_config_descriptor(bytes)
}

impl DeviceDescriptor {
    // The Slim's internal module, the external N adapter and the pad
    // receiver are all USB devices. A vendor-specific class alone says nothing.
    pub fn role(self) -> &'static str {
        match (self.vid, self.pid) {
            (0x045e, 0x0765) => "Wi-Fi internal Marvell 88W8786U",
            (0x045e, 0x02a8) => "Wi-Fi external Xbox 360 Wireless N",
            (v, p) if is_wireless_receiver(v, p) => "controller receiver",
            _ => "",
        }
    }

    pub fn label(self) -> String {
        let mut line = format!(
            "{:04x}:{:04x} rev={:04x} class={:02x}",
            self.vid, self.pid, self.revision, self.device_class
        );
        if !self.role().is_empty() {
            line.push(' ');
            line.push_str(self.role());
        }
        line
    }
}

impl ConfigInfo {
    pub fn describe(&self, lines: &mut Vec<String>) {
        for iface in &self.interfaces {
            let mut line = format!(
                "  cfg{} if{}.{} {:02x}/{:02x}/{:02x}",
                self.config_value, iface.number, iface.alternate,
                iface.class, iface.subclass, iface.protocol
            );
            for ep in &iface.endpoints {
                let kind = ["ctrl", "iso", "bulk", "int"][(ep.attributes & 3) as usize];
                if line.len() > 80 {
                    lines.push(line);
                    line = String::from("   ");
                }
                let _ = write!(line, " {:02x}:{}:{}", ep.address, kind, ep.max_packet);
            }
            lines.push(line);
        }
    }
}

pub fn parse_config_descriptor(bytes: &[u8]) -> Option<ConfigInfo> {
    if bytes.len() < 9 || bytes[0] < 9 || bytes[1] != DESC_CONFIG {
        return None;
    }
    let total = usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
    if total < 9 || total > bytes.len() {
        return None;
    }
    let config_value = bytes[5];
    let mut interfaces: Vec<InterfaceInfo> = Vec::new();
    // Walk all interface descriptors in declaration order so interface endpoints stay attached.
    let mut pos = 9;
    while pos + 2 <= total {
        let len = usize::from(bytes[pos]);
        if len < 2 || pos + len > total {
            return None;
        }
        let kind = bytes[pos + 1];
        if kind == 4 && len >= 9 {
            interfaces.push(InterfaceInfo {
                number: bytes[pos + 2],
                alternate: bytes[pos + 3],
                class: bytes[pos + 5],
                subclass: bytes[pos + 6],
                protocol: bytes[pos + 7],
                hid_report_len: 0,
                endpoints: Vec::new(),
            });
        } else if kind == 0x21 && len >= 9 && bytes[pos + 5] > 0 && bytes[pos + 6] == 0x22 {
            if let Some(iface) = interfaces.last_mut().filter(|i| i.class == HID_CLASS) {
                iface.hid_report_len = u16::from_le_bytes([bytes[pos + 7], bytes[pos + 8]]);
            }
        } else if kind == 5 && len >= 7 {
            if let Some(last) = interfaces.last_mut() {
                let ep = EndpointInfo {
                    address: bytes[pos + 2],
                    attributes: bytes[pos + 3],
                    max_packet: u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]) & 0x07FF,
                    interval: bytes[pos + 6],
                };
                if ep.max_packet > 0 {
                    last.endpoints.push(ep);
                }
            }
        }
        pos += len;
    }
    if pos != total {
        return None;
    }
    Some(ConfigInfo {
        config_value,
        interface_count: bytes[4],
        interfaces,
    })
}

pub fn is_wireless_receiver(vid: u16, pid: u16) -> bool {
    vid == 0x045E && matches!(pid, 0x0291 | 0x02A9 | 0x02AA | 0x0719)
}

/// The four receiver slots interleave gamepad and headset interfaces.
pub fn receiver_slots(cfg: &ConfigInfo) -> impl Iterator<Item = (EndpointInfo, EndpointInfo)> + '_ {
    cfg.interfaces.iter().filter_map(|iface| {
        if iface.alternate != 0 || iface.number >= 8 || iface.number % 2 != 0 {
            return None;
        }
        let input = iface.interrupt_in()?;
        let output = iface.interrupt_out()?;
        if input.number() == 0 || input.number() != output.number()
            || !(18..=64).contains(&input.max_packet) || !(12..=64).contains(&output.max_packet)
        {
            return None;
        }
        Some((input, output))
    }).take(4)
}

pub fn is_wired_pad(vid: u16, pid: u16, interfaces: &[InterfaceInfo]) -> bool {
    if (vid == 0x045E && pid == 0x028E) || (vid == 0x1BAD && pid == 0xF900) {
        return true;
    }
    // Play & Charge cable alone is not a controller.
    if vid == 0x045E && pid == 0x028F {
        return false;
    }
    interfaces.iter().any(|iface| iface.subclass == 0x5D)
}
