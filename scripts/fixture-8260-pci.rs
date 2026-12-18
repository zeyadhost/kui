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

// Synthetic 8000 NVM, GET_CURRENT and a single permitted high primary.
// Exercise the section offsets and policy used by the real panel.
pub fn plan(
    log: &mut super::Log,
) -> super::Result<(super::regulatory::ChannelPlan, super::wire::Events)> {
    use alloc::vec;
    let mut rx = super::wire::Events::default();
    let mut reads = 0u8;
    let board = super::regulatory::BoardProfile::read(0x00330000, log, |req| {
        reads += 1;
        let offset = u16::from_le_bytes([req[4], req[5]]) as usize;
        let section = match req[2] {
            1 => {
                let mut sw = vec![0; 64];
                sw[..4].copy_from_slice(&0xe39u32.to_le_bytes());
                sw
            }
            3 => {
                let mut data = vec![0; 2576];
                data[..102].copy_from_slice(&0x109u16.to_le_bytes().repeat(51));
                data[2574] = 1;
                data
            }
            12 => vec![0, 0, 0, 0x21, 7, 0, 0, 0],
            _ => return Err("unexpected fixture NVM read"),
        };
        let data = &section[offset..section.len().min(offset + 64)];
        let mut reply = vec![0; 8];
        reply[..2].copy_from_slice(&req[4..6]);
        reply[2..4].copy_from_slice(&(data.len() as u16).to_le_bytes());
        // No type echo. Q0 supplies the request identity.
        reply.extend_from_slice(data);
        let slot = reads - 1;
        rx.expect_reply(0x88, slot)?;
        rx.pending = Some((0x88, slot));
        let mut page = ((4 + reply.len()) as u32).to_le_bytes().to_vec();
        page.extend([0x88, 0, slot, 0]);
        page.extend(reply);
        rx.page(&page)?;
        rx.reply.take().ok_or("missing fixture NVM response")
    })?;
    assert_eq!(reads, 1 + 41 + 1);
    let mut profile = vec![0; 16 + 51 * 4];
    profile[4..6].copy_from_slice(b"00");
    profile[7] = 7;
    profile[12] = 51;
    for slot in [0, 10, 15] {
        profile[16 + 4 * slot..20 + 4 * slot].copy_from_slice(&0x109u32.to_le_bytes());
    }
    // Model a boot-time CHUB notification beside the legacy Q0 reply.
    // A passive scan must still finish. A join gets a fresh GET_CURRENT.
    let mut notice = vec![0; 64];
    notice[..12].copy_from_slice(&[8, 0, 0, 0, 0xc9, 1, 0, 0x80, b'0', b'0', 7, 0]);
    let mut reply = ((4 + profile.len()) as u32).to_le_bytes().to_vec();
    reply.extend([0xc8, 0, reads, 0]);
    reply.extend(profile);
    rx.expect_reply(0xc8, reads)?;
    rx.pending = Some((0xc8, reads));
    let mut page = notice.clone();
    page.extend_from_slice(&reply);
    rx.page(&page)?;
    let plan = board.plan(rx.reply.take().as_deref(), false)?;
    rx.begin_scan(super::association::Band::High, &plan)?;
    rx.page(&notice)?;
    let mut done = [0; 24];
    done[0] = 20;
    done[4] = 0x0f;
    done[7] = 0x80;
    done[14] = 1;
    rx.page(&done)?;
    assert!(rx.complete && rx.needs_profile());
    rx.log_chub(log);
    rx.expect_reply(0xc8, reads + 1)?;
    rx.pending = Some((0xc8, reads + 1));
    reply[6] += 1;
    // Reproduce the Latitude's trailing CHUB on the same RX page as
    // the refresh reply. Preserve the log independently of authorization.
    reply.resize(reply.len().next_multiple_of(64), 0);
    notice[3] = 0xb8;
    reply.extend_from_slice(&notice);
    rx.page(&reply)?;
    let plan = rx.finish_join_refresh(&board, false)?;
    rx.log_chub(log);
    assert!(!rx.needs_profile());
    let cfg = super::wire::config([0; 6], &plan);
    assert_eq!(&cfg[36..40], &[1, 11, 40, 0]);
    assert_eq!((cfg[4], cfg[8]), (1, 2));
    Ok((plan, rx))
}
