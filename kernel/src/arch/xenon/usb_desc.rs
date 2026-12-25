//! USB chapter-9 setup packets and configuration descriptor parsing.
//!
//! Pure byte-slice helpers (no MMIO) so host unit tests verify them directly.

use alloc::vec::Vec;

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

    pub fn hid_set_boot_protocol(interface: u8) -> Self {
        Self::new(0x21, REQ_SET_PROTOCOL, 0, u16::from(interface), 0)
    }

    pub fn hid_set_idle(interface: u8) -> Self {
        Self::new(0x21, REQ_SET_IDLE, 0, u16::from(interface), 0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceDescriptor {
    pub vid: u16,
    pub pid: u16,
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
    pub interfaces: Vec<InterfaceInfo>,
}

pub fn parse_config_descriptor(bytes: &[u8]) -> Option<ConfigInfo> {
    if bytes.len() < 9 || bytes[0] < 9 || bytes[1] != DESC_CONFIG {
        return None;
    }
    let total = usize::from(u16::from_le_bytes([bytes[2], bytes[3]])).min(bytes.len());
    let config_value = bytes[5];
    let mut interfaces: Vec<InterfaceInfo> = Vec::new();
    // Walk all interface descriptors in declaration order so interface endpoints stay attached.
    let mut pos = 9;
    while pos + 2 <= total {
        let len = usize::from(bytes[pos]);
        if len < 2 || pos + len > total {
            break;
        }
        let kind = bytes[pos + 1];
        if kind == 4 && len >= 9 {
            interfaces.push(InterfaceInfo {
                number: bytes[pos + 2],
                alternate: bytes[pos + 3],
                class: bytes[pos + 5],
                subclass: bytes[pos + 6],
                protocol: bytes[pos + 7],
                endpoints: Vec::new(),
            });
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
    Some(ConfigInfo {
        config_value,
        interfaces,
    })
}

pub fn is_wireless_receiver(vid: u16, pid: u16) -> bool {
    vid == 0x045E && matches!(pid, 0x0291 | 0x02A9 | 0x02AA)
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
