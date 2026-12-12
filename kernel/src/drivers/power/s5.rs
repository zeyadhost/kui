//! Legacy ACPI S5 entry. Only use System I/O blocks described by the FADT.
//! kui has no registered GPE wake sources. Preserve runtime enable masks
//! in case the machine ignores the sleep request.
const SLEEP_ENABLE: u16 = 1 << 13;
const SLEEP_TYPE: u16 = 7 << 10;
const GLOBAL_LOCK_RELEASE: u16 = 1 << 2;
const WAKE_STATUS: u16 = 1 << 15;
// Write-one-to-clear PM1 wake, PCIe wake, RTC, sleep and power button status.
const FIXED_WAKE_STATUS: u16 = WAKE_STATUS | (1 << 14) | (7 << 8);
const MAX_GPE_BYTES: usize = 32; // 256 events across both GPE blocks.

pub trait Registers {
    fn read8(&mut self, port: u16) -> u8;
    fn write8(&mut self, port: u16, value: u8);
    fn read16(&mut self, port: u16) -> u16;
    fn write16(&mut self, port: u16, value: u16);
}

#[derive(Clone, Copy)]
struct Block {
    base: u16,
    len: u16,
}

impl Block {
    fn parse(fadt: &[u8], legacy: usize, extended: usize, len: u8, access: u8) -> Option<Self> {
        let gas = fadt.get(extended..extended + 12);
        let address = match gas {
            Some(g) => u64::from_le_bytes(g[4..].try_into().ok()?),
            None => 0,
        };
        let base = if address != 0 {
            let g = gas?;
            // The 8-bit GAS width wraps to zero for a 32-byte GPE block.
            if g[0] != 1
                || g[2] != 0
                || (g[3] != 0 && g[3] != access)
                || (g[1] != 0 && u16::from(g[1]) != u16::from(len) * 8)
            {
                return None;
            }
            u16::try_from(address).ok()?
        } else {
            u16::try_from(u32::from_le_bytes(
                fadt.get(legacy..legacy + 4)?.try_into().ok()?,
            ))
            .ok()?
        };
        let len = u16::from(len);
        if base == 0 || len == 0 || len % 2 != 0 || base % u16::from(access) != 0 {
            return None;
        }
        base.checked_add(len - 1)?;
        Some(Self { base, len })
    }

    fn contains(self, port: u16) -> bool {
        port.wrapping_sub(self.base) < self.len
    }
}

pub struct WakeEvents {
    fixed: [Option<Block>; 2],
    gpe: [Option<Block>; 2],
}

impl WakeEvents {
    pub fn from_fadt(fadt: &[u8], controls: [Option<u16>; 2], reset: Option<u16>) -> Option<Self> {
        let fixed_len = *fadt.get(88)?;
        let fixed = if fixed_len == 4 {
            [
                Block::parse(fadt, 56, 148, fixed_len, 2),
                Block::parse(fadt, 60, 160, fixed_len, 2),
            ]
        } else {
            [None; 2]
        };
        let gpe = [
            Block::parse(fadt, 80, 220, *fadt.get(92)?, 1),
            Block::parse(fadt, 84, 232, *fadt.get(93)?, 1),
        ];
        let bytes: usize = gpe.iter().flatten().map(|b| usize::from(b.len / 2)).sum();
        if bytes > MAX_GPE_BYTES {
            return None;
        }
        let [a, b] = controls.map(|control| control.map(|base| Block { base, len: 2 }));
        let blocks = [a, b, fixed[0], fixed[1], gpe[0], gpe[1]];
        for (i, &block) in blocks.iter().enumerate() {
            let Some(block) = block else { continue };
            if block.base.checked_add(block.len - 1).is_none()
                || reset.is_some_and(|p| block.contains(p))
                || blocks[..i]
                    .iter()
                    .flatten()
                    .any(|&other| block.contains(other.base) || other.contains(block.base))
            {
                return None;
            }
        }
        Some(Self { fixed, gpe })
    }

    fn gpe_pairs(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.gpe.iter().flatten().flat_map(|block| {
            let half = block.len / 2;
            (0..half).map(move |i| (block.base + i, block.base + half + i))
        })
    }

    /// Called with local interrupts masked. Never read back and replay the
    /// write-only global lock release or sleep enable bits.
    pub fn enter(&self, io: &mut impl Registers, a: u16, b: Option<u16>, kinds: (u8, u8)) -> Saved {
        let mut saved = Saved::default();
        for fixed in self.fixed.iter().flatten() {
            io.write16(fixed.base, WAKE_STATUS);
        }
        for ((_, enable), mask) in self.gpe_pairs().zip(&mut saved.masks) {
            *mask = io.read8(enable);
            io.write8(enable, 0);
        }
        for fixed in self.fixed.iter().flatten() {
            io.write16(fixed.base, FIXED_WAKE_STATUS);
        }
        for (status, _) in self.gpe_pairs() {
            io.write8(status, 0xff);
        }
        let control = |old: u16, kind: u8| {
            (old & !(SLEEP_TYPE | SLEEP_ENABLE | GLOBAL_LOCK_RELEASE)) | (u16::from(kind) << 10)
        };
        let mut controls = [(a, control(io.read16(a), kinds.0)), (0, 0)];
        if let Some(b) = b {
            controls[1] = (b, control(io.read16(b), kinds.1));
        }
        // Set both sleep types before enabling sleep on either bank.
        for enable in [0, SLEEP_ENABLE] {
            for (port, value) in controls {
                if port != 0 {
                    io.write16(port, value | enable);
                }
            }
        }
        saved
    }

    pub fn restore(&self, io: &mut impl Registers, saved: Saved) {
        for ((_, enable), mask) in self.gpe_pairs().zip(saved.masks) {
            io.write8(enable, mask);
        }
    }
}

#[derive(Default)]
pub struct Saved {
    masks: [u8; MAX_GPE_BYTES],
}
