//! Secondary-channel IDE slave. The primary channel remains reserved for
//! ISO data and widget state, and the secondary master is the boot disc.
use super::*;
use crate::arch::port::{inb, inw, outb, outw};

const DATA: u16 = 0x170;
const ALT: u16 = 0x376;
const CMD: u16 = DATA + 7;
const SLAVE: u8 = 0xf0;
pub(super) struct Ide {
    extended: bool,
}
fn settle() {
    for _ in 0..4 {
        unsafe {
            inb(ALT);
        }
    }
}
fn ready(drq: bool) -> bool {
    settle();
    let mut status = 0;
    poll(|| {
        status = unsafe { inb(ALT) };
        matches!(status, 0 | 255)
            || (status & 0x80 == 0 && (status & 0x21 != 0 || (status & 8 != 0) == drq))
    }) && !matches!(status, 0 | 255)
        && status & 0x21 == 0
}

pub(super) fn probe(devices: &[PciDevice]) -> Option<Disk> {
    if !devices
        .iter()
        .any(|p| p.class_code == 1 && p.subclass == 1 && p.prog_if & 4 == 0 && p.read32(4) & 1 != 0)
    {
        return None;
    }
    let mut words = [0u16; 256];
    unsafe {
        outb(DATA + 6, 0xb0);
        settle();
        if matches!(inb(ALT), 0 | 255) {
            return None;
        }
        outb(ALT, 2);
        for i in 2..=5 {
            outb(DATA + i, 0);
        }
        outb(CMD, 0xec);
        if !ready(true) {
            return None;
        }
        for word in &mut words {
            *word = inw(DATA);
        }
    }
    if !ready(false) || words[49] & (1 << 9) == 0 || !sector_size_ok(&words) {
        return None;
    }
    let extended = words[83] & 0xc400 == 0x4400;
    let sectors = if extended {
        let count = words[100..104]
            .iter()
            .rev()
            .fold(0u64, |n, w| (n << 16) | u64::from(*w));
        if count > 1 << 48 {
            return None;
        }
        count
    } else {
        (u64::from(words[60]) | (u64::from(words[61]) << 16)).min(1 << 28)
    };
    let mut disk = Disk::new(sectors, Transport::Ata(Ide { extended }));
    disk.accepts().then_some(disk)
}

pub(super) fn sector_size_ok(words: &[u16; 256]) -> bool {
    words[106] & 0xd000 != 0x5000 || (words[117] == 256 && words[118] == 0)
}

impl Ide {
    pub(super) fn io(&mut self, lba: u64, request: Request<'_>) -> bool {
        unsafe {
            outb(
                DATA + 6,
                SLAVE | if self.extended { 0 } else { (lba >> 24) as u8 },
            );
            if !ready(false) {
                return false;
            }
            if matches!(request, Request::Flush) {
                outb(CMD, if self.extended { 0xea } else { 0xe7 });
                return ready(false);
            }
            if self.extended {
                // With a 48-bit task file, write the high count and address
                // bytes first. There are at most eight sectors per command.
                outb(DATA + 2, 0);
                for i in 0..3 {
                    outb(DATA + 3 + i, (lba >> (24 + 8 * i)) as u8);
                }
            }
            outb(DATA + 2, (request.len() / SECTOR) as u8);
            for i in 0..3 {
                outb(DATA + 3 + i, (lba >> (8 * i)) as u8);
            }
            match request {
                Request::Read(bytes) => {
                    outb(CMD, if self.extended { 0x24 } else { 0x20 });
                    for sector in bytes.chunks_exact_mut(SECTOR) {
                        if !ready(true) {
                            return false;
                        }
                        for pair in sector.chunks_exact_mut(2) {
                            pair.copy_from_slice(&inw(DATA).to_le_bytes());
                        }
                    }
                }
                Request::Write(bytes) => {
                    outb(CMD, if self.extended { 0x34 } else { 0x30 });
                    for sector in bytes.chunks_exact(SECTOR) {
                        if !ready(true) {
                            return false;
                        }
                        for pair in sector.chunks_exact(2) {
                            outw(DATA, u16::from_le_bytes([pair[0], pair[1]]));
                        }
                    }
                }
                Request::Flush => unreachable!(),
            }
        }
        ready(false)
    }
}
