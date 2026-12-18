// Included only by the disposable panel fixture. Exercise the driver's PCI
// sequencing with both halves above zero and no physical config/MMIO access.
use super::pci_reset::{self, Config};
use core::cell::Cell;

const BAR: [u32; 2] = [0x8765_4004, 1];

struct Function {
    pm: Cell<u32>,
    cmd: Cell<u32>,
    bar: Cell<[u32; 2]>,
    id: u32,
    stuck: bool,
}

impl Config for Function {
    fn address(&self) -> [u8; 3] {
        [2, 0, 0]
    }
    fn read(&self, offset: u8) -> u32 {
        match offset {
            0 => self.id,
            4 => 1 << 20 | self.cmd.get(),
            0x10 => self.bar.get()[0],
            0x14 => self.bar.get()[1],
            0x34 => 0x40,
            0x40 => 0x6010,
            0x60 => 1,
            0x64 => self.pm.get(),
            0x44 => 1 << 28,
            _ => 0,
        }
    }

    fn write(&self, offset: u8, value: u32) {
        match offset {
            4 => {
                assert!(matches!(value, 0x400 | 0x402 | 0x406));
                if value != 0x400 {
                    assert_eq!(self.bar.get(), BAR);
                }
                if !self.stuck {
                    self.cmd.set(value);
                }
            }
            0x64 => {
                assert_eq!(self.cmd.get(), 0x400);
                assert_eq!(value, 0);
                self.pm.set(0);
            }
            0x48 => {
                assert_eq!(self.pm.get(), 0);
                assert_eq!(self.cmd.get(), 0x400);
                assert_eq!(value, 0x8000);
                self.bar.set([4, 0]);
                self.cmd.set(0);
            }
            0x10 | 0x14 => {
                assert_eq!(self.cmd.get(), 0x400);
                let mut bar = self.bar.get();
                if offset == 0x10 {
                    assert_eq!(bar[1], BAR[1]);
                }
                bar[usize::from(offset == 0x14)] = value;
                self.bar.set(bar);
            }
            _ => panic!("unexpected config write"),
        }
    }
}

pub fn cycle(timer: super::Timer, log: &mut super::Log) -> super::Result<()> {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    // Clear or move the BAR *between* operations as well as during FLR.
    let bars = if n == 0 {
        BAR
    } else if n % 2 == 1 {
        [4, 0]
    } else {
        [BAR[0], 2]
    };
    let mut d = Function {
        pm: Cell::new(if n == 0 { 0 } else { 0x8003 }),
        cmd: Cell::new(0x402),
        bar: Cell::new(bars),
        id: 0x24f38086,
        stuck: false,
    };
    if n == 0 {
        d.bar.set([4, 0]);
        assert_eq!(
            pci_reset::configure(&d, timer, &mut |_| {}),
            Err("invalid BAR0")
        );
        assert_eq!(d.cmd.get(), 0x402);
        d.bar.set(BAR);
    }
    let (base, _) = pci_reset::configure(&d, timer, log)?;
    assert_eq!(base, 0x1_8765_4000);
    assert_eq!(d.cmd.get(), 0x402);
    assert_eq!(d.bar.get(), BAR);
    pci_reset::enable_master(&d)?;
    assert_eq!(d.cmd.get(), 0x406);
    d.write(4, 0x402);
    d.bar.set([4, 0]);
    pci_reset::after_stop(&d, 0x300).map_err(|e| e.reason())?;
    assert_eq!(d.bar.get(), BAR);
    d.stuck = true;
    assert!(pci_reset::configure(&d, timer, &mut |_| {}).is_err());
    d.cmd.set(0x406);
    assert!(matches!(
        pci_reset::after_stop(&d, 0x300),
        Err(super::StopError::Unconfirmed(_))
    ));
    if n == 0 {
        d.id = u32::MAX;
        assert!(pci_reset::configure(&d, timer, &mut |_| {}).is_err());
    }
    log("fixture: BAR pair restored with decode off");
    Ok(())
}
