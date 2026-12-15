//! USB mass storage, SCSI transparent command set over Bulk-Only Transport.
//! The controller lock serializes the three phases of each BOT transaction,
//! while unrelated keyboard and pointer completions are still dispatched.
use super::*;
use crate::drivers::{block::Request, xhci::STATE};
use core::sync::atomic::AtomicU64;

static NEXT_VOLUME: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub(in crate::drivers) struct Volume {
    id: u64,
    #[cfg(feature = "wifi-probe")]
    pub(in crate::drivers) removable: Option<bool>,
    #[cfg(feature = "wifi-probe")]
    pub(in crate::drivers) block_size: u32,
    pub(in crate::drivers) sectors: u64,
}

pub(in crate::drivers) fn volumes() -> Vec<Volume> {
    STATE
        .lock()
        .iter()
        .flat_map(|c| &c.devices)
        .filter_map(|d| d.storage.as_ref()?.volume)
        .collect()
}

impl Volume {
    pub(in crate::drivers) fn io(&self, lba: u64, req: Request<'_>) -> bool {
        let mut controllers = STATE.lock();
        for controller in &mut *controllers {
            if !controller.running {
                continue;
            }
            // Never retarget a handle when a different drive reuses a slot.
            let Some(i) = controller.devices.iter().position(|d| {
                d.storage
                    .as_ref()
                    .and_then(|s| s.volume)
                    .is_some_and(|v| v.id == self.id)
            }) else {
                continue;
            };
            let device = &mut controller.devices[i];
            let slot = device.slot;
            let address = controller.op_base + OP_PORTSC_BASE + (u64::from(device.port) - 1) * 16;
            if unsafe { mmio_read32(address) } & 3 != 3 {
                return false;
            }
            let mut mass = device.storage.take().unwrap();
            let ok = mass.io(controller, slot, lba, req);
            controller.devices[i].storage = Some(mass);
            return ok;
        }
        false
    }
}

struct Pipe {
    index: u8,
    packet: u16,
    ring: Ring,
}
impl Pipe {
    fn setup(&self, device: &UsbDevice, context_size: usize) {
        let offset = context_size * (usize::from(self.index) + 1);
        let ty = if self.index & 1 != 0 { 6 } else { 2 }; // Bulk IN / OUT
        device.input.set_u32(
            offset + 4,
            (u32::from(self.packet) << 16) | (ty << 3) | (3 << 1),
        );
        device
            .input
            .set_u32(offset + 8, self.ring.phys() as u32 | 1);
        device
            .input
            .set_u32(offset + 12, (self.ring.phys() >> 32) as u32);
        device.input.set_u32(offset + 16, 512);
    }
    fn transfer(
        &mut self,
        controller: &mut XhciState,
        slot: u8,
        buffer: u64,
        len: usize,
    ) -> Option<usize> {
        let trb = self
            .ring
            .enqueue(buffer, len as u32, (1 << 10) | (1 << 5) | (1 << 2));
        controller.ring_doorbell(slot, u32::from(self.index));
        let event = controller.wait_for_event(|e| {
            kind(e) == 32
                && (e.control >> 24) as u8 == slot
                && ((e.control >> 16) & 31) as u8 == self.index
                && e.param == trb
        })?;
        if !matches!(event.status >> 24, 1 | 13) {
            return None;
        }
        len.checked_sub((event.status & 0xffffff) as usize)
    }
}

pub(super) struct MassStorage {
    input: Pipe,
    output: Pipe,
    data: DmaPage,
    tag: u32,
    volume: Option<Volume>,
}

impl MassStorage {
    pub(super) fn parse(config: &[u8], speed: u8) -> Option<Self> {
        let mut descriptors = config;
        let mut active = false;
        let mut pipes = [None, None];
        while !descriptors.is_empty() {
            let n = usize::from(descriptors[0]);
            if n < 2 || n > descriptors.len() {
                return None;
            }
            let (d, tail) = descriptors.split_at(n);
            descriptors = tail;
            match d[1] {
                4 => {
                    if active {
                        break;
                    }
                    active = matches!(d.get(3..8), Some([0, 2, 8, 6, 0x50]));
                }
                5 if active && n >= 7 && d[3] & 3 == 2 => {
                    let ep = d[2] & 15;
                    let dir = d[2] >> 7;
                    let packet = u16::from_le_bytes([d[4], d[5]]);
                    if ep == 0
                        || d[2] & 0x70 != 0
                        || !matches!(
                            (speed, packet),
                            (1, 8 | 16 | 32 | 64) | (3, 512) | (4 | 5, 1024)
                        )
                    {
                        return None;
                    }
                    pipes[dir as usize] = Some(Pipe {
                        index: ep * 2 + dir,
                        packet,
                        ring: Ring::new()?,
                    });
                }
                _ => {}
            }
        }
        let [output, input] = pipes;
        Some(Self {
            input: input?,
            output: output?,
            data: DmaPage::new()?,
            tag: 0,
            volume: None,
        })
    }
    pub(super) fn configure(&self, device: &UsbDevice, size: usize) -> (u32, u8) {
        let (a, b) = (self.input.index, self.output.index);
        self.input.setup(device, size);
        self.output.setup(device, size);
        ((1 << a) | (1 << b), a.max(b))
    }
    // A protocol/transport failure invalidates this device. A valid failed
    // CSW permits REQUEST SENSE and a bounded retry during discovery.
    fn command(
        &mut self,
        c: &mut XhciState,
        slot: u8,
        cdb: &[u8],
        len: usize,
        input: bool,
    ) -> Option<bool> {
        self.tag = self.tag.wrapping_add(1);
        let mut cbw = [0u8; 31];
        cbw[..4].copy_from_slice(b"USBC");
        cbw[4..8].copy_from_slice(&self.tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(len as u32).to_le_bytes());
        cbw[12] = if input { 0x80 } else { 0 };
        cbw[14] = cdb.len() as u8;
        cbw[15..15 + cdb.len()].copy_from_slice(cdb);
        let command = self.output.ring.buffer();
        unsafe { phys_to_virt(command).copy_from_nonoverlapping(cbw.as_ptr(), cbw.len()) };
        if self.output.transfer(c, slot, command, 31)? != 31 {
            return None;
        }
        let actual = if len == 0 {
            0
        } else {
            let pipe = if input {
                &mut self.input
            } else {
                &mut self.output
            };
            pipe.transfer(c, slot, self.data.phys(), len)?
        };
        let status = self.input.ring.buffer();
        if self.input.transfer(c, slot, status, 13)? != 13 {
            return None;
        }
        let mut csw = [0; 13];
        unsafe {
            csw.as_mut_ptr()
                .copy_from_nonoverlapping(phys_to_virt(status), 13)
        };
        if &csw[..4] != b"USBS" || csw[4..8] != cbw[4..8] || csw[12] > 1 {
            return None;
        }
        Some(csw[12] == 0 && csw[8..12] == [0; 4] && actual == len)
    }
    pub(super) fn identify(&mut self, c: &mut XhciState, slot: u8) -> bool {
        for _ in 0..3 {
            match self.command(c, slot, &[0; 6], 0, false) {
                Some(true) => break,
                Some(false) => {
                    if self
                        .command(c, slot, &[3, 0, 0, 0, 18, 0], 18, true)
                        .is_none()
                    {
                        return false;
                    }
                }
                None => return false,
            }
        }
        if self.command(c, slot, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8, true) != Some(true) {
            return false;
        }
        let mut cap = [0u8; 8];
        unsafe {
            cap.as_mut_ptr()
                .copy_from_nonoverlapping(phys_to_virt(self.data.phys()), 8)
        };
        let last = u32::from_be_bytes(cap[..4].try_into().unwrap());
        let (last, block_size) = if last == u32::MAX {
            // READ CAPACITY(10) returns all ones when a 32-bit LBA is
            // insufficient. Ask for the full 64-bit address in that case.
            let mut command = [0; 16];
            command[..2].copy_from_slice(&[0x9e, 0x10]);
            command[13] = 32;
            if self.command(c, slot, &command, 32, true) != Some(true) {
                return false;
            }
            let mut cap16 = [0; 12];
            unsafe {
                cap16
                    .as_mut_ptr()
                    .copy_from_nonoverlapping(phys_to_virt(self.data.phys()), 12)
            };
            (
                u64::from_be_bytes(cap16[..8].try_into().unwrap()),
                u32::from_be_bytes(cap16[8..].try_into().unwrap()),
            )
        } else {
            (
                u64::from(last),
                u32::from_be_bytes(cap[4..].try_into().unwrap()),
            )
        };
        if last == u64::MAX || block_size != 512 {
            return false;
        }
        let sectors = last + 1;
        // Only the lab exporter needs the SCSI INQUIRY removable-media bit.
        #[cfg(feature = "wifi-probe")]
        let removable = (crate::wifi_lab()
            && self.command(c, slot, &[0x12, 0, 0, 0, 36, 0], 36, true) == Some(true))
        .then(|| unsafe {
            core::ptr::read_volatile(phys_to_virt(self.data.phys()).add(1)) & 0x80 != 0
        });
        self.volume = Some(Volume {
            #[cfg(feature = "wifi-probe")]
            removable,
            #[cfg(feature = "wifi-probe")]
            block_size,
            id: NEXT_VOLUME.fetch_add(1, Ordering::Relaxed),
            sectors,
        });
        crate::serial_println!("[USB] Mass storage on slot {} sectors={}", slot, sectors);
        true
    }
    fn io(&mut self, c: &mut XhciState, slot: u8, lba: u64, req: Request<'_>) -> bool {
        let mut command = [0; 16];
        let (opcode, len) = match &req {
            Request::Read(b) => (0x28, b.len()),
            Request::Write(b) => (0x2a, b.len()),
            Request::Flush => (0x35, 0),
        };
        if len > 4096 || len % 512 != 0 {
            return false;
        }
        let sectors = (len / 512) as u32;
        let cdb = if lba + u64::from(sectors) > (1u64 << 32) {
            command[0] = if opcode == 0x28 { 0x88 } else { 0x8a };
            command[2..10].copy_from_slice(&lba.to_be_bytes());
            command[10..14].copy_from_slice(&sectors.to_be_bytes());
            &command[..]
        } else {
            command[0] = opcode;
            command[2..6].copy_from_slice(&(lba as u32).to_be_bytes());
            command[7..9].copy_from_slice(&(sectors as u16).to_be_bytes());
            &command[..10]
        };
        let data = phys_to_virt(self.data.phys());
        if let Request::Write(bytes) = &req {
            unsafe { data.copy_from_nonoverlapping(bytes.as_ptr(), len) }
        }
        if self.command(c, slot, cdb, len, opcode == 0x28) != Some(true) {
            return false;
        }
        if let Request::Read(bytes) = req {
            unsafe { bytes.as_mut_ptr().copy_from_nonoverlapping(data, len) }
        }
        true
    }
}
