//! AHCI, one command slot per SATA disk. The first page holds the command
//! list, received FIS and command table. The second holds one data segment.
use super::*;
const GHC: u64 = 4;
const PORT_CMD: u64 = 0x18;
const PORT_IS: u64 = 0x10;
const TFD: u64 = 0x20;
const CI: u64 = 0x38;
const ST: u32 = 1;
const FRE: u32 = 1 << 4;
const FR: u32 = 1 << 14;
const CR: u32 = 1 << 15;

pub(super) struct Port {
    base: u64,
    dma: Dma,
}

fn stop(base: u64) -> bool {
    write32(base + PORT_CMD, read32(base + PORT_CMD) & !ST);
    if !poll(|| read32(base + PORT_CMD) & CR == 0) {
        return false;
    }
    write32(base + PORT_CMD, read32(base + PORT_CMD) & !FRE);
    poll(|| read32(base + PORT_CMD) & FR == 0)
}

pub(super) fn probe(dev: &PciDevice) -> Option<Disk> {
    if (dev.class_code, dev.subclass, dev.prog_if) != (1, 6, 1) {
        return None;
    }
    dev.enable_bus_master_mmio();
    let base = mmio(dev, 5, 0x1100)?;
    if read32(base + 0x24) & 1 != 0 {
        // BIOS/OS hand-off capability, OS-owned vs BIOS-owned and busy.
        write32(base + 0x28, read32(base + 0x28) | 2);
        if !poll(|| read32(base + 0x28) & 0x11 == 0) {
            return None;
        }
    }
    write32(base + GHC, (read32(base + GHC) | (1 << 31)) & !2);
    let ports = read32(base + 0x0c);
    for n in 0..32 {
        let p = base + 0x100 + 128 * n;
        if ports & (1 << n) == 0 || read32(p + 0x28) & 0xf0f != 0x103 {
            continue;
        }
        // Never take over a busy port, ATAPI disc or port multiplier.
        if read32(p + 0x24) != 0x0000_0101
            || read32(p + CI) != 0
            || read32(p + 0x34) != 0
            || !stop(p)
        {
            continue;
        }
        let dma = Dma::allocate(2)?;
        write32(p + 0x14, 0);
        split(p, dma.0);
        split(p + 8, dma.offset(1024).0);
        write32(p + 0x30, u32::MAX);
        write32(p + PORT_IS, u32::MAX);
        let cmd = read32(p + PORT_CMD) | FRE;
        write32(p + PORT_CMD, cmd);
        write32(p + PORT_CMD, cmd | ST);
        let mut port = Port { base: p, dma };
        if let Some(sectors) = port.identify() {
            let mut disk = Disk::new(sectors, Transport::Ahci(port));
            if disk.accepts() {
                return Some(disk);
            }
        }
        if stop(p) {
            split(p, 0);
            split(p + 8, 0);
            unsafe { dma.release(2) }
        }
    }
    None
}

impl Port {
    fn identify(&mut self) -> Option<u64> {
        let mut bytes = [0u8; 512];
        if !self.command(0xec, 0, Request::Read(&mut bytes)) {
            return None;
        }
        let words: [u16; 256] =
            core::array::from_fn(|i| u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]));
        if words[83] & (1 << 10) == 0 || !ata::sector_size_ok(&words) {
            return None;
        }
        let count = u64::from_le_bytes(bytes[200..208].try_into().ok()?);
        (count <= 1 << 48).then_some(count)
    }
    pub(super) fn io(&mut self, lba: u64, req: Request<'_>) -> bool {
        let op = match req {
            Request::Read(_) => 0x25,
            Request::Write(_) => 0x35,
            Request::Flush => 0xea,
        };
        self.command(op, lba, req)
    }
    fn command(&mut self, op: u8, lba: u64, req: Request<'_>) -> bool {
        let p = self.base;
        if !poll(|| read32(p + TFD) & 0x88 == 0) {
            return false;
        }
        let header = self.dma.addr();
        let ct = self.dma.offset(1280);
        let data = self.dma.offset(PAGE);
        let len = req.len();
        let flags = 5 | if matches!(req, Request::Write(_)) {
            1 << 6
        } else {
            0
        };
        write32(header, flags | if len == 0 { 0 } else { 1 << 16 });
        write32(header + 4, 0);
        split(header + 8, ct.0);
        let mut fis = [0u8; 20];
        fis[0] = 0x27;
        fis[1] = 0x80;
        fis[2] = op;
        if matches!(op, 0x25 | 0x35) {
            let addr = lba.to_le_bytes();
            fis[4..7].copy_from_slice(&addr[..3]);
            fis[7] = 0x40;
            fis[8..11].copy_from_slice(&addr[3..6]);
            fis[12] = (len / SECTOR) as u8;
        }
        ct.copy_in(&fis);
        if len != 0 {
            split(ct.addr() + 128, data.0);
            write32(ct.addr() + 140, len as u32 - 1);
        }
        write32(p + PORT_IS, u32::MAX);
        req.prepare(data);
        write32(p + CI, 1);
        if !poll(|| read32(p + CI) & 1 == 0 || read32(p + PORT_IS) & (1 << 30) != 0)
            || read32(p + PORT_IS) & 0x7d00_0000 != 0
            || read32(p + TFD) & 0x21 != 0
            || read32(header + 4) != len as u32
        {
            return false;
        }
        req.complete(data);
        true
    }
}
