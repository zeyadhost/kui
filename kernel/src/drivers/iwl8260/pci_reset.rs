// SPDX-License-Identifier: MIT
//! The firmware owns BAR assignment. Only restore the original window of
//! the same function. A later scan must never map a reset or relocated BAR.
use super::shutdown::{DmaFault, Readback, StopError};
use super::{firmware::Result, Log, PciDevice, Timer};
use alloc::format;

const ID: u32 = 0x24f38086;
type Bars = [u32; 2];
type Address = [u8; 3];
#[derive(Clone, Copy)]
struct Assignment {
    address: Address,
    bars: Bars,
    command: u16,
}
static ASSIGNED: spin::Mutex<Option<Assignment>> = spin::Mutex::new(None);

pub(super) trait Config {
    fn address(&self) -> Address;
    fn read(&self, offset: u8) -> u32;
    fn write(&self, offset: u8, value: u32);
}

impl Config for PciDevice {
    fn address(&self) -> Address {
        [self.bus, self.slot, self.func]
    }
    fn read(&self, offset: u8) -> u32 {
        self.read32(offset)
    }
    fn write(&self, offset: u8, value: u32) {
        self.write32(offset, value)
    }
}

fn pair(dev: &impl Config) -> Bars {
    [dev.read(0x10), dev.read(0x14)]
}

#[derive(Clone, Copy, Default)]
struct Caps {
    express: Option<u8>,
    power: Option<u8>,
}

fn capabilities(dev: &impl Config) -> Caps {
    let mut caps = Caps::default();
    if dev.read(0) != ID || dev.read(4) & (1 << 20) == 0 {
        return caps;
    }
    let mut cap = dev.read(0x34) as u8 & !3;
    for _ in 0..48 {
        if cap < 0x40 {
            break;
        }
        let header = dev.read(cap);
        match header as u8 {
            1 if cap <= 0xf8 => caps.power = Some(cap + 4),
            0x10 if cap <= 0xec => caps.express = Some(cap),
            _ => {}
        }
        cap = (header >> 8) as u8 & !3;
    }
    caps
}

fn snapshot(dev: &impl Config, caps: Caps, stage: &str, log: &mut Log) -> Result<Assignment> {
    let id = dev.read(0);
    let [bus, slot, func] = dev.address();
    let status = dev.read(4);
    let bars = pair(dev);
    let [lo, hi] = bars;
    let device = caps.express.map_or(u32::MAX, |off| dev.read(off + 8));
    let link = caps.express.map_or(u32::MAX, |off| dev.read(off + 16));
    let power = caps.power.map_or(u32::MAX, |off| dev.read(off));
    log(&format!("wifi: {stage} {bus:02x}:{slot:02x}.{func} ID={id:08x} BAR0={lo:08x} BAR1={hi:08x} CMD/STA={status:08x}"));
    log(&format!(
        "wifi: DEVCTL/STA={device:08x} LINKCTL/STA={link:08x} PMCSR={power:08x}"
    ));
    if id != ID
        || status == u32::MAX
        || bars.contains(&u32::MAX)
        || dev.read(0) != id
        || pair(dev) != bars
        || dev.read(4) as u16 != status as u16
    {
        return Err("unstable PCI configuration");
    }
    Ok(Assignment {
        address: dev.address(),
        bars,
        command: status as u16,
    })
}

pub(super) fn trace(dev: &impl Config, stage: &str, log: &mut Log) {
    let _ = snapshot(dev, capabilities(dev), stage, log);
}

fn assignment(current: Assignment, log: &mut Log) -> Result<Bars> {
    let mut assigned = ASSIGNED.lock();
    if let Some(saved) = *assigned {
        if saved.address != current.address {
            return Err("8260 PCI function changed");
        }
        if current.bars != saved.bars {
            log(&format!("wifi: BAR changed since first scan (initial cmd={:04x}), restoring original after FLR", saved.command));
        }
        return Ok(saved.bars);
    }
    let [lo, hi] = current.bars;
    if lo & 8191 != 4 || hi >= 1 << 20 || current.bars == [4, 0] {
        return Err("invalid BAR0");
    }
    *assigned = Some(current);
    Ok(current.bars)
}

// Zero the W1C status half. Never touch either BAR with decode or DMA enabled.
fn command(dev: &impl Config, value: u32) -> Result<()> {
    dev.write(4, value);
    if dev.read(4) & 0xffff != value || dev.read(0) != ID {
        return Err("PCI command readback failed");
    }
    Ok(())
}

fn restore(dev: &impl Config, bars: Bars) -> Result<()> {
    command(dev, 0x400)?;
    dev.write(0x14, bars[1]);
    dev.write(0x10, bars[0]);
    if pair(dev) != bars {
        return Err("BAR restore failed");
    }
    command(dev, 0x402)?;
    if pair(dev) != bars {
        command(dev, 0x400)?;
        return Err("BAR changed after enabling decode");
    }
    Ok(())
}

pub(super) fn mapped(dev: &impl Config) -> bool {
    let pinned = *ASSIGNED.lock();
    pinned.is_some_and(|a| {
        a.address == dev.address()
            && dev.read(0) == ID
            && matches!(dev.read(4) & 0xffff, 0x402 | 0x406)
            && pair(dev) == a.bars
    })
}

// Only the ring setup path can enable DMA.
pub(super) fn enable_master(dev: &impl Config) -> Result<()> {
    let Assignment {
        address: addr,
        bars,
        ..
    } = ASSIGNED.lock().ok_or("no pinned BAR")?;
    if dev.address() != addr
        || dev.read(0) != ID
        || dev.read(4) & 0xffff != 0x402
        || pair(dev) != bars
    {
        return Err("PCI state changed before DMA");
    }
    command(dev, 0x406)
}

// The INIT -> REGULAR transition uses the same mapping without another FLR.
pub(super) fn after_stop(dev: &impl Config, reset: u32) -> core::result::Result<(), StopError> {
    let read = || Readback {
        id: dev.read(0),
        command_status: dev.read(4),
    };
    let first = read();
    if !first.contained() {
        if first.id == ID {
            dev.write(4, 0x400);
        }
        let last = read();
        if !last.contained() {
            return Err(StopError::Unconfirmed(DmaFault {
                reset,
                attempts: [first, last],
            }));
        }
    }
    let Assignment {
        address: addr,
        bars,
        ..
    } = ASSIGNED.lock().ok_or("no pinned BAR")?;
    if dev.address() != addr || dev.read(0) != ID {
        return Err("8260 missing after stop".into());
    }
    let restored = if pair(dev) != bars || dev.read(4) & 0xffff != 0x402 {
        restore(dev, bars)
    } else {
        Ok(())
    };
    // A failed restore is not proof that the command register stayed safe.
    let last = read();
    if !last.contained() {
        return Err(StopError::Unconfirmed(DmaFault {
            reset,
            attempts: [first, last],
        }));
    }
    restored?;
    if last.command_status & 0xffff != 0x402 || pair(dev) != bars {
        return Err("PCI state unstable after stop".into());
    }
    Ok(())
}

// PCI Express capability ID 10h, Device Capabilities FLR, Device Status
// Transactions Pending and Device Control Initiate FLR. Never reset a bus.
pub(super) fn configure(dev: &impl Config, t: Timer, log: &mut Log) -> Result<(u64, bool)> {
    // A reset may still be completing after a previous failed attempt.
    t.poll(100_000, "8260 PCI function unavailable", || {
        Ok(dev.read(0) == ID)
    })
    .inspect_err(|_| trace(dev, "unavailable", log))?;
    let caps = capabilities(dev);
    let bars = assignment(snapshot(dev, caps, "start", log)?, log)?;
    let cap = caps.express.ok_or("missing PCIe capability")?;
    let flags = dev.read(cap + 4);
    if flags & (1 << 28) == 0 || flags == u32::MAX {
        return Err("FLR unavailable");
    }
    command(dev, 0x400)?;
    if let Some(pm) = caps.power {
        let csr = dev.read(pm);
        if csr == u32::MAX {
            return Err("PMCSR unreadable");
        }
        if csr & 3 != 0 {
            // Clear D-state and leave the W1C PME status untouched.
            dev.write(pm, csr & !0x8003);
            t.delay(10_000)?;
            if dev.read(pm) & 3 != 0 {
                return Err("8260 failed to enter D0");
            }
            command(dev, 0x400)?;
        }
    }
    let link = dev.read(cap + 16);
    let before = snapshot(dev, caps, "pre-FLR", log)?;
    if before.command != 0x400 {
        return Err("PCI command changed before FLR");
    }
    t.poll(100_000, "transactions pending", || {
        Ok(dev.read(cap + 8) & (1 << 21) == 0)
    })?;
    dev.write(cap + 8, (dev.read(cap + 8) & 0xffff) | 0x8000);
    t.delay(100_000)?;
    t.poll(500_000, "FLR timeout", || Ok(dev.read(0) == ID))
        .inspect_err(|_| trace(dev, "FLR timeout", log))?;
    snapshot(dev, caps, "post-FLR", log)?;
    restore(dev, bars)?;
    let verified = snapshot(dev, caps, "pre-map", log)?;
    if verified.command != 0x402 || verified.bars != bars {
        command(dev, 0x400)?;
        return Err("PCI state changed before mapping");
    }
    let [lo, hi] = verified.bars;
    Ok((u64::from(hi) << 32 | u64::from(lo & !15), link & 2 != 0))
}
