//! Latitude 5450 ClickPad on Intel Serial IO I2C3.
use core::hint::spin_loop;
use core::ptr::{read_volatile, write_volatile};

use limine::response::MemoryMapResponse;
use spin::Mutex;

use crate::{arch::pic_pit, mm::paging};

use super::{
    acpi::{physical, u32_at, Tables},
    battery::matches_profile,
    pci::PciDevice,
    ps2,
};

const I2C_ENABLE: u64 = 0x6c;
const I2C_ENABLE_STATUS: u64 = 0x9c;
const I2C_DATA: u64 = 0x10;
const I2C_RAW_INTR: u64 = 0x34;
const I2C_CLEAR_INTR: u64 = 0x40;
const I2C_STATUS: u64 = 0x70;
const STOP: u32 = 1 << 9;
const RESTART: u32 = 1 << 10;
const READ: u32 = 1 << 8;

static PAD: Mutex<Option<Touchpad>> = Mutex::new(None);

pub fn init(
    tables: &Tables,
    memory: &MemoryMapResponse,
    pci: &[PciDevice],
) -> Option<&'static str> {
    let dsdt = tables.dsdt.filter(|dsdt| matches_profile(dsdt))?;
    let device = pci
        .iter()
        .find(|p| (p.slot, p.func, p.vendor_id, p.device_id) == (0x15, 3, 0x8086, 0x7e7b))?;
    match Touchpad::open(dsdt, memory, device) {
        Ok(pad) => {
            *PAD.lock() = Some(pad);
            Some("i2c-hid: clickpad initialized")
        }
        Err(error) => Some(error),
    }
}

pub fn ready() -> bool {
    PAD.lock().is_some()
}

pub fn poll() {
    let mut slot = PAD.lock();
    let Some(pad) = slot.as_mut() else { return };
    for _ in 0..4 {
        if read32(pad.interrupt_pad) & 2 != 0 {
            break;
        }
        let mut input = [0u8; 64];
        if pad
            .bus
            .transfer(&[], &mut input[..pad.input_bytes])
            .is_none()
        {
            pad.failures += 1;
            if pad.failures == 4 {
                *slot = None;
                ps2::touchpad_motion(0, 0, 0);
                crate::serial_println!("i2c-hid: clickpad stopped responding");
            }
            break;
        }
        pad.failures = 0;
        pad.report(&input[..pad.input_bytes]);
    }
}

struct Touchpad {
    bus: Bus,
    interrupt_pad: u64,
    input_bytes: usize,
    contact: Option<(u8, i32, i32)>,
    remainder: (i32, i32),
    failures: u8,
}

impl Touchpad {
    fn open(
        dsdt: &[u8],
        memory: &MemoryMapResponse,
        pci: &PciDevice,
    ) -> Result<Self, &'static str> {
        const GNVS: &[u8] = b"\x5b\x80GNVS\x00\x0c";
        let offset = dsdt
            .windows(GNVS.len())
            .position(|part| part == GNVS)
            .ok_or("i2c-hid: GNVS region missing")?
            + GNVS.len();
        let address = u32_at(dsdt, offset).ok_or("i2c-hid: GNVS address missing")?;
        // TPD0's _CRS and _DSM read these fields from this BIOS's GNVS layout.
        let fields = physical(memory, u64::from(address) + 0x40c, 6, false)
            .ok_or("i2c-hid: GNVS region unavailable")?;
        let mut config = [0u8; 6];
        for (byte, field) in config.iter_mut().zip(fields) {
            *byte = unsafe { read_volatile(field) };
        }
        let [present, gpio_mode, address, desc_lo, desc_hi, speed] = config;
        if present == 0 || gpio_mode != 0 || !(0x08..=0x77).contains(&address) {
            return Err("i2c-hid: unsupported clickpad resources");
        }

        // INTC1083 community 5, GPP_D3 (pad 28 within the community).
        let community = paging::map_mmio(0xe0d5_0000, 0x1_0000);
        let pad_base = u64::from(read32(community + 0x0c));
        if !(0x100..=0xf000).contains(&pad_base) || pad_base & 3 != 0 {
            return Err("i2c-hid: GPIO community unavailable");
        }
        let interrupt_pad = community + pad_base + 28 * 16;
        let pad_config = read32(interrupt_pad);
        if pad_config == u32::MAX || pad_config & ((0x7 << 10) | (1 << 9)) != 0 {
            return Err("i2c-hid: GPIO not configured as a clickpad input");
        }
        let bus = Bus::open(pci, address, speed != 0).ok_or("i2c-hid: I2C3 unavailable")?;
        let mut desc = [0u8; 30];
        bus.transfer(&[desc_lo, desc_hi], &mut desc)
            .ok_or("i2c-hid: clickpad descriptor read timed out")?;
        let word = |offset| le16(&desc[offset..]);
        if word(0) != 30 || word(2) != 0x100 || word(20) != 0x0488 || word(22) != 0x104b {
            return Err("i2c-hid: clickpad descriptor did not match");
        }
        let input_bytes = usize::from(word(10));
        if !(22..=64).contains(&input_bytes) {
            return Err("i2c-hid: unsupported input length");
        }
        let [command_lo, command_hi] = word(16).to_le_bytes();
        bus.transfer(&[command_lo, command_hi, 0, 8], &mut [])
            .ok_or("i2c-hid: clickpad wake failed")?;
        let start = pic_pit::uptime_ms();
        while pic_pit::uptime_ms().saturating_sub(start) < 60 {
            unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
        }

        // Report 4 selects Precision Touchpad mode. Report 6 remains usable on
        // firmware that only accepts its mouse compatibility mode.
        let [data_lo, data_hi] = word(18).to_le_bytes();
        bus.transfer(
            &[
                command_lo, command_hi, 0x34, 3, data_lo, data_hi, 4, 0, 4, 3,
            ],
            &mut [],
        );
        Ok(Self {
            bus,
            interrupt_pad,
            input_bytes,
            contact: None,
            remainder: (0, 0),
            failures: 0,
        })
    }

    fn report(&mut self, input: &[u8]) {
        let length = usize::from(le16(input));
        let Some(report) = input.get(2..length) else {
            return;
        };
        match report {
            [6, buttons, dx, dy, ..] => {
                self.contact = None;
                self.remainder = (0, 0);
                ps2::touchpad_motion(i32::from(*dx as i8), i32::from(*dy as i8), buttons & 7);
            }
            [1, data @ ..] if data.len() >= 19 => {
                let old = self.contact;
                let read = |contact: &[u8]| {
                    (contact[0] & 3 == 3).then(|| {
                        (
                            (contact[0] >> 2) & 7,
                            i32::from(le16(&contact[1..])),
                            i32::from(le16(&contact[3..])),
                        )
                    })
                };
                let mut active = data[..15].chunks_exact(5).filter_map(read);
                self.contact = old
                    .and_then(|old| active.clone().find(|new| new.0 == old.0))
                    .or_else(|| active.next());
                let (dx, dy) = match old.zip(self.contact) {
                    Some((old, new)) if old.0 == new.0 && data[17] != 0 => {
                        let x = new.1 - old.1 + self.remainder.0;
                        let y = new.2 - old.2 + self.remainder.1;
                        self.remainder = (x % 2, y % 2);
                        (x / 2, y / 2)
                    }
                    _ => {
                        self.remainder = (0, 0);
                        (0, 0)
                    }
                };
                if data[17] == 0 {
                    self.contact = None;
                }
                ps2::touchpad_motion(dx, dy, data[18] & 1);
            }
            _ => {}
        }
    }
}

struct Bus(u64);

impl Bus {
    fn open(pci: &PciDevice, address: u8, fast: bool) -> Option<Self> {
        let bar = pci.read_bar(0);
        if bar.is_io || bar.base == 0 || bar.base & 0xfff != 0 {
            return None;
        }
        let pmcsr = pci.read32(0x84);
        if pci.read32(0x80) as u8 == 1 && pmcsr & 3 != 0 {
            pci.write32(0x84, pmcsr & 0x7ffc);
            let start = pic_pit::uptime_ms();
            while pic_pit::uptime_ms().saturating_sub(start) < 10 {
                unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
            }
        }
        pci.write32(0x04, (pci.read32(0x04) & 0xffff) | 2);
        let bus = Self(paging::map_mmio(bar.base, 4096));
        let reset = bus.read(0x204);
        if reset == u32::MAX {
            return None;
        }
        bus.write(0x204, reset | 3);
        bus.write(0x240, bar.base as u32);
        bus.write(0x244, (bar.base >> 32) as u32);
        if bus.read(0xfc) != 0x4457_0140 {
            return None;
        }
        bus.write(I2C_ENABLE, 0);
        wait(|| bus.read(I2C_ENABLE_STATUS) & 1 == 0)?;
        bus.write(0x30, 0); // No controller IRQs. The desktop polls the GPIO level.
        bus.write(0x88, 0); // No DMA.
                            // 133 MHz LPSS clock, with conservative high/low counts for 100/400 kHz.
        bus.write(0x14, 560);
        bus.write(0x18, 680);
        bus.write(0x1c, 120);
        bus.write(0x20, 210);
        bus.write(0x7c, 40);
        bus.write(
            0x00,
            1 | ((if fast { 2 } else { 1 }) << 1) | (1 << 5) | (1 << 6),
        );
        bus.write(0x04, u32::from(address));
        bus.write(I2C_ENABLE, 1);
        wait(|| bus.read(I2C_ENABLE_STATUS) & 1 != 0)?;
        Some(bus)
    }

    fn read(&self, reg: u64) -> u32 {
        read32(self.0 + reg)
    }

    fn write(&self, reg: u64, value: u32) {
        unsafe { write_volatile((self.0 + reg) as *mut u32, value) };
    }

    fn transfer(&self, write: &[u8], read: &mut [u8]) -> Option<()> {
        const ABORT: u32 = 1 << 6;
        const STOPPED: u32 = 1 << 9;
        self.read(I2C_CLEAR_INTR);
        let total = write.len() + read.len();
        let ok = (|| {
            for index in 0..total {
                let reading = index >= write.len();
                wait(|| self.read(I2C_STATUS) & 2 != 0 || self.read(I2C_RAW_INTR) & ABORT != 0)?;
                if self.read(I2C_RAW_INTR) & ABORT != 0 {
                    return None;
                }
                let data = if reading {
                    READ
                } else {
                    u32::from(write[index])
                };
                let restart = if index != 0 && index == write.len() {
                    RESTART
                } else {
                    0
                };
                let stop = if index + 1 == total { STOP } else { 0 };
                self.write(I2C_DATA, data | restart | stop);
                if reading {
                    wait(|| {
                        self.read(I2C_STATUS) & 8 != 0 || self.read(I2C_RAW_INTR) & ABORT != 0
                    })?;
                    if self.read(I2C_RAW_INTR) & ABORT != 0 {
                        return None;
                    }
                    read[index - write.len()] = self.read(I2C_DATA) as u8;
                }
            }
            wait(|| self.read(I2C_RAW_INTR) & (ABORT | STOPPED) != 0)?;
            (self.read(I2C_RAW_INTR) & ABORT == 0).then_some(())
        })();
        if ok.is_none() {
            self.write(I2C_ENABLE, 0);
            wait(|| self.read(I2C_ENABLE_STATUS) & 1 == 0);
            self.write(I2C_ENABLE, 1);
        }
        self.read(I2C_CLEAR_INTR);
        ok
    }
}

fn wait(ready: impl Fn() -> bool) -> Option<()> {
    for _ in 0..20_000 {
        if ready() {
            return Some(());
        }
        spin_loop();
    }
    None
}

fn read32(addr: u64) -> u32 {
    unsafe { read_volatile(addr as *const u32) }
}

fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}
