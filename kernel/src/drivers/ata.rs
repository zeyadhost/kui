//! Polled ATA PIO for the dedicated widget disk on QEMU's primary IDE channel.

use crate::arch::{
    pic_pit,
    port::{inb, inw, outb, outw},
};
use crate::drivers::pci::PciDevice;

pub const SECTOR_SIZE: usize = 512;
const DATA: u16 = 0x1f0;
const SECTOR_COUNT: u16 = 0x1f2;
const LBA_LOW: u16 = 0x1f3;
const LBA_MID: u16 = 0x1f4;
const LBA_HIGH: u16 = 0x1f5;
const DEVICE: u16 = 0x1f6;
const STATUS_COMMAND: u16 = 0x1f7;
const ALT_STATUS_CONTROL: u16 = 0x3f6;

const IDENTIFY: u8 = 0xec;
const READ_SECTORS: u8 = 0x20;
const WRITE_SECTORS: u8 = 0x30;
const FLUSH_CACHE: u8 = 0xe7;
const SECONDARY_DEVICE: u8 = 0x10;
const BUSY: u8 = 0x80;
const DATA_READY: u8 = 0x08;
const DEVICE_ERROR: u8 = 0x21;

pub struct WidgetDisk {
    sectors: u32,
}

impl WidgetDisk {
    pub fn probe(pci: &[PciDevice]) -> Option<Self> {
        #[cfg(feature = "wifi-probe")]
        if crate::wifi_lab() {
            return None;
        }
        let compatible = pci.iter().any(|device| {
            device.class_code == 1
                && device.subclass == 1
                && device.prog_if & 1 == 0
                && device.read32(0x04) & 1 != 0
        });
        if !compatible {
            return None;
        }

        unsafe {
            outb(DEVICE, 0xa0 | SECONDARY_DEVICE);
            settle();
            outb(ALT_STATUS_CONTROL, 0x02); // Poll instead of using IRQ14.
            outb(SECTOR_COUNT, 0);
            outb(LBA_LOW, 0);
            outb(LBA_MID, 0);
            outb(LBA_HIGH, 0);
            outb(STATUS_COMMAND, IDENTIFY);
        }
        settle();
        wait(true, true).ok()?;

        let mut words = [0u16; SECTOR_SIZE / 2];
        for word in &mut words {
            *word = unsafe { inw(DATA) };
        }
        settle();
        wait(false, true).ok()?;

        let mut serial = [0u8; 20];
        for (bytes, word) in serial.chunks_exact_mut(2).zip(&words[10..20]) {
            bytes.copy_from_slice(&word.to_be_bytes());
        }
        if core::str::from_utf8(&serial).ok()?.trim() != "kui-widget-state"
            || words[49] & (1 << 9) == 0
        {
            return None;
        }
        let sectors = u32::from(words[60]) | (u32::from(words[61]) << 16);
        Some(Self { sectors })
    }

    pub fn sectors(&self) -> u32 {
        self.sectors
    }

    pub fn read(&mut self, lba: u32, sector: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str> {
        self.transfer(lba, READ_SECTORS)?;
        for bytes in sector.chunks_exact_mut(2) {
            bytes.copy_from_slice(&unsafe { inw(DATA) }.to_le_bytes());
        }
        settle();
        wait(false, true)
    }

    pub fn write(&mut self, lba: u32, sector: &[u8; SECTOR_SIZE]) -> Result<(), &'static str> {
        self.transfer(lba, WRITE_SECTORS)?;
        for bytes in sector.chunks_exact(2) {
            unsafe { outw(DATA, u16::from_le_bytes([bytes[0], bytes[1]])) };
        }
        settle();
        wait(false, true)
    }

    pub fn flush(&mut self) -> Result<(), &'static str> {
        wait(false, true)?;
        unsafe { outb(STATUS_COMMAND, FLUSH_CACHE) };
        settle();
        wait(false, true)
    }

    fn transfer(&mut self, lba: u32, command: u8) -> Result<(), &'static str> {
        if lba >= self.sectors || lba >= (1 << 28) {
            return Err("ATA sector out of range");
        }
        unsafe { outb(DEVICE, 0xe0 | SECONDARY_DEVICE | (lba >> 24) as u8) };
        settle();
        wait(false, false)?;
        unsafe {
            outb(SECTOR_COUNT, 1);
            outb(LBA_LOW, lba as u8);
            outb(LBA_MID, (lba >> 8) as u8);
            outb(LBA_HIGH, (lba >> 16) as u8);
            outb(STATUS_COMMAND, command);
        }
        settle();
        wait(true, true)
    }
}

fn settle() {
    for _ in 0..4 {
        unsafe { inb(ALT_STATUS_CONTROL) };
    }
}

fn wait(data: bool, check_error: bool) -> Result<(), &'static str> {
    let start = pic_pit::ticks();
    let timeout = u64::from(pic_pit::timer_hz().max(1));
    loop {
        let status = unsafe { inb(ALT_STATUS_CONTROL) };
        if status == 0 || status == 0xff {
            return Err("ATA disk absent");
        }
        if status & BUSY == 0 {
            if check_error && status & DEVICE_ERROR != 0 {
                return Err("ATA device error");
            }
            if (status & DATA_READY != 0) == data {
                return Ok(());
            }
        }
        if pic_pit::ticks().saturating_sub(start) >= timeout {
            return Err("ATA operation timed out");
        }
        core::hint::spin_loop();
    }
}
