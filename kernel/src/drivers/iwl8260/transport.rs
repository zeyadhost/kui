// SPDX-License-Identifier: MIT
//! Single-owner, polling 8000-series FH transport. Hardware constants and
//! command IDs are taken as interface facts, not imported driver code.
use super::{
    association::{self, Beacon, Exchange, Step},
    firmware::{Firmware, Image, Result},
    retry::Session,
    shutdown::{Readback, Shutdown, StopError},
    wire::{self, Events},
    wpa::{Credentials, DataKeys, Handshake},
    Log, Outcome, Output, Timer,
};
use crate::{drivers::pci::PciDevice, mm::phys_to_virt};
use alloc::{format, vec, vec::Vec};
use core::{
    ptr,
    sync::atomic::{fence, Ordering},
};
use zeroize::{Zeroize, Zeroizing};

// One page-aligned DMA32 arena. RX is 256 x 4K, RBDs are u32 addresses
// shifted by 8, status starts with a u16 closed index. Each TX queue has
// 256 x 128-byte TFDs. Q0 carries commands, Q1 auxiliary traffic, Q5 management.
const PAGE: usize = 4096;
const RBD: usize = 256 * PAGE;
const STATUS: usize = RBD + PAGE;
const TX: usize = STATUS + PAGE;
const SCHED: usize = TX + 16 * PAGE;
const KEEP: usize = SCHED + 8 * PAGE;
const CMD: usize = KEEP + PAGE;
const STAGE: usize = CMD + PAGE;
const CHUNK: usize = 128 * 1024;
const CSS: usize = STAGE + CHUNK;
// Q5 follows paging. One 2 KiB frame per TFD, enough for the 1500-byte MTU.
// Recycle a Q5 slot only after the corresponding TX completion.
const MGMT: usize = CSS + (1 + 5 * 8) * PAGE;
const FRAMES: usize = MGMT + 8 * PAGE;
pub const PAGES: usize = (FRAMES + 256 * association::SLOT_BYTES) / PAGE;

// Linux v6.12 iwl-csr.h CSR_INT*, CSR_GP_CNTRL and CSR_RESET;
// iwl-prph.h FH_UCODE_LOAD_STATUS, iwl-fh.h FH_RSCSR_CHNL0_WPTR.
const INT: u32 = 8;
const MASK: u32 = 12;
const FH: u32 = 16;
const RESET: u32 = 0x20;
const GP: u32 = 0x24;
const LOAD: u32 = 0x1af0;
const RX_WRITE: u32 = 0x1bc8;
const FH_TX: u32 = 1 << 27;

pub struct Radio {
    dev: PciDevice,
    #[cfg(feature = "lab-https")]
    pub(super) handoff: Option<Handoff>,
    #[cfg(feature = "lab-https")]
    ack_at: Option<u64>,
    timer: Timer,
    base: u64,
    dma: u32,
    rx: u8,
    tx: u8,
    events: Events,
    stage: &'static str,
    shutdown: Shutdown,
    dest: u32,
    size: usize,
}
impl Radio {
    pub fn new(dev: &PciDevice, timer: Timer, base: u64, dma: u32) -> Self {
        Self {
            dev: dev.clone(),
            #[cfg(feature = "lab-https")]
            handoff: None,
            #[cfg(feature = "lab-https")]
            ack_at: None,
            timer,
            base,
            dma,
            rx: 0,
            tx: 0,
            events: Events::default(),
            stage: "prepare",
            shutdown: Shutdown::default(),
            dest: 0,
            size: 0,
        }
    }
    fn read(&self, r: u32) -> u32 {
        unsafe { ptr::read_volatile((self.base + u64::from(r)) as *const u32) }
    }
    fn write(&self, r: u32, v: u32) {
        unsafe { ptr::write_volatile((self.base + u64::from(r)) as *mut u32, v) }
    }
    fn set(&self, r: u32, bits: u32) {
        self.write(r, self.read(r) | bits)
    }
    // OpenBSD if_iwm.c iwm_read_prph/iwm_write_prph: indirect 32-bit
    // access while MAC_ACCESS_REQ is held.
    fn peripheral(&self, reg: u32) -> u32 {
        self.write(0x448, (reg & 0xfffff) | 0x03000000);
        self.read(0x450)
    }
    fn program(&self, reg: u32, v: u32) {
        self.write(0x444, (reg & 0xfffff) | 0x03000000);
        self.write(0x44c, v)
    }
    fn address(&self, off: usize) -> u32 {
        self.dma + off as u32
    }
    fn mem(&self, off: usize) -> *mut u8 {
        phys_to_virt(self.address(off) as u64)
    }
    // Only copy into buffers owned by the host. The doorbells follow
    // a full fence; the target is coherent x86 with identity DMA.
    fn store(&self, off: usize, bytes: &[u8]) {
        debug_assert!(off + bytes.len() <= PAGES * PAGE);
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), self.mem(off), bytes.len()) }
    }
    fn closed(&self) -> u16 {
        unsafe { ptr::read_volatile(self.mem(STATUS).cast()) }
    }
    fn wait(&self, reg: u32, mask: u32, value: u32, us: u64, why: &'static str) -> Result<()> {
        self.timer.poll(us, why, || {
            let r = self.read(reg);
            if r == u32::MAX {
                return Err("MMIO unavailable");
            }
            Ok(r & mask == value)
        })
    }
    pub fn log_chub(&mut self, log: &mut Log) {
        self.events.log_chub(log);
    }
    pub fn report(&mut self, why: &str, log: &mut Log) {
        self.events.log_time_event(log);
        if let Some((kind, reason)) = self.events.disconnect {
            log(&format!("wifi: AP {kind} reason={reason}"));
        }
        log(&format!("wifi: {}: {why}", self.stage));
        if self.shutdown.failed() || !super::pci_reset::mapped(&self.dev) {
            return; // A failed reset may have removed the MMIO mapping.
        }
        if self.size != 0 {
            log(&format!(
                "wifi: firmware dst={:08x} len={}",
                self.dest, self.size
            ));
        }
        if let Some((id, slot)) = self.events.pending {
            log(&format!("wifi: pending cmd={id:#06x} Q0 slot={slot}"));
        }
        log(&format!(
            "wifi: IF={:08x} GP={:08x} RESET={:08x} INT={:08x} FH={:08x} FH_UCODE_LOAD_STATUS={:08x}",
            self.read(0),
            self.read(GP),
            self.read(RESET),
            self.read(INT),
            self.read(FH),
            self.read(LOAD)
        ));
        log(&format!(
            "wifi: rx={}/{} wp={:x} idle={:08x} service={:08x} last={:04x} rx_len={} PCI={:08x}",
            self.rx,
            self.closed(),
            self.read(RX_WRITE),
            self.read(0x1c44),
            self.read(0x1e20),
            self.events.last,
            self.events.last_len,
            self.dev.read32(4)
        ));
    }
    // OpenBSD if_iwm.c iwm_apm_stop. Always revoke PCI mastering even
    // on a timeout. The caller quarantines DMA pages if stop fails.
    pub fn stop(&mut self, log: &mut Log) -> core::result::Result<(), StopError> {
        super::pci_reset::trace(&self.dev, "pre-stop", log);
        let mut shutdown = core::mem::take(&mut self.shutdown);
        let result = shutdown.stop(
            || {
                if !super::pci_reset::mapped(&self.dev) {
                    return (Err("PCI state changed before stop"), u32::MAX);
                }
                self.write(MASK, 0);
                self.set(RESET, 1 << 9);
                let idle = self.wait(RESET, 1 << 8, 1 << 8, 100_000, "STOP_MASTER timeout");
                (idle, self.read(RESET))
            },
            || {
                // Write command only, leaving W1C status bits untouched.
                if self.dev.read32(0) == 0x24f38086 {
                    self.dev.write32(
                        4,
                        if super::pci_reset::mapped(&self.dev) {
                            0x402
                        } else {
                            0x400
                        },
                    );
                }
                Readback {
                    command_status: self.dev.read32(4),
                    id: self.dev.read32(0),
                }
            },
            || {
                if !super::pci_reset::mapped(&self.dev) {
                    return Err("PCI state changed before CSR reset".into());
                }
                let reset = self.read(RESET);
                self.write(RESET, 0x80);
                let delay = self.timer.delay(5000);
                fence(Ordering::SeqCst);
                let checked = super::pci_reset::after_stop(&self.dev, reset);
                super::pci_reset::trace(&self.dev, "post-stop", log);
                checked?;
                delay.map_err(StopError::Contained)
            },
        );
        self.shutdown = shutdown;
        if result.is_ok() {
            // Only after STOP_MASTER and PCI readback. Failed containment
            // must leave the DMA pages reserved and untouched.
            unsafe { core::slice::from_raw_parts_mut(self.mem(0), PAGES * PAGE) }.zeroize();
        }
        result
    }

    // OpenBSD if_iwm.c iwm_prepare_card_hw, iwm_start_hw, iwm_apm_init,
    // iwm_nic_config and 8000 step handling in iwm_attach.
    fn prepare(&mut self, rev: u32, l1: bool, phy: u32) -> Result<()> {
        self.stage = "prepare";
        self.set(0, 1 << 22);
        self.wait(0, 1 << 22, 1 << 22, 50_000, "NIC_READY timeout")?;
        self.set(0x88, 0x20);
        let reset = self.read(RESET);
        self.write(RESET, 0x80);
        self.timer.delay(5000)?;
        // Preparation also issues a CSR reset, before programming any rings.
        // A failure here still takes the outer stop/containment path.
        super::pci_reset::after_stop(&self.dev, reset).map_err(StopError::reason)?;
        self.write(MASK, 0);
        self.write(INT, u32::MAX);
        self.write(FH, u32::MAX);
        self.set(0x100, 1 << 23);
        self.set(0x240, 0xffff0000);
        self.set(0, 1 << 19);
        self.write(0x3c, (self.read(0x3c) & !2) | if l1 { 2 } else { 0 });
        self.set(GP, 4);
        self.wait(GP, 1, 1, 25_000, "MAC_CLOCK_READY timeout")?;
        self.set(GP, 8);
        self.timer.delay(2)?;
        self.wait(GP, 0x11, 1, 150_000, "MAC access timeout")?;
        if self.read(GP) & (1 << 27) == 0 {
            return Err("hardware RF kill");
        }
        self.program(0xa03030, self.peripheral(0xa03030) | 0x80000000);
        let step = if (self.peripheral(0xa200b0) >> 24) & 15 == 3 {
            2
        } else {
            rev & 3
        };
        let cfg =
            (step << 2) | ((phy & 3) << 10) | (((phy >> 2) & 3) << 14) | (((phy >> 4) & 3) << 12);
        self.write(0, (self.read(0) & !0xff0f) | cfg);
        self.rings()
    }
    // OpenBSD iwm_nic_rx_legacy_init, iwm_nic_tx_init; NetBSD
    // if_iwm.c iwm_nic_rx_init. This part uses FH, not the newer RFH.
    fn rings(&mut self) -> Result<()> {
        self.stage = "rings";
        self.write(0x1c00, 0);
        self.wait(0x1c44, 1 << 24, 1 << 24, 100_000, "RX idle timeout")?;
        for r in [0x1c08, 0x1c10, 0x1bcc, RX_WRITE] {
            self.write(r, 0)
        }
        for i in 0..256 {
            self.store(RBD + i * 4, &(self.address(i * PAGE) >> 8).to_le_bytes());
        }
        fence(Ordering::SeqCst);
        self.write(0x1bc4, self.address(RBD) >> 8);
        self.write(0x1bc0, self.address(STATUS) >> 4);
        self.write(0x1c00, 0x80801114);
        unsafe { ptr::write_volatile((self.base + 4) as *mut u8, 0x40) }
        self.write(RX_WRITE, 8);
        self.program(0xa02c10, 0);
        self.write(0x197c, self.address(KEEP) >> 4);
        self.write(0x19d0, self.address(TX) >> 8);
        self.write(0x19d4, self.address(TX + 8 * PAGE) >> 8);
        self.program(0xa02da8, self.peripheral(0xa02da8) | 0x40001);
        self.set(0xa8, 0x800fffff);
        self.write(0x5c, 2);
        self.write(0x5c, 4);
        self.write(INT, u32::MAX);
        self.write(MASK, FH_TX);
        self.write(0x5c, 2);
        self.write(0x5c, 2);
        super::pci_reset::enable_master(&self.dev)
    }
    fn healthy(&self) -> Result<()> {
        if self.read(INT) & 0x22000000 != 0 || self.read(FH) & 0x80000000 != 0 {
            return Err("firmware/DMA fault");
        }
        if self.read(GP) & (1 << 27) == 0 {
            return Err("RF kill");
        }
        Ok(())
    }

    // Linux v6.12 pcie/trans.c iwl_pcie_load_firmware_chunk_fh,
    // iwl_pcie_load_cpu_sections_8000; OpenBSD iwm_firmware_load_chunk.
    // Channel 9 copies to device SRAM. Never retry with a different address.
    fn chunk(&mut self, dst: u32, buf: &[u8]) -> Result<()> {
        self.dest = dst;
        self.size = buf.len();
        self.healthy()?;
        self.store(STAGE, buf);
        let extended = (0x40000..=0x57fff).contains(&dst);
        if extended {
            self.program(0xa01ff8, self.peripheral(0xa01ff8) | 1)
        }
        self.write(0x1e20, 0);
        self.write(0x19c8, dst);
        self.write(0x1948, self.address(STAGE));
        self.write(0x194c, buf.len() as u32);
        self.write(0x1e28, 0x101003);
        fence(Ordering::SeqCst);
        self.write(0x1e20, 0x80100000);
        self.timer.poll(1_000_000, "FH_TX timeout", || {
            self.healthy()?;
            Ok(self.read(INT) & FH_TX != 0)
        })?;
        self.write(FH, 3);
        self.write(INT, FH_TX);
        if extended {
            self.program(0xa01ff8, self.peripheral(0xa01ff8) & !1)
        }
        Ok(())
    }
    fn upload(&mut self, image: &Image) -> Result<()> {
        self.program(0x300c, 1 << 24);
        for (cpu, sections) in image.cpu.iter().enumerate() {
            self.stage = if cpu == 0 {
                "upload CPU1"
            } else {
                "upload CPU2"
            };
            for (index, (dst, data)) in sections.iter().enumerate() {
                for (part, buf) in data.chunks(CHUNK).enumerate() {
                    self.chunk(*dst + (part * CHUNK) as u32, buf)?;
                }
                self.set(LOAD, 1 << (index + 16 * cpu));
            }
            if cpu == 1 {
                self.write(MASK, 0xba00008b);
            }
            self.write(LOAD, if cpu == 0 { 0xffff } else { u32::MAX });
        }
        Ok(())
    }
    // OpenBSD if_iwm.c iwm_post_alive, iwm_enable_ac_txq and
    // if_iwmreg.h IWM_SCD_CONTEXT_MEM_LOWER_BOUND, IWM_SCD_QUEUE_*.
    fn scheduler(&self, base: u32) -> Result<()> {
        if base == 0
            || base & 3 != 0
            || base.checked_add(0x808).is_none()
            || base != self.peripheral(0xa02c00)
        {
            return Err("SCD address mismatch");
        }
        self.write(0x410, base + 0x600);
        for _ in (0x600..0x808).step_by(4) {
            self.write(0x418, 0)
        }
        self.program(0xa02c08, self.address(SCHED) >> 10);
        self.program(0xa02e44, 0);
        self.write(0x460, 0);
        self.program(0xa02d0c, 0x80000);
        self.program(0xa02e48, self.peripheral(0xa02e48) & !1);
        self.program(0xa02c68, 0);
        self.write(0x410, base + 0x604);
        self.write(0x418, 0x00400040);
        self.program(0xa02d0c, 0x017f001f);
        self.program(0xa02e54, self.peripheral(0xa02e54) | 1);
        self.program(0xa02c10, 0xff);
        for n in 0..8 {
            self.write(0x1d00 + n * 32, 0x80000008)
        }
        self.set(0x1e98, 2);
        Ok(())
    }

    // Bound the wait even when notifications arrive continuously. Consume
    // one completed page per poll, snapshot it before returning ownership.
    fn receive(
        &mut self,
        us: u64,
        why: &'static str,
        ready: impl Fn(&Events) -> bool,
    ) -> Result<()> {
        let timer = self.timer;
        timer.poll(us, why, || {
            self.healthy()?;
            if ready(&self.events) {
                return Ok(true);
            }
            self.poll_page()?;
            Ok(ready(&self.events))
        })
    }
    fn poll_page(&mut self) -> Result<()> {
        let closed = self.closed() & 0xfff;
        if closed >= 256 {
            return Err("invalid RX closed index");
        }
        if self.rx != closed as u8 {
            fence(Ordering::Acquire);
            let mut data = Zeroizing::new(vec![0u8; PAGE]);
            let page = self.mem(usize::from(self.rx) * PAGE);
            unsafe {
                ptr::copy_nonoverlapping(page, data.as_mut_ptr(), PAGE);
                ptr::write_bytes(page, 0, PAGE);
            }
            self.events.page(&data[..])?;
            // The ACK may precede the REQUEST's TX completion. Timestamp
            // its first verified reception, before any logging or TLS work.
            #[cfg(feature = "lab-https")]
            if self.ack_at.is_none()
                && self
                    .events
                    .data
                    .as_ref()
                    .and_then(|d| d.reply)
                    .is_some_and(|r| r.msg_type == super::ipv4::DHCP_ACK)
            {
                self.ack_at = Some(self.timer.now());
            }
            self.rx = self.rx.wrapping_add(1);
            fence(Ordering::SeqCst);
            self.write(RX_WRITE, wire::replenish(self.rx));
            self.write(FH, 0x40030000);
            self.write(INT, 0x90000009);
        }
        // Retire a live station only after consuming the complete RX page.
        self.events.check_policy()
    }
    fn command(&mut self, id: u16, data: &[u8]) -> Result<()> {
        let (bytes, tfd) = wire::command(id, self.tx, self.address(CMD), data)?;
        let bytes = Zeroizing::new(bytes);
        self.store(CMD, &bytes);
        self.store(TX + 128 * usize::from(self.tx), &tfd);
        self.events.pending = Some((id, self.tx));
        self.tx = self.tx.wrapping_add(1);
        fence(Ordering::SeqCst);
        self.write(0x460, u32::from(self.tx));
        self.receive(1_000_000, "command timeout", |e| e.pending.is_none())
    }
    fn capture_reply(&mut self, id: u16, data: &[u8]) -> Result<()> {
        self.events.expect_reply(id, self.tx)?;
        self.command(id, data)
    }
    fn command_reply(&mut self, id: u16, data: &[u8]) -> Result<Vec<u8>> {
        self.capture_reply(id, data)?;
        self.events.reply.take().ok_or("missing command reply")
    }

    fn boot(
        &mut self,
        image: &Image,
        rev: u32,
        l1: bool,
        phy: u32,
        label: &str,
        log: &mut Log,
    ) -> Result<()> {
        self.prepare(rev, l1, phy)?;
        log(&format!(
            "wifi: {label} GP={:08x} DMA={:08x} sections={}/{}",
            self.read(GP),
            self.dma,
            image.cpu[0].len(),
            image.cpu[1].len()
        ));
        self.upload(image)?;
        self.dest = 0;
        self.size = 0;
        self.stage = "ALIVE";
        // iwl_pcie_load_cpu_sections_8000 writes the section bits, then
        // 0x0000ffff for CPU1 and 0xffffffff for both. ALIVE is separate.
        log(&format!(
            "wifi: {label} FH_UCODE_LOAD_STATUS={:08x} (section mask, expected ffffffff)",
            self.read(LOAD)
        ));
        self.receive(2_000_000, "ALIVE timeout", |e| e.boot.is_some())?;
        let alive = self.events.boot.take().ok_or("missing ALIVE")?;
        log(&format!(
            "wifi: {label} ALIVE cafe LMAC={}.{:08x} SCD={:08x}",
            alive.major, alive.minor, alive.scd
        ));
        self.stage = "scheduler";
        self.scheduler(alive.scd)
    }
    fn phy(&mut self, phy: u32, image: &Image) -> Result<()> {
        let mut payload = [0; 12];
        payload[..4].copy_from_slice(&phy.to_le_bytes());
        payload[4..].copy_from_slice(image.calibration);
        self.command(0x6a, &payload)
    }

    // OpenBSD if_iwm.c iwm_run_init_mvm_ucode, iwm_init_hw,
    // iwm_send_phy_db_data, iwm_send_bt_init_conf and iwm_send_dqa_cmd.
    // INIT calibration and REGULAR are separate images, never retries.
    pub fn run(
        &mut self,
        fw: &Firmware,
        rev: u32,
        l1: bool,
        operation: super::Operation,
        output: &mut Output,
    ) -> Result<Outcome> {
        let log = &mut |s: &str| output(s, None);
        let (input, keys, scan_only, selected) = match operation {
            super::Operation::Boot(mut session) => {
                self.stage = "local WPA2 input";
                let keys = session
                    .as_deref_mut()
                    .map(|s| s.read(self.timer, log))
                    .transpose()?;
                (session, keys, false, None)
            }
            #[cfg(feature = "lab-https")]
            super::Operation::Scan => (None, None, true, None),
            #[cfg(feature = "lab-https")]
            super::Operation::Join(keys, selected) => (None, Some(keys), false, Some(selected)),
        };
        self.boot(&fw.init, rev, l1, fw.phy, "INIT", log)?;
        self.stage = "read NVM";
        let board = super::regulatory::BoardProfile::read(fw.phy, log, |request| {
            self.command_reply(0x88, request)
        })?;
        let phy =
            (fw.phy & !0x00ff_0000) | (u32::from(board.tx) << 16) | (u32::from(board.rx) << 20);
        self.stage = "calibrate";
        self.command(0x98, &u32::from(board.tx).to_le_bytes())?;
        self.phy(phy, &fw.init)?;
        self.receive(3_000_000, "INIT_COMPLETE timeout", |e| e.init_done)?;
        let mut db: Vec<_> = core::mem::take(&mut self.events.calibration);
        if db.is_empty() {
            return Err("no PHY calibration");
        }
        db.sort_by_key(|row| {
            (
                row[0],
                if row[0] >= 4 {
                    row.get(4).copied().unwrap_or(0)
                } else {
                    0
                },
            )
        });
        log(&format!("wifi: INIT_COMPLETE {} PHY records", db.len()));
        self.stage = "stop INIT";
        self.stop(log).map_err(StopError::reason)?;

        self.rx = 0;
        self.tx = 0;
        self.log_chub(log);
        self.events = Events::default();
        self.boot(&fw.runtime, rev, l1, fw.phy, "REGULAR", log)?;
        self.stage = "paging";
        self.store(CSS, fw.runtime.pages[0]);
        self.store(CSS + PAGE, fw.runtime.pages[1]);
        self.command(0x14f, &wire::paging(self.address(CSS)))?;
        self.stage = "runtime PHY";
        self.command(0x98, &u32::from(board.tx).to_le_bytes())?;
        for row in db {
            self.command(0x6c, &row)?
        }
        self.phy(phy, &fw.runtime)?;
        self.command(0x9b, &[3, 0, 0, 0, 16, 0, 0, 0])?;
        self.stage = "DQA";
        self.command(0x500, &[0; 4])?;
        self.write(0x460, 0x100);
        self.command(0x1d, &wire::AUX_QUEUE)?;
        self.command(0x18, &wire::aux())?;
        self.stage = "channel policy";
        if board.lar && !fw.supports_mcc() {
            return Err("unsupported LAR firmware profile");
        }
        let plan = self.channel_plan(&board, log)?;
        self.scan(output, keys, input, scan_only, selected, &board, plan)
    }

    fn channel_plan(
        &mut self,
        board: &super::regulatory::BoardProfile,
        log: &mut Log,
    ) -> Result<super::regulatory::ChannelPlan> {
        let profile = if board.lar {
            Some(self.command_reply(0xc8, &super::regulatory::mcc_request())?)
        } else {
            None
        };
        let plan = board.plan(
            profile.as_deref(),
            crate::boot_argument(b"wifi-indoor=confirmed"),
        )?;
        log(&format!("wifi: {}", plan.summary()));
        Ok(plan)
    }
    fn scan(
        &mut self,
        output: &mut Output,
        keys: Option<Credentials>,
        input: Option<&mut Session>,
        scan_only: bool,
        selected: Option<super::survey::Identity>,
        board: &super::regulatory::BoardProfile,
        mut plan: super::regulatory::ChannelPlan,
    ) -> Result<Outcome> {
        self.stage = "scan config";
        // OpenBSD if_iwm.c IWM_WFMP_MAC_ADDR_0/1 fallback byte order.
        let [a, b, c, d] = self.peripheral(0xa03080).to_be_bytes();
        let [e, f] = (self.peripheral(0xa03084) as u16).to_be_bytes();
        let mac = [a, b, c, d, e, f];
        if a & 1 != 0 || mac == [0; 6] {
            return Err("no valid WFMP address");
        }
        self.command(0x10c, &wire::config(mac, &plan))?;
        if let Some(k) = &keys {
            self.events.survey = super::survey::Survey::for_network(&k.ssid).select(selected);
        }
        for band in association::Band::ALL {
            let channels: Vec<_> = plan.channels(band).collect();
            if channels.is_empty() {
                continue;
            }
            self.stage = match band {
                association::Band::Low => "2.4 GHz passive scan",
                association::Band::High => "5 GHz passive scan",
            };
            output(
                &format!("wifi: {} channels {:?}", self.stage, channels),
                None,
            );
            self.events.begin_scan(band, &plan)?;
            self.command(0x10d, &wire::scan(band, &plan))?;
            self.receive(5_000_000, "scan completion timeout", |e| e.complete)?;
        }
        #[cfg(feature = "lab-https")]
        if crate::wifi_desktop() {
            super::desktop::scanned(self.events.survey.snapshot());
        }
        if scan_only {
            self.events.survey.report(output);
            return Ok(Outcome::Complete);
        }
        self.stage = "network selection";
        let mut ap = core::mem::take(&mut self.events.survey).finish(output)?;
        let log = &mut |s: &str| output(s, None);
        // One deferred GET_CURRENT, outside RX and only on a join.
        // Do not reuse the authorization cached when this beacon arrived.
        if self.events.needs_profile() && board.lar {
            self.stage = "pre-join MCC refresh";
            self.log_chub(log);
            log("wifi: refreshing MCC before join");
            self.capture_reply(0xc8, &super::regulatory::mcc_request())?;
            plan = self
                .events
                .finish_join_refresh(board, crate::boot_argument(b"wifi-indoor=confirmed"))?;
            log(&format!("wifi: {}", plan.summary()));
            self.log_chub(log);
        }
        self.events.arm_station(&mut ap, &plan)?;
        let channel = plan
            .get(ap.channel)
            .filter(|c| c.may_join)
            .ok_or("selected channel no longer permitted")?;
        log(&format!(
            "wifi: scan complete, selected channel={} RSSI={} dBm ({} GHz) 20 MHz limits={:?}",
            ap.channel,
            ap.dbm,
            if ap.band == association::Band::High {
                "5"
            } else {
                "2.4"
            },
            channel.tx_limit_source
        ));
        self.associate(mac, &ap, output, keys, input)
    }

    fn setup(&mut self, id: u16, data: &[u8], log: &mut Log) -> Result<()> {
        let slot = self.tx;
        let result = self.command(id, data);
        if result.is_err() || id == 0x29 {
            association::log_setup(id, slot, data, log);
        }
        result
    }

    // OpenBSD iwm_auth, iwm_enable_txq and FreeBSD iwm_auth. One
    // non-aggregating queue. Install the data keys only after M4 TX.
    fn associate(
        &mut self,
        mac: [u8; 6],
        ap: &Beacon,
        output: &mut Output,
        keys: Option<Credentials>,
        input: Option<&mut Session>,
    ) -> Result<Outcome> {
        let log = &mut |s: &str| output(s, None);
        let q = u32::from(association::QUEUE);
        self.stage = "PHY context";
        log("wifi: adding PHY and MAC contexts, binding and station");
        self.setup(0x08, &ap.phy(), log)?;
        self.stage = "MAC context";
        self.setup(0x28, &ap.mac(mac), log)?;
        self.stage = "binding";
        self.setup(0x2b, &association::binding(), log)?;
        self.stage = "management queue";
        self.write(0x19d0 + 4 * q, self.address(MGMT) >> 8);
        self.write(0x460, q << 8);
        self.setup(0x1d, &association::QUEUE_CFG, log)?;
        self.stage = "add AP station";
        self.setup(0x18, &ap.station(), log)?;
        self.stage = "association time event";
        self.setup(0x29, &association::session(), log)?;
        self.events.log_time_event(log);
        self.receive(500_000, "START notification timeout", |e| e.session_active)?;
        self.events.log_time_event(log);
        log(&format!(
            "wifi: TE START confirmed, Q{q} ready, management rate={} x 500 kb/s",
            ap.rate()
        ));
        self.exchange(mac, ap, Step::Auth, log)?;
        if keys.is_some() {
            self.events.keys = Some(wire::KeyEvents::new(ap, mac));
        }
        let aid = self.exchange(mac, ap, Step::Assoc, log)?;
        if let Some(keys) = keys {
            self.stage = "associated MAC";
            self.setup(0x28, &ap.associated_mac(mac, aid)?, log)?;
            let data_keys = match self.handshake(mac, ap, keys, log) {
                Ok(keys) => keys,
                Err(why) => return Ok(Outcome::HandshakeFailed(why)),
            };
            let result = self.dhcp(mac, ap, data_keys, output, input);
            if let Err(why) = result {
                // Expiry ends this probe. Never offer a replay of the exchange.
                if matches!(why, super::ccmp::LEASE_EXPIRED | super::ccmp::NO_DURATION) {
                    return Err(why);
                }
                if crate::boot_argument(b"wifi-gateway=pair")
                    || crate::boot_argument(b"intel-wifi=desktop")
                {
                    return Ok(Outcome::NetworkFailed(why));
                }
                return Err(why);
            }
        } else {
            log("wifi: observed matching association response with status 0, stopping");
        }
        Ok(Outcome::Complete)
    }

    fn exchange(&mut self, mac: [u8; 6], ap: &Beacon, step: Step, log: &mut Log) -> Result<u16> {
        self.stage = step.label();
        for attempt in 1..=2 {
            if step == Step::Auth {
                log(&format!("wifi: auth attempt {attempt}/2"));
            }
            match self.exchange_once(mac, ap, step, log) {
                Err(why @ "matching response timeout") => {
                    log(&format!(
                        "wifi: {}: {why}, {} (RX MPDUs={})",
                        step.label(),
                        self.events.timeout_detail(),
                        self.events.exchange_frames
                    ));
                    // Transaction 2 carries no per-request ID. A late reply
                    // can complete this same Open System exchange. Require
                    // the new TX completion and the same AP/channel checks.
                    if !self.events.retry_auth(step, why) {
                        return Err(why);
                    }
                }
                result => return result,
            }
        }
        Err("matching response timeout")
    }

    fn exchange_once(
        &mut self,
        mac: [u8; 6],
        ap: &Beacon,
        step: Step,
        log: &mut Log,
    ) -> Result<u16> {
        let slot = usize::from(step.slot());
        let offset = FRAMES + slot * association::SLOT_BYTES;
        let tx = ap.tx(mac, step, self.address(offset))?;
        self.events.begin_exchange(Exchange::new(step, mac, ap));
        match step {
            Step::Auth => log("wifi: auth TX Open System algorithm=0 transaction=1 status=0"),
            Step::Assoc => log(&format!(
                "wifi: assoc TX rates={:02x?} (500 kb/s, high bit basic) HT={}",
                ap.rates,
                if ap.ht {
                    "20 MHz caps=0000 MCS0-7"
                } else {
                    "none"
                }
            )),
        }
        self.submit(slot, &tx)?;
        // A matching reply can precede the firmware TX completion on the RX ring.
        self.receive(400_000, "TX completion timeout", |e| {
            e.exchange.as_ref().is_some_and(|x| x.tx.is_some())
        })?;
        let code = self
            .events
            .exchange
            .as_ref()
            .and_then(|x| x.tx)
            .ok_or("missing TX status")?;
        log(&format!("wifi: {} TX status={code:#04x}", step.label()));
        if !matches!(code, 1 | 2) {
            return Err("management TX failed");
        }
        self.receive(500_000, "matching response timeout", |e| {
            e.exchange.as_ref().is_some_and(|x| x.response.is_some())
        })?;
        let reply = self
            .events
            .exchange
            .take()
            .and_then(|x| x.response)
            .ok_or("missing matching reply")?;
        match step {
            Step::Auth => log(&format!(
                "wifi: auth RX Open System transaction=2 status={}",
                reply.status
            )),
            Step::Assoc => log(&format!(
                "wifi: assoc RX status={} AID={}",
                reply.status, reply.aid
            )),
        }
        reply.validate(step)?;
        Ok(reply.aid)
    }

    fn submit(&self, slot: usize, tx: &association::Tx) -> Result<()> {
        self.events.check_tx()?;
        let offset = FRAMES + slot * association::SLOT_BYTES;
        self.store(offset, &tx.cmd);
        let slot = self.events.queue_slot(slot as u8);
        self.store(offset + 2, &[slot]);
        let slot = usize::from(slot);
        self.store(MGMT + slot * 128, &tx.tfd);
        // iwlagn_scd_bc_tbl: 256 LE16 entries plus the first 64 mirrored.
        let count = SCHED + 2 * (320 * usize::from(association::QUEUE) + slot);
        self.store(count, &tx.count);
        if slot < 64 {
            self.store(count + 512, &tx.count);
        }
        fence(Ordering::SeqCst);
        self.write(
            0x460,
            (u32::from(association::QUEUE) << 8) | u32::from((slot as u8).wrapping_add(1)),
        );
        Ok(())
    }

    fn handshake(
        &mut self,
        mac: [u8; 6],
        ap: &Beacon,
        keys: Credentials,
        log: &mut Log,
    ) -> Result<DataKeys> {
        let mut session = Handshake::new(ap.bssid, mac, &ap.rsne, keys)?;
        for (slot, message, timeout) in [(2u8, 2, "M1 timeout"), (3, 4, "M3 timeout")] {
            self.stage = "WPA2";
            self.receive(700_000, timeout, |e| {
                e.keys.as_ref().is_some_and(|k| k.body.is_some())
            })?;
            let events = self.events.keys.as_mut().ok_or("EAPOL state")?;
            let body = events.body.take().ok_or("missing EAPOL-Key")?;
            let reply = session.reply(&body, log)?;
            let count = u64::from_be_bytes(reply[9..17].try_into().unwrap());
            events.slot = Some(slot);
            events.status = None;
            let offset = FRAMES + usize::from(slot) * association::SLOT_BYTES;
            let tx = ap.key_tx(mac, slot, &reply, self.address(offset))?;
            if !self.events.session_active {
                return Err("session ended before EAPOL TX");
            }
            let field = if message == 2 { "RSNE" } else { "none" };
            log(&format!(
                "wifi: EAPOL M{message} TX replay={count} MIC computed data={field}"
            ));
            self.submit(usize::from(slot), &tx)?;
            self.receive(400_000, "EAPOL TX timeout", |e| {
                e.keys.as_ref().is_some_and(|k| k.status.is_some())
            })?;
            let status = self
                .events
                .keys
                .as_ref()
                .and_then(|k| k.status)
                .ok_or("missing EAPOL TX status")?;
            log(&format!("wifi: EAPOL M{message} TX status={status:#04x}"));
            if !matches!(status, 1 | 2) {
                return Err("EAPOL TX failed");
            }
        }
        log("wifi: M3 verified, M4 transmitted. AP acceptance not yet confirmed.");
        session.into_data_keys()
    }

    fn dhcp(
        &mut self,
        mac: [u8; 6],
        ap: &Beacon,
        keys: DataKeys,
        output: &mut Output,
        input: Option<&mut Session>,
    ) -> Result<()> {
        #[cfg(not(feature = "lab-https"))]
        let _ = input;
        let log = &mut |s: &str| output(s, None);
        use super::ccmp;
        use core::arch::x86_64::_rdrand32_step;
        // The prompt already checked RDRAND support. Do not reuse any
        // nonce or key bytes for the public DHCP transaction identifier.
        let mut xid = 0;
        if !(0..10).any(|_| unsafe { _rdrand32_step(&mut xid) == 1 }) {
            return Err("DHCP transaction randomness unavailable");
        }
        self.events.keys = None;
        for (group, stage) in [(false, "CCMP pairwise"), (true, "CCMP group")] {
            self.stage = stage;
            // Never send key commands through setup payload diagnostics.
            self.command(0x17, &ccmp::install(&keys, group)[..])?;
            log(&format!("wifi: {stage} installed (command status=1)"));
        }
        self.stage = "multicast filter";
        self.command(0xd0, &ccmp::multicast(ap))?;
        self.events.data = Some(ccmp::Probe::new(ap, mac, xid, &keys));
        let start = self.timer.now();
        ccmp::acquire(xid, |slot, stage, attempt, wait| {
            self.stage = stage;
            log(&format!(
                "wifi: {stage} {attempt}/2 wait={} ms",
                wait / 1000
            ));
            let offset = FRAMES + usize::from(slot) * association::SLOT_BYTES;
            let addr = self.address(offset);
            let data = self.events.data.as_mut().ok_or("DHCP state")?;
            if stage == "DHCP DISCOVER" && attempt == 2 {
                data.discover_secs =
                    (self.timer.now().wrapping_sub(start) / self.timer.0 / 1_000_000) as u16;
            }
            let tx = data.transmit(ap, &keys, slot, addr)?;
            let reply_mode = if data.request_unicast {
                "unicast"
            } else {
                "broadcast"
            };
            log(&format!(
                "wifi: DHCP TX data ToDS CCMP pairwise keyid=0 UDP68->67 reply={reply_mode}"
            ));
            self.submit(usize::from(slot), &tx)?;
            drop(tx);
            self.receive(400_000, "CCMP TX timeout", |e| {
                e.data.as_ref().is_some_and(|d| d.status.is_some())
            })?;
            let code = self
                .events
                .data
                .as_ref()
                .and_then(|d| d.status)
                .ok_or("missing CCMP completion")?;
            log(&format!("wifi: {stage} CCMP TX status={code:#04x}"));
            if !matches!(code, 1 | 2) {
                return Err("CCMP TX failed");
            }
            let result = self.receive(wait, "DHCP wait elapsed", |e| {
                e.data.as_ref().is_some_and(|d| d.reply.is_some())
            });
            self.events.log_time_event(log);
            let data = self.events.data.as_ref().ok_or("DHCP state")?;
            let rx = &data.rx;
            log(&format!(
                "wifi: {stage} RX frames={} EAPOL={} CCMP={} IPv4={} UDP67->68={}",
                rx.frames, rx.eapol, rx.verified, rx.ipv4, rx.replies
            ));
            let elapsed = self.timer.now().wrapping_sub(start) / self.timer.0 / 1000;
            log(&format!(
                "wifi: DHCP +{elapsed} ms drops PHY={} decrypt={} MIC={} PN={} IPv4={} UDP={} DHCP={}",
                rx.missing_phy, rx.decrypt, rx.integrity, rx.replay, rx.ip_drop, rx.udp_drop, rx.dhcp_drop
            ));
            log(&format!(
                "wifi: RX last FC={:04x} keyid={:?} QoS={} A-MSDU={} bad-IV={} pair-PN-drop={}",
                rx.last_fc, rx.last_key_id, rx.qos, rx.amsdu, rx.bad_iv, rx.replay_pairwise
            ));
            log(&format!(
                "wifi: verified pair={} group={} ARP={} IPv6={} other-IP={} other-UDP={}",
                rx.pairwise,
                rx.verified.saturating_sub(rx.pairwise),
                rx.arp,
                rx.ipv6,
                rx.other_ip,
                rx.other_udp
            ));
            if result == Err("DHCP wait elapsed") {
                return Ok(None);
            }
            result?;
            let reply = data.reply.ok_or("missing DHCP reply")?;
            match reply.msg_type {
                super::ipv4::DHCP_OFFER => log("wifi: CCMP RX DHCP OFFER verified"),
                super::ipv4::DHCP_ACK => {
                    let [a, b, c, d] = reply.yiaddr;
                    log(&format!(
                        "wifi: CCMP RX DHCP ACK verified, address {a}.{b}.{c}.{d}"
                    ));
                }
                _ => log("wifi: CCMP RX DHCP NAK verified"),
            }
            Ok(Some(reply.msg_type))
        })?;
        #[cfg(feature = "lab-https")]
        if crate::wifi_desktop() {
            self.stage = "desktop handoff";
            let data = self.events.data.as_mut().ok_or("missing CCMP state")?;
            let lease = data.start_desktop()?;
            self.handoff = Some(Handoff {
                mac,
                ap: ap.clone(),
                keys,
                lease,
                start: self.ack_at.ok_or("missing DHCP ACK time")?,
            });
            return Ok(());
        }
        #[cfg(feature = "lab-https")]
        if crate::boot_argument(b"wifi-https=check")
            || crate::boot_argument(b"wifi-log=online")
            || crate::monid::enabled()
            || crate::boot_argument(b"wifi-gateway=pair")
        {
            self.stage = "HTTPS";
            let lease = self
                .events
                .data
                .as_mut()
                .unwrap()
                .start_link(crate::boot_argument(b"wifi-gateway=pair"))?;
            let timer = self.timer;
            let ack_at = self.ack_at.ok_or("missing DHCP ACK time")?;
            let mut link = Station {
                radio: self,
                ap,
                keys: &keys,
            };
            if crate::boot_argument(b"wifi-gateway=pair") {
                return super::gateway::run(&mut link, mac, lease, timer, ack_at, output);
            }
            if crate::monid::enabled() {
                super::monid::run(
                    &mut link,
                    mac,
                    lease,
                    input.and_then(|s| s.monid.take()),
                    log,
                );
            } else if crate::boot_argument(b"wifi-log=online") {
                let vault = input.and_then(|s| s.vault.take());
                super::https::upload(&mut link, mac, lease, vault, log);
            } else {
                super::https::check(&mut link, mac, lease, log)?;
            }
        }
        Ok(())
    }
}

#[cfg(feature = "lab-https")]
struct Station<'a> {
    radio: &'a mut Radio,
    ap: &'a Beacon,
    keys: &'a DataKeys,
}
#[cfg(feature = "lab-https")]
impl super::https::Link for Station<'_> {
    fn send(&mut self, frame: &[u8], deadline: super::timing::HttpsDeadline) -> Result<()> {
        let r = &mut self.radio;
        let slot = r.events.data.as_ref().unwrap().next_slot()? as usize;
        let addr = r.address(FRAMES + slot * association::SLOT_BYTES);
        let tx = r
            .events
            .data
            .as_mut()
            .unwrap()
            .ethernet(self.ap, self.keys, addr, frame)?;
        deadline.elapsed_us(r.timer.now())?;
        r.submit(slot, &tx)?;
        drop(tx);
        let (wait, reason) = deadline.tx_wait(r.timer.now())?;
        r.receive(wait, reason, |e| e.data.as_ref().unwrap().status.is_some())?;
        deadline.elapsed_us(r.timer.now())?;
        match r.events.data.as_ref().unwrap().status {
            Some(1 | 2) => Ok(()),
            _ => Err("CCMP TX failed"),
        }
    }
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.radio.healthy()?;
        self.radio.poll_page()?;
        let Some(f) = self
            .radio
            .events
            .data
            .as_mut()
            .unwrap()
            .incoming
            .pop_front()
        else {
            return Ok(0);
        };
        buf.get_mut(..f.len())
            .ok_or("short Ethernet receive buffer")?
            .copy_from_slice(&f);
        Ok(f.len())
    }
}

#[cfg(feature = "lab-https")]
pub(super) struct Handoff {
    pub mac: [u8; 6],
    pub lease: super::ipv4::DhcpMessage,
    ap: Beacon,
    keys: DataKeys,
    start: u64,
}

#[cfg(feature = "lab-https")]
impl Handoff {
    pub(super) fn network(&self) -> super::survey::Row {
        super::survey::Row::associated(&self.ap)
    }
}

#[cfg(feature = "lab-https")]
pub(super) struct Connected {
    pub radio: Radio,
    pub link: Handoff,
}

#[cfg(feature = "lab-https")]
impl Connected {
    fn station(&mut self) -> Result<Station<'_>> {
        let elapsed = self.radio.timer.now().wrapping_sub(self.link.start) / self.radio.timer.0;
        super::ccmp::lease_remaining_us(&self.link.lease, elapsed)?;
        Ok(Station {
            radio: &mut self.radio,
            ap: &self.link.ap,
            keys: &self.link.keys,
        })
    }
}

#[cfg(feature = "lab-https")]
impl super::desktop::Device for Connected {
    fn send(&mut self, frame: &[u8]) -> Result<()> {
        use super::https::Link;
        let timer = self.radio.timer;
        self.station()?
            .send(
                frame,
                super::timing::HttpsDeadline {
                    start: timer.now(),
                    ticks_per_us: timer.0,
                    limit_us: 400_000,
                },
            )
            .map_err(|why| {
                if why == "HTTPS boot deadline" {
                    "CCMP TX timeout"
                } else {
                    why
                }
            })
    }
    fn recv(&mut self, frame: &mut [u8]) -> Result<usize> {
        use super::https::Link;
        let mut station = self.station()?;
        // The first page often contains PHY metadata only. Drain through
        // the matching MPDU without spinning indefinitely under load.
        for _ in 0..16 {
            let n = station.recv(frame)?;
            if n != 0 || station.radio.closed() & 0xfff == u16::from(station.radio.rx) {
                return Ok(n);
            }
        }
        Ok(0)
    }
    fn stop(&mut self) -> core::result::Result<(), StopError> {
        self.radio.log_chub(&mut super::desktop::record_chub);
        if let Some((kind, reason)) = self.radio.events.disconnect {
            crate::serial_println!("wifi: desktop {kind} reason={reason}");
        }
        self.radio
            .stop(&mut |line| crate::serial_println!("{line}"))?;
        crate::mm::pmm::free_contiguous(self.radio.dma as u64, PAGES);
        Ok(())
    }
}
