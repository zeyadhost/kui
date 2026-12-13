//! Meteor Lake PCH LAN. MDIC and reset share the PHY with management
//! firmware. Poll with interrupts enabled, never under the packet lock.
//! Register references: Intel e1000e ich8lan, phy and defines (PCH MTP).
use super::ring;

pub const NO_LINK: &str = "autonegotiation timeout (check Ethernet cable)";
pub const CTRL: u32 = 0;
pub const STATUS: u32 = 8;
pub const CTRL_EXT: u32 = 0x18;
const MDIC: u32 = 0x20;
const ICR: u32 = 0xc0;
pub const IMC: u32 = 0xd8;
pub const RCTL: u32 = 0x100;
pub const TCTL: u32 = 0x400;
const EXTCNF_CTRL: u32 = 0xf00;
const PHY_CTRL: u32 = 0xf10;
const RAL: u32 = 0x5400;
const RAH: u32 = 0x5404;
const H2ME: u32 = 0x5b50;
const FWSM: u32 = 0x5b54;
const SWFLAG: u32 = 1 << 5;
const RESET: u32 = 1 << 26;
const PHY_RESET: u32 = 1 << 31;
const MASTER_DISABLE: u32 = 1 << 2;
const LAN_INIT_DONE: u32 = 1 << 9;
const PHY_RESET_ALLOWED: u32 = 1 << 6;
const MDIC_READY: u32 = 1 << 28;
const MDIC_ERROR: u32 = 1 << 30;
pub type Result<T> = core::result::Result<T, &'static str>;

pub trait Registers {
    fn read(&self, reg: u32) -> u32;
    fn write(&self, reg: u32, value: u32);
    fn now_us(&self) -> u64;
    fn delay_us(&self, us: u32) -> Result<()>;

    fn checked(&self, reg: u32) -> Result<u32> {
        match self.read(reg) {
            u32::MAX => Err("BAR0 unreadable"),
            value => Ok(value),
        }
    }

    // 50 us increments. The delay itself also has a hard iteration limit.
    fn wait(
        &self,
        reg: u32,
        mask: u32,
        expected: u32,
        ms: u32,
        error: &'static str,
    ) -> Result<u32> {
        for _ in 0..ms * 20 {
            let value = self.checked(reg)?;
            if value & mask == expected {
                return Ok(value);
            }
            self.delay_us(50)?;
        }
        Err(error)
    }

    fn acquire(&self) -> Result<()> {
        let v = self.wait(EXTCNF_CTRL, SWFLAG, 0, 100, "PHY busy")?;
        self.write(EXTCNF_CTRL, v | SWFLAG);
        if let Err(err) = self.wait(EXTCNF_CTRL, SWFLAG, SWFLAG, 100, "PHY ownership timeout") {
            self.release();
            return Err(err);
        }
        Ok(())
    }
    fn release(&self) {
        if let Ok(v) = self.checked(EXTCNF_CTRL) {
            self.write(EXTCNF_CTRL, v & !SWFLAG);
        }
    }

    // Clause 22 registers 0..15 on the integrated HV PHY use address 2.
    // Check the echoed register as well as READY to reject stale results.
    fn mdic(&self, reg: u32, data: Option<u16>) -> Result<u16> {
        let op = match data {
            Some(v) => (1 << 26) | u32::from(v),
            None => 2 << 26,
        };
        for _ in 0..3 {
            self.write(MDIC, op | (2 << 21) | (reg << 16));
            self.delay_us(50)?;
            let v = self.wait(MDIC, MDIC_READY, MDIC_READY, 30, "MDIC timeout")?;
            if v & MDIC_ERROR == 0 && (v >> 16) & 31 == reg {
                return Ok(v as u16);
            }
        }
        Err("MDIC transaction failed")
    }

    fn reset(&self) -> Result<[u8; 6]> {
        self.checked(STATUS)?;
        let saved = ring::mac(self.read(RAL), self.read(RAH));
        self.write(IMC, u32::MAX);
        self.write(CTRL, self.checked(CTRL)? | MASTER_DISABLE);
        self.wait(STATUS, 1 << 19, 0, 20, "DMA drain timeout")?;
        self.write(RCTL, 0);
        self.write(TCTL, 1 << 3);
        self.checked(STATUS)?;
        self.delay_us(10_000)?;

        // Ask the management engine to exit ultra-low power if active.
        if self.checked(FWSM)? & 0x8400 == 0x8400 {
            let request = self.checked(H2ME)? & !(1 << 11);
            self.write(H2ME, request | (1 << 12));
            let done = self.wait(FWSM, 1 << 10, 0, 2500, "firmware wake timeout");
            self.write(H2ME, request & !(1 << 12));
            done?;
        }
        self.wait(
            FWSM,
            PHY_RESET_ALLOWED,
            PHY_RESET_ALLOWED,
            300,
            "firmware blocks PHY reset",
        )?;
        let ctrl = self.checked(CTRL)?;
        self.acquire()?;
        // The global reset drops SWFLAG. Do not clear another owner's flag
        // afterwards. Wait for the PCH to reload LAN configuration.
        self.write(CTRL, ctrl | RESET | PHY_RESET);
        self.delay_us(20_000)?;
        self.wait(CTRL, RESET, 0, 100, "MAC reset timeout")?;
        self.write(IMC, u32::MAX);
        self.read(ICR);
        let status = self.wait(
            STATUS,
            LAN_INIT_DONE,
            LAN_INIT_DONE,
            150,
            "LAN configuration timeout",
        )?;
        self.write(STATUS, status & !LAN_INIT_DONE);
        self.write(
            CTRL_EXT,
            (self.checked(CTRL_EXT)? | (1 << 22) | (1 << 20)) & !(1 << 11),
        );
        self.write(PHY_CTRL, self.checked(PHY_CTRL)? & !0x42); // D0 low-power and GbE-disable
        self.write(0x3004, self.checked(0x3004)? | 0x50000); // KABGTXD bandgap bias
        let addr = ring::mac(self.read(RAL), self.read(RAH))
            .or(saved)
            .ok_or("invalid RAR0 MAC")?;
        let [a, b, c, d, e, f] = addr;
        self.write(RAL, u32::from_le_bytes([a, b, c, d]));
        self.write(RAH, u32::from_le_bytes([e, f, 0, 0x80]));
        if ring::mac(self.read(RAL), self.read(RAH)) != Some(addr) {
            return Err("RAR0 write rejected");
        }
        Ok(addr)
    }

    fn negotiate(&self) -> Result<(u16, &'static str)> {
        // SLU + auto speed. Clear link reset, forced speed/duplex and
        // master disable. PCI bus mastering stays off until rings are ready.
        let ctrl = self.checked(CTRL)? & !(PHY_RESET | MASTER_DISABLE | 8 | 0x1800);
        self.write(CTRL, ctrl | 0x60);
        self.acquire()?;
        let setup = (|| {
            let id = (u32::from(self.mdic(2, None)?) << 16) | u32::from(self.mdic(3, None)?);
            if id & !15 != 0x015400a0 {
                return Err("unexpected integrated PHY ID");
            }
            // Advertise 10/100 half+full, 1000 full, no pause or jumbo mode.
            let gb = self.mdic(9, None)?;
            self.mdic(4, Some(0x01e1))?;
            self.mdic(9, Some((gb & !0x1f00) | 0x0200))?;
            // BMCR: clear power-down, isolate, loopback and forced speed.
            self.mdic(0, Some(0x1200))?;
            Ok(())
        })();
        self.release();
        setup?;
        // Count contention and MDIC time against the link wait too.
        // Do not sleep holding SWFLAG. One in-flight transaction may finish.
        let start = self.now_us();
        for _ in 0..400 {
            if self.now_us().wrapping_sub(start) >= 4_000_000 {
                break;
            }
            self.delay_us(10_000)?;
            if ring::link(self.checked(STATUS)?).is_some() {
                self.acquire()?;
                // BMSR link is latch-low. Read twice after restarting AN.
                let status = self.mdic(1, None).and_then(|_| self.mdic(1, None));
                self.release();
                let status = status?;
                if status != u16::MAX && status & 0x24 == 0x24 {
                    if let Some(link) = ring::link(self.checked(STATUS)?) {
                        return Ok(link);
                    }
                }
            }
        }
        Err(NO_LINK)
    }
}
