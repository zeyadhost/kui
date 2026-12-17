//! NVMe queue pair 0 for administration and pair 1 for synchronous I/O.
//! Requests never cross the aligned 4 KiB PRP1 frame.
use super::*;
mod home;

const CC: u64 = 0x14;
const CSTS: u64 = 0x1c;
const PAGES: usize = 5;
struct Queue {
    sq: Dma,
    cq: Dma,
    doorbell: u64,
    stride: u64,
    depth: u16,
    tail: u16,
    head: u16,
    phase: u32,
    cid: u16,
}
impl Queue {
    fn new(sq: Dma, doorbell: u64, stride: u64, depth: u16) -> Self {
        Self {
            sq,
            cq: sq.offset(PAGE),
            doorbell,
            stride,
            depth,
            tail: 0,
            head: 0,
            phase: 1,
            cid: 0,
        }
    }
    fn submit(&mut self, op: u8, nsid: u32, prp: u64, dwords: [u32; 3]) -> bool {
        let slot = self.sq.addr() + 64 * u64::from(self.tail);
        self.cid = self.cid.wrapping_add(1);
        write32(slot, u32::from(op) | (u32::from(self.cid) << 16));
        write32(slot + 4, nsid);
        split(slot + 24, prp);
        for (i, d) in dwords.iter().enumerate() {
            write32(slot + 40 + 4 * i as u64, *d);
        }
        self.tail = (self.tail + 1) % self.depth;
        fence(Ordering::Release);
        write32(self.doorbell, u32::from(self.tail));
        let result = self.cq.addr() + 16 * u64::from(self.head) + 12;
        if !poll(|| (read32(result) >> 16) & 1 == self.phase) {
            return false;
        }
        fence(Ordering::Acquire);
        let status = read32(result);
        self.head = (self.head + 1) % self.depth;
        if self.head == 0 {
            self.phase ^= 1;
        }
        write32(self.doorbell + self.stride, u32::from(self.head));
        status as u16 == self.cid && status >> 17 == 0
    }
}

struct Controller {
    base: u64,
    admin: Queue,
    io: Queue,
    data: Dma,
    nsid: u32,
}

fn disable(base: u64) -> bool {
    write32(base + CC, 0);
    poll(|| read32(base + CSTS) & 1 == 0)
}

fn open(dev: &PciDevice) -> Option<Controller> {
    dev.enable_bus_master_mmio();
    let regs = mmio(dev, 0, PAGE)?;
    let cap = read32(regs);
    let high = read32(regs + 4);
    // NVM command set, 4 KiB minimum host pages.
    if high & 0x000f_0020 != 0x20 || cap & 0xffff < 1 {
        return None;
    }
    let stride = 4u64 << (high & 15);
    let base = mmio(dev, 0, PAGE + 4 * stride as usize)?;
    let depth = ((cap & 0xffff) + 1).min(32) as u16;
    if !disable(base) {
        return None;
    }
    let dma = Dma::allocate(PAGES)?;
    let mut c = Controller {
        base,
        admin: Queue::new(dma, base + 4096, stride, depth),
        io: Queue::new(
            dma.offset(PAGE * 2),
            base + 4096 + 2 * stride,
            stride,
            depth,
        ),
        data: dma.offset(PAGE * 4),
        nsid: 1,
    };
    write32(base + 0x0c, u32::MAX); // mask interrupts
    let size = u32::from(depth - 1);
    write32(base + 0x24, size | (size << 16));
    split(base + 0x28, c.admin.sq.0);
    split(base + 0x30, c.admin.cq.0);
    write32(base + CC, 1 | (6 << 16) | (4 << 20));
    if poll(|| read32(base + CSTS) & 3 != 0)
        && read32(base + CSTS) & 3 == 1
        && c.admin.submit(5, 0, c.io.cq.0, [1 | (size << 16), 1, 0])
        && c.admin
            .submit(1, 0, c.io.sq.0, [1 | (size << 16), 1 | (1 << 16), 0])
    {
        return Some(c);
    }
    None
}

impl Drop for Controller {
    fn drop(&mut self) {
        // Also retire a provisional controller on ambiguity. A timeout
        // leaves its queue frames reserved, as in the original probe.
        if disable(self.base) {
            unsafe { self.admin.sq.release(PAGES) }
        }
    }
}

pub(super) struct Volume {
    controller: Controller,
    namespace_size: u64,
    binding: home::Binding,
}

impl Volume {
    pub(super) fn partitioned(&self) -> bool {
        self.binding.start != 0
    }

    pub(super) fn valid(&mut self) -> bool {
        // Re-read via the pinned namespace. Never replace the original
        // binding, even if a new table has exactly one tagged partition.
        let c = &mut self.controller;
        c.capacity() == Ok(Some(self.namespace_size)) && self.binding.valid(c, self.namespace_size)
    }

    pub(super) fn io(&mut self, lba: u64, req: Request<'_>) -> bool {
        if matches!(req, Request::Flush) {
            return self.controller.submit(0, req);
        }
        let count = (req.len() / SECTOR) as u64;
        if count == 0
            || req.len() % SECTOR != 0
            || req.len() > PAGE
            || lba >= self.binding.sectors
            || count > self.binding.sectors - lba
            || (lba == 0 && matches!(req, Request::Write(_)))
        {
            return false;
        }
        // Discovery proved start + sectors <= namespace_size.
        self.controller.submit(self.binding.start + lba, req)
    }
}

// Scan this transport only after the higher-priority choices have missed.
// An error or a second candidate must never select a different home.
pub(super) fn probe(devices: &[PciDevice]) -> Result<Option<Disk>, &'static str> {
    let mut found = None;
    for dev in devices
        .iter()
        .filter(|d| (d.class_code, d.subclass, d.prog_if) == (1, 8, 2))
    {
        let mut c = open(dev).ok_or("NVMe controller unavailable")?;
        let mut ids = [0u32; 32];
        if read32(c.base + 8) < 0x0001_0100 {
            ids[0] = 1;
        } else {
            if !c.admin.submit(6, 0, c.data.0, [2, 0, 0]) {
                return Err("NVMe namespace list failed");
            }
            // Don't claim uniqueness if the list exceeds our scan budget.
            if read32(c.data.addr() + 4 * ids.len() as u64) != 0 {
                return Err("too many NVMe namespaces");
            }
            for (n, id) in ids.iter_mut().enumerate() {
                *id = read32(c.data.addr() + 4 * n as u64);
            }
        }
        let mut selected = None;
        for nsid in ids.into_iter().take_while(|id| *id != 0) {
            c.nsid = nsid;
            let Some(size) = c.capacity()? else { continue };
            if let Some(binding) = home::discover(&mut c, size)? {
                if selected.is_some() || found.is_some() {
                    return Err(home::MULTIPLE);
                }
                selected = Some((nsid, size, binding));
            }
        }
        if let Some((nsid, namespace_size, binding)) = selected {
            c.nsid = nsid;
            found = Some(Disk::new(
                binding.sectors,
                Transport::Nvme(Volume {
                    controller: c,
                    namespace_size,
                    binding,
                }),
            ));
        }
    }
    Ok(found)
}

impl Controller {
    fn capacity(&mut self) -> Result<Option<u64>, &'static str> {
        if !self.admin.submit(6, self.nsid, self.data.0, [0; 3]) {
            return Err("NVMe identify failed");
        }
        let data = self.data.addr();
        let flbas = read32(data + 24) >> 16;
        let fmt = (flbas & 0x0f) | ((flbas & 0x60) >> 1);
        let lbaf = read32(data + 128 + 4 * u64::from(fmt));
        // Metadata-free 512 byte logical blocks only.
        if lbaf & 0x00ff_ffff != 9 << 16 {
            return Ok(None);
        }
        Ok(Some(
            u64::from(read32(data)) | (u64::from(read32(data + 4)) << 32),
        ))
    }

    fn submit(&mut self, lba: u64, req: Request<'_>) -> bool {
        let op = match req {
            Request::Read(_) => 2,
            Request::Write(_) => 1,
            Request::Flush => 0,
        };
        let count = (req.len() / SECTOR).saturating_sub(1) as u32;
        let data = if op == 0 { 0 } else { self.data.0 };
        req.prepare(self.data);
        if !self
            .io
            .submit(op, self.nsid, data, [lba as u32, (lba >> 32) as u32, count])
        {
            return false;
        }
        req.complete(self.data);
        true
    }
}
