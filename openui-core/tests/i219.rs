#[path = "../../kernel/src/drivers/i219/ring.rs"]
mod ring;
use ring::*;

#[test]
fn legacy_layout_and_dma_bounds() {
    use std::mem::{offset_of, size_of};
    assert_eq!((size_of::<Rx>(), size_of::<Tx>()), (16, 16));
    assert_eq!(
        (
            offset_of!(Rx, len),
            offset_of!(Rx, status),
            offset_of!(Rx, errors)
        ),
        (8, 12, 13)
    );
    assert_eq!((offset_of!(Tx, cmd), offset_of!(Tx, status)), (11, 12));
    let base = 0x8000;
    assert_eq!(buffer(base, 0, false), base + 4096);
    assert_eq!(
        buffer(base, COUNT - 1, false) + BUFFER as u64,
        buffer(base, 0, true)
    );
    assert_eq!(
        buffer(base, COUNT - 1, true) + BUFFER as u64,
        base + (DMA_PAGES * 4096) as u64
    );
    let d = Tx::packet(base, 1514).unwrap();
    assert_eq!((d.cmd, d.len, d.status), (11, 1514, 0));
    assert!(Tx::packet(base, 13).is_none() && Tx::packet(base, BUFFER + 1).is_none());
}

#[test]
fn tx_never_laps_an_unfinished_descriptor() {
    let mut q = Producer::default();
    for i in 0..COUNT - 1 {
        assert_eq!(q.reserve(|_| panic!()), Some(i));
    }
    for i in 0..COUNT * 3 {
        assert_eq!(q.reserve(|_| false), None);
        assert_eq!(
            q.reserve(|old| old == i % COUNT),
            Some((i + COUNT - 1) % COUNT)
        );
        assert_ne!(q.tail, q.oldest);
    }
}

#[test]
fn rx_drops_split_and_bad_frames_even_across_wrap() {
    let mut q = Consumer::default();
    let packet = Rx {
        len: 64,
        status: DD | 2,
        ..Default::default()
    };
    for _ in 0..COUNT - 1 {
        assert_eq!(q.consume(packet, BUFFER), Some(64));
    }
    assert_eq!(
        q.consume(
            Rx {
                status: DD,
                ..packet
            },
            BUFFER
        ),
        None
    );
    assert_eq!(q.head, 0);
    assert_eq!(q.consume(packet, BUFFER), None);
    assert_eq!(
        q.consume(
            Rx {
                errors: 1,
                ..packet
            },
            BUFFER
        ),
        None
    );
    assert_eq!(
        q.consume(
            Rx {
                len: 65535,
                ..packet
            },
            BUFFER
        ),
        None
    );
    assert_eq!(q.consume(packet, 63), None);
    assert_eq!(q.consume(packet, 64), Some(64));
}

#[test]
fn firmware_receive_address_is_little_endian_and_valid_unicast() {
    assert_eq!(mac(0x33221102, 0x80005544), Some([2, 17, 34, 51, 68, 85]));
    assert_eq!(mac(0x33221102, 0x5544), None);
    assert_eq!(mac(0, 0x80000000), None);
    assert_eq!(mac(1, 0x80000000), None);
    assert_eq!(mac(u32::MAX, u32::MAX), None);
    assert_eq!(mac(0x33221102, u32::MAX), None);
}

#[test]
fn status_requires_a_live_link() {
    assert_eq!(link(0x83), Some((1000, "full")));
    assert_eq!(link(0x42), Some((100, "half")));
    assert_eq!(link(3), Some((10, "full")));
    assert_eq!(link(0x81), None);
    assert_eq!(link(u32::MAX), None);
}

#[path = "../../kernel/src/drivers/i219/control.rs"]
mod control;
use control::Registers;
use std::{cell::Cell, cell::RefCell, collections::HashMap};

#[derive(Default)]
struct Fake {
    registers: RefCell<HashMap<u32, u32>>,
    elapsed: Cell<u64>,
    mdic_stall: bool,
    reset_stall: bool,
    link_down: bool,
    commands: RefCell<Vec<(u32, u16)>>,
}

impl Registers for Fake {
    fn read(&self, reg: u32) -> u32 {
        self.registers.borrow().get(&reg).copied().unwrap_or(0)
    }
    fn write(&self, reg: u32, mut val: u32) {
        let mut regs = self.registers.borrow_mut();
        if reg == 0 && val & (1 << 26) != 0 && !self.reset_stall {
            regs.insert(0xf00, 0);
            regs.insert(8, 1 << 9);
            regs.insert(0x5404, 0); // firmware did not reload RAR, use saved address
            val = 0;
        }
        if reg == 0x20 && !self.mdic_stall {
            assert_ne!(regs[&0xf00] & 32, 0);
            assert_eq!((val >> 21) & 31, 2);
            let index = (val >> 16) & 31;
            if val & (1 << 27) != 0 {
                val |= match index {
                    2 => 0x154,
                    3 => 0xa1,
                    9 => 0,
                    1 => 0x24,
                    _ => panic!(),
                };
            } else {
                self.commands.borrow_mut().push((index, val as u16));
                if index == 0 && !self.link_down {
                    regs.insert(8, 0x83);
                }
            }
            val |= 1 << 28;
        }
        regs.insert(reg, val);
    }
    fn now_us(&self) -> u64 {
        self.elapsed.get()
    }
    fn delay_us(&self, us: u32) -> control::Result<()> {
        self.elapsed.set(self.elapsed.get() + us as u64);
        Ok(())
    }
}

#[test]
fn reset_restores_firmware_mac_and_restarts_copper_autoneg() {
    let hw = Fake::default();
    hw.write(0x5b54, 64);
    hw.write(0x5400, 0x33221102);
    hw.write(0x5404, 0x80005544);
    assert_eq!(hw.reset(), Ok([2, 17, 34, 51, 68, 85]));
    assert_eq!(hw.read(0x5404), 0x80005544);
    assert_eq!(hw.read(0xd8), u32::MAX);
    assert_eq!(hw.negotiate(), Ok((1000, "full")));
    assert_eq!(*hw.commands.borrow(), [(4, 0x1e1), (9, 0x200), (0, 0x1200)]);
    assert_eq!(hw.read(0xf00) & 32, 0);
}

#[test]
fn firmware_ownership_and_reset_have_hard_limits() {
    let hw = Fake {
        reset_stall: true,
        ..Default::default()
    };
    assert_eq!(hw.reset(), Err("firmware blocks PHY reset"));
    assert_eq!(hw.elapsed.get(), 310_000);
    hw.write(0x5b54, 64);
    hw.write(0xf00, 32);
    assert_eq!(hw.reset(), Err("PHY busy"));
    assert_eq!(hw.read(0xf00), 32);
    hw.write(0xf00, 0);
    assert_eq!(hw.reset(), Err("MAC reset timeout"));
    assert_eq!(hw.elapsed.get(), 550_000);
}

#[test]
fn mdic_failure_releases_ownership_and_missing_cable_times_out() {
    let hw = Fake {
        mdic_stall: true,
        ..Default::default()
    };
    assert_eq!(hw.negotiate(), Err("MDIC timeout"));
    assert_eq!(hw.read(0xf00) & 32, 0);
    assert_eq!(hw.elapsed.get(), 30_050);
    let hw = Fake {
        link_down: true,
        ..Default::default()
    };
    assert!(hw.negotiate().unwrap_err().contains("timeout"));
    assert_eq!(hw.elapsed.get(), 4_000_300);
    assert_eq!(hw.read(0xf00) & 32, 0);
}
