//! Meteor Lake GuC boot and first-submission execution path. Everything here
//! is opt-in through kernel command-line flags; none of it runs by default.
//!
//! The sequence mirrors upstream xe behavior for Xe-LPG, reduced to the
//! smallest honest path: forcewake, PAT, GGTT hole allocation with readback
//! verification, firmware DMA load, CT channel setup, one kernel context on
//! the copy engine, and a batch whose stores are verified byte-exact by the
//! CPU afterwards.
use super::{ads, bootseq, firmware, ggtt, hxg, lrc, mi, regs, wopcm::Wopcm};
use crate::{arch::pic_pit, mm::paging, mm::pmm, serial_println};
use alloc::vec::Vec;
use core::sync::atomic::{fence, Ordering};

const PAGE: usize = 4096;

/// Compressed scan context carried in the failure line itself: the boot
/// console shows only a handful of lines, so the numbers that decode a
/// hole exhaustion must ride inside the error.
#[derive(Clone, Copy, Debug)]
pub struct HoleFailure {
    pub object: &'static str,
    pub need_pages: usize,
    pub allocatable: u32,
    pub longest_run: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Fail {
    ForcewakeTimeout,
    MmioDead,
    ScanShort,
    NoHole(HoleFailure),
    NoMemory(&'static str),
    GgttWriteback(&'static str),
    ResetTimeout,
    ResetState,
    DmaTimeout,
    LoadFailed(u32),
    LoadTimeout(u32),
    MmioReplyTimeout,
    MmioReplyFailure(u32),
    MmioReplyProtocol(u32),
    CtBroken(u32),
    CtSpace,
    CtNoResponse(u16),
    CtFailure(u16, u32),
    ModeSetTimeout,
    ProofTimeout,
    ProofMismatch,
    Layout,
}

struct Mmio {
    base: u64,
}

impl Mmio {
    fn read(&self, offset: u64) -> u32 {
        unsafe { core::ptr::read_volatile((self.base + offset) as *const u32) }
    }

    fn write(&self, offset: u64, value: u32) {
        unsafe { core::ptr::write_volatile((self.base + offset) as *mut u32, value) }
    }

    fn read64(&self, offset: u64) -> u64 {
        unsafe { core::ptr::read_volatile((self.base + offset) as *const u64) }
    }

    fn write64(&self, offset: u64, value: u64) {
        unsafe { core::ptr::write_volatile((self.base + offset) as *mut u64, value) }
    }

    fn ggtt_read(&self, index: u32) -> u64 {
        self.read64(ggtt::TABLE_OFFSET + u64::from(index) * 8)
    }

    fn ggtt_write(&self, index: u32, value: u64) {
        self.write64(ggtt::TABLE_OFFSET + u64::from(index) * 8, value)
    }
}

struct MmioTable<'a> {
    mmio: &'a Mmio,
}

impl<'a> ggtt::EntryTable for MmioTable<'a> {
    fn read(&mut self, index: u32) -> Option<u64> {
        Some(self.mmio.ggtt_read(index))
    }

    fn write(&mut self, index: u32, value: u64) -> bool {
        self.mmio.ggtt_write(index, value);
        true
    }
}

/// One GGTT-mapped object: scattered zeroed physical pages behind a
/// contiguous GGTT window. Nothing here is ever freed; bring-up allocations
/// last for the whole boot.
#[derive(Clone)]
struct Object {
    pages: Vec<u64>,
    ggtt: u32,
}

impl Object {
    /// Copy bytes into the object across page boundaries.
    fn write_bytes(&self, offset: usize, data: &[u8]) {
        let mut written = 0usize;
        while written < data.len() {
            let at = offset + written;
            let page = at / PAGE;
            let within = at % PAGE;
            let chunk = (PAGE - within).min(data.len() - written);
            unsafe {
                let dst = crate::mm::phys_to_virt(self.pages[page]).add(within);
                core::ptr::copy_nonoverlapping(data.as_ptr().add(written), dst, chunk);
            }
            written += chunk;
        }
    }

    fn read_bytes(&self, offset: usize, out: &mut [u8]) {
        let mut done = 0usize;
        while done < out.len() {
            let at = offset + done;
            let page = at / PAGE;
            let within = at % PAGE;
            let chunk = (PAGE - within).min(out.len() - done);
            unsafe {
                let src = crate::mm::phys_to_virt(self.pages[page]).add(within) as *const u8;
                core::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(done), chunk);
            }
            done += chunk;
        }
    }

    fn write32(&self, byte_offset: usize, value: u32) {
        let page = byte_offset / PAGE;
        let within = byte_offset % PAGE;
        unsafe {
            core::ptr::write_volatile(
                crate::mm::phys_to_virt(self.pages[page]).add(within) as *mut u32,
                value,
            );
        }
    }

    fn read32(&self, byte_offset: usize) -> u32 {
        let page = byte_offset / PAGE;
        let within = byte_offset % PAGE;
        unsafe {
            core::ptr::read_volatile(
                crate::mm::phys_to_virt(self.pages[page]).add(within) as *const u32
            )
        }
    }

    fn zero_range(&self, offset: usize, bytes: usize) {
        let mut done = 0usize;
        while done < bytes {
            let at = offset + done;
            let page = at / PAGE;
            let within = at % PAGE;
            let chunk = (PAGE - within).min(bytes - done);
            unsafe {
                let dst = crate::mm::phys_to_virt(self.pages[page]).add(within);
                core::ptr::write_bytes(dst, 0, chunk);
            }
            done += chunk;
        }
    }
}

fn log(msg: &str) {
    serial_println!("[intel-gpu] {}", msg);
    super::evidence_push(alloc::string::String::from(msg));
}

macro_rules! logf {
    ($($arg:tt)*) => {{
        let line = alloc::format!($($arg)*);
        serial_println!("[intel-gpu] {}", line);
        super::evidence_push(line);
    }};
}

pub struct ProofOutcome {
    pub passed: bool,
    pub detail: alloc::string::String,
}

struct Objects {
    list: Vec<Object>,
}

impl Objects {
    /// Allocate `pages` zeroed frames and insert them into the GGTT window
    /// the hole allocator hands out. Every entry is verified by readback.
    fn create(
        &mut self,
        alloc: &mut ggtt::HoleAllocator,
        mmio: &Mmio,
        pages: usize,
        name: &'static str,
        stats: &ggtt::ScanStats,
    ) -> Result<Object, Fail> {
        let region = alloc.allocate(pages).ok_or(Fail::NoHole(HoleFailure {
            object: name,
            need_pages: pages,
            allocatable: stats.allocatable,
            longest_run: stats.longest_free,
        }))?;
        let mut frames = Vec::with_capacity(pages);
        for _ in 0..pages {
            let Some(frame) = pmm::alloc_frame() else {
                return Err(Fail::NoMemory(name));
            };
            frames.push(frame);
        }
        let object = Object {
            pages: frames,
            ggtt: region.start as u32,
        };
        let base_index = (region.start / ggtt::PAGE_BYTES) as u32;
        for (i, &phys) in object.pages.iter().enumerate() {
            let Some(pte) = ggtt::encode_pte(phys, ggtt::WB_PAT) else {
                return Err(Fail::GgttWriteback(name));
            };
            let index = base_index + i as u32;
            mmio.ggtt_write(index, pte);
            if mmio.ggtt_read(index) != pte {
                return Err(Fail::GgttWriteback(name));
            }
        }
        self.list.push(object.clone());
        Ok(object)
    }
}

/// Linear scanout memory owned by the display pipeline. The GPU writes into
/// it through foreign GGTT entries; kui never allocates or frees these pages.
#[derive(Clone, Copy, Debug)]
pub struct Scanout {
    pub phys: u64,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
}

/// The compositor's CPU rendering target as a virtual address plus length.
/// The driver inserts its pages into the GGTT before boot; the allocation
/// must never move afterwards (Vec invariant in the compositor).
#[derive(Clone, Copy, Debug)]
pub struct BackBuffer {
    pub virt: u64,
    pub bytes: usize,
    pub width: u32,
}

/// Full execution bring-up, step by step with serial evidence per stage.
pub fn run(
    mmio_phys: u64,
    devid: u16,
    revid: u8,
    guc: &firmware::GuC,
    layout: ggtt::Layout,
    scanout: Option<Scanout>,
    back: Option<BackBuffer>,
    execute: bool,
    gmch: u32,
) -> Result<ProofOutcome, Fail> {
    let info = guc.info();
    log("exec: mapping BAR0 (16 MiB) persistently");
    logf!(
        "exec: GGTT layout fixed 8 MiB table / 4 GiB aperture (IP>=12.50), GMCH raw {:#x}",
        gmch
    );
    let mmio = Mmio {
        base: paging::map_mmio(mmio_phys, 16 << 20),
    };

    // ---- forcewake, held for the rest of the boot ----
    if mmio.read(regs::FORCEWAKE_ACK_GT_MTL) == u32::MAX {
        return Err(Fail::MmioDead);
    }
    mmio.write(regs::FORCEWAKE_GT, 0x0001_0001);
    fence(Ordering::SeqCst);
    if !poll_ms(50, || mmio.read(regs::FORCEWAKE_ACK_GT_MTL) & 1 == 1) {
        return Err(Fail::ForcewakeTimeout);
    }
    if mmio.read(regs::GMD_ID) == u32::MAX {
        return Err(Fail::MmioDead);
    }
    // BCS0 and RCS0 live in the render forcewake domain, not the GT domain.
    // xe holds every applicable domain while it touches engines, and the
    // diagnostic ring-register reads need the domain awake to return real
    // values at all.
    mmio.write(regs::FORCEWAKE_RENDER, 0x0001_0001);
    fence(Ordering::SeqCst);
    if !poll_ms(50, || mmio.read(regs::FORCEWAKE_ACK_RENDER_MTL) & 1 == 1) {
        log("exec: render forcewake timeout; continuing (GuC manages engine power)");
    } else {
        log("exec: forcewake GT+render acknowledged");
    }

    // WOPCM must be firmware-locked (it is on the Latitude); kui does not
    // program it itself. The DMA destination lives inside the locked region.
    match Wopcm::parse(
        mmio.read(regs::GUC_WOPCM_SIZE),
        mmio.read(regs::DMA_GUC_WOPCM_OFFSET),
        mmio.read(regs::GUC_SHIM_CONTROL2),
    ) {
        Ok(locked) => logf!(
            "exec: WOPCM locked, GuC {} KiB at {:#x}",
            locked.guc_bytes >> 10,
            locked.guc_base
        ),
        Err(error) => {
            logf!("exec: WOPCM not usable: {:?}", error);
            return Err(Fail::ResetState);
        }
    }

    // ---- PAT indices 0..4, xelpg table ----
    const PATS: [u32; 5] = [0x0, 0x4, 0xc, 0x2, 0x3];
    for (i, &pat) in PATS.iter().enumerate() {
        mmio.write(regs::PAT_INDEX_BASE + (i as u64) * 4, pat);
    }
    log("exec: PAT programmed (WB coherent = idx3)");

    // MOCS must be programmed before GuC boot: firmware memory traffic
    // already honors the table. MCR registers replicate plain writes.
    for i in 0..bootseq::MTL_NUM_MOCS {
        let (reg, value) = bootseq::mocs_global(i);
        mmio.write(reg, value);
    }
    for i in 0..bootseq::MTL_NUM_MOCS / 2 {
        let (reg, value) = bootseq::mocs_lncf(i);
        mmio.write(reg, value);
    }
    log("exec: MOCS table programmed (uncached index 9)");

    // ---- GGTT scan; never past the table the hardware actually has ----
    // Every class number lands in the evidence before any allocation runs:
    // a hole failure on hardware must decode itself from the log alone.
    let engines = [
        engine_info(lrc::EngineClass::Render, regs::RENDER_RING_BASE),
        engine_info(lrc::EngineClass::Copy, regs::BLT_RING_BASE),
    ];
    let ads_layout = ads::AdsLayout::new(&engines, info.private_bytes).ok_or(Fail::Layout)?;
    let ads_pages = ads_layout.total_bytes / PAGE;
    let first_entry = (regs::ALLOC_START / ggtt::PAGE_BYTES) as u32;
    let table_end = (layout.address_bytes / ggtt::PAGE_BYTES) as u32;
    let last_entry = ((ggtt::GUC_TOP / ggtt::PAGE_BYTES) as u32).min(table_end);
    let entry_count = last_entry - first_entry;
    let scanout_range = scanout.map(|sc| {
        let aligned = sc.phys & !(PAGE as u64 - 1);
        let bytes = (sc.phys - aligned) as usize
            + sc.pitch as usize * sc.height as usize;
        (aligned, aligned + bytes as u64)
    });
    // Widening pressure comes from the largest single contiguous object the
    // boot needs, not just the ADS: a scanout or back-buffer insertion is an
    // order of magnitude longer than the ADS.
    let scanout_pages = scanout_range
        .map(|(start, end)| ((end - start) as usize).div_ceil(PAGE))
        .unwrap_or(0);
    let back_pages = back
        .map(|b| {
            let aligned = b.virt & !(PAGE as u64 - 1);
            ((b.virt - aligned) as usize + b.bytes).div_ceil(PAGE)
        })
        .unwrap_or(0);
    let need_pages = (ads_pages.max(scanout_pages).max(back_pages)) as u32;
    logf!(
        "exec: GGTT window [{}..{}) of {} entries, table {} KiB at {:#x}, ADS needs {} pages",
        first_entry,
        last_entry,
        entry_count,
        layout.table_bytes >> 10,
        ggtt::TABLE_OFFSET,
        ads_pages
    );
    let mut bits = alloc::vec![0u8; (entry_count as usize + 7) / 8];
    let (mut holes, stats) = {
        let mut table = MmioTable { mmio: &mmio };
        ggtt::HoleAllocator::scan(
            &mut table,
            first_entry,
            last_entry,
            &mut bits,
            scanout_range,
            need_pages,
        )
        .ok_or(Fail::ScanShort)?
    };
    logf!(
        "exec: GGTT scan {} entries: {} zero, {} invalid-residue, {} scratch-fill, {} live-preserved",
        stats.scanned,
        stats.zero,
        stats.invalid,
        stats.scratch,
        stats.live
    );
    logf!(
        "exec: GGTT scratch {:#x}, scanout overlaps {}, allocatable {} entries, longest run {} pages",
        stats.scratch_value,
        stats.scanout_overlap,
        stats.allocatable,
        stats.longest_free
    );
    if stats.widened {
        logf!(
            "exec: GGTT scan WIDENED — conservative holes fragmented below {} pages; present entries outside the scanout now count as boot residue",
            need_pages
        );
    }

    // ---- objects, largest first so the ADS finds its long hole ----
    let mut objects = Objects { list: Vec::new() };
    let ads_obj = objects.create(&mut holes, &mmio, ads_pages, "ads", &stats)?;
    logf!(
        "exec: ADS {} pages at GGTT {:#x}",
        ads_obj.pages.len(),
        ads_obj.ggtt
    );

// Scanout pages are foreign memory owned by the display pipeline; the
    // insertion only writes PTEs, never the pages themselves. The geometry
    // reached the scan above even in boot-only mode: the overlap guard
    // protects display mappings no matter which stage runs.
    let scanout_ggtt = if let (Some(scanout), true) = (scanout, execute) {
        // The framebuffer base is not guaranteed page-aligned. Insert from
        // the containing page and carry the byte offset into the effective
        // GGTT base so every later address computation stays exact.
        let aligned = scanout.phys & !(PAGE as u64 - 1);
        let offset = scanout.phys - aligned;
        let bytes = offset as usize + scanout.pitch as usize * scanout.height as usize;
        let pages = bytes.div_ceil(PAGE);
        match holes.allocate(pages) {
            Some(hole) => {
                let base_index = (hole.start / ggtt::PAGE_BYTES) as u32;
                let mut ok = true;
                for i in 0..pages {
                    let phys = aligned + (i * PAGE) as u64;
                    let Some(pte) = ggtt::encode_pte(phys, ggtt::WB_PAT) else {
                        ok = false;
                        break;
                    };
                    let index = base_index + i as u32;
                    mmio.ggtt_write(index, pte);
                    if mmio.ggtt_read(index) != pte {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let effective = hole.start as u32 + offset as u32;
                    logf!(
                        "exec: scanout {} pages ({}x{} pitch {} offset {:#x}) at GGTT {:#x}",
                        pages,
                        scanout.width,
                        scanout.height,
                        scanout.pitch,
                        offset,
                        effective
                    );
                    Some((scanout, effective))
                } else {
                    log("exec: scanout insertion readback failed; skipping visible stage");
                    None
                }
            }
            None => {
                log("exec: no GGTT hole for scanout; skipping visible stage");
                None
            }
        }
    } else {
        None
    };

    // The compositor back buffer: foreign heap memory, inserted page by page.
    // HHDM layout makes virt->phys a constant subtraction per page.
    let back_virt = back.map(|b| b.virt);
    let back_ggtt = if let (Some(back), Some((scanout_info, _))) = (back, scanout_ggtt) {
        let _ = scanout_info;
        // Heap memory is not page-aligned either: same containing-page
        // insertion, and the effective base carries the byte offset.
        let aligned_virt = back.virt & !(PAGE as u64 - 1);
        let offset = back.virt - aligned_virt;
        let pages = (offset as usize + back.bytes).div_ceil(PAGE);
        match holes.allocate(pages) {
            Some(hole) => {
                let base_index = (hole.start / ggtt::PAGE_BYTES) as u32;
                let hhdm = crate::mm::hhdm_offset();
                let mut ok = true;
                for i in 0..pages {
                    let page_virt = aligned_virt + (i * PAGE) as u64;
                    let phys = page_virt.wrapping_sub(hhdm);
                    let Some(pte) = ggtt::encode_pte(phys, ggtt::WB_PAT) else {
                        ok = false;
                        break;
                    };
                    let index = base_index + i as u32;
                    mmio.ggtt_write(index, pte);
                    if mmio.ggtt_read(index) != pte {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let effective = hole.start as u32 + offset as u32;
                    logf!(
                        "exec: back buffer {} pages at GGTT {:#x} (offset {:#x})",
                        pages,
                        effective,
                        offset
                    );
                    Some((effective, back.width))
                } else {
                    log("exec: back insertion readback failed; no GPU composition");
                    None
                }
            }
            None => {
                log("exec: no GGTT hole for back buffer; no GPU composition");
                None
            }
        }
    } else {
        None
    };

    let log_pages = 1 + 16 + 1; // crash + event + capture in 4 KiB units
    let log_obj = objects.create(&mut holes, &mmio, log_pages, "log", &stats)?;

    let fw_pages = (info.upload_bytes + info.rsa_bytes + PAGE - 1) / PAGE;
    let fw_obj = objects.create(&mut holes, &mmio, fw_pages, "firmware", &stats)?;
    fw_obj.write_bytes(0, guc.upload());
    fw_obj.write_bytes(info.upload_bytes, guc.rsa());
    logf!(
        "exec: firmware {} pages at GGTT {:#x}, RSA at {:#x}",
        fw_pages,
        fw_obj.ggtt,
        fw_obj.ggtt + info.upload_bytes as u32
    );

    let h2g_obj = objects.create(&mut holes, &mmio, hxg::H2G_BYTES / PAGE, "ct-h2g", &stats)?;
    let g2h_obj = objects.create(&mut holes, &mmio, hxg::G2H_BYTES / PAGE, "ct-g2h", &stats)?;

    // Every GGTT insertion happens before the single pre-boot invalidate;
    // post-boot the register belongs to the GuC.
    let class = lrc::EngineClass::Copy;
    let lrc_layout = lrc::Layout::new(class);
    let lrc_obj = objects.create(&mut holes, &mmio, lrc_layout.pages(), "lrc", &stats)?;
    let rcs_layout = lrc::Layout::new(lrc::EngineClass::Render);
    let lrc_rcs_obj = objects.create(&mut holes, &mmio, rcs_layout.pages(), "lrc-rcs", &stats)?;
    let proof_obj = objects.create(&mut holes, &mmio, 1, "proof", &stats)?;


    fence(Ordering::SeqCst);
    mmio.write(regs::GUC_TLB_INV_CR, regs::GUC_TLB_INV_CR_INVALIDATE);
    log("exec: GGTT entries written+verified, TLB invalidate issued");

    // ---- GuC reset ----
    mmio.write(regs::GDRST, regs::GRDOM_GUC);
    fence(Ordering::SeqCst);
    if !poll_ms(50, || mmio.read(regs::GDRST) & regs::GRDOM_GUC == 0) {
        return Err(Fail::ResetTimeout);
    }
    if mmio.read(regs::GUC_STATUS) & regs::GS_MIA_IN_RESET == 0 {
        return Err(Fail::ResetState);
    }
    log("exec: GuC reset complete, MIA in reset");

    // ---- parameter block ----
    mmio.write(regs::SOFT_SCRATCH_BASE, 0);
    let params = bootseq::params(log_obj.ggtt, ads_obj.ggtt, devid, revid);
    for (i, &param) in params.iter().enumerate() {
        mmio.write(regs::SOFT_SCRATCH_BASE + ((i + 1) as u64) * 4, param);
    }
    logf!(
        "exec: params ads={:#x} log={:#x} feature={:#x} devid={:#x}",
        params[bootseq::CTL_ADS],
        params[bootseq::CTL_LOG_PARAMS],
        params[bootseq::CTL_FEATURE],
        params[bootseq::CTL_DEVID]
    );

    // ADS header content: only the static region plus regset is non-zero.
    // Golden contexts, the null capture page and private data are zeros.
    // DIST_DBS_POPULATED bits 23:16 count doorbells per SQIDI minus one.
    let dist_dbs = mmio.read(regs::DIST_DBS_POPULATED);
    let doorbells_per_sqidi = ((dist_dbs >> 16) & 0xff) + 1;
    let header_bytes = ads_layout.golden_lrc_offset;
    let mut blob = alloc::vec![0u8; header_bytes];
    if ads::build(&mut blob, &ads_layout, &engines, ads_obj.ggtt, doorbells_per_sqidi).is_none() {
        return Err(Fail::Layout);
    }
    ads_obj.write_bytes(0, &blob);
    logf!(
        "exec: ADS header {} bytes populated, {} private-data bytes zeroed",
        header_bytes,
        info.private_bytes
    );

    // ---- xfer prepare ----
    mmio.write(regs::GUC_SHIM_CONTROL, bootseq::shim_flags());
    mmio.write(regs::GT_PM_CONFIG, regs::GT_DOORBELL_ENABLE);
    let pm = mmio.read(regs::PMINTRMSK);
    mmio.write(regs::PMINTRMSK, pm & !regs::ARAT_EXPIRED_INTRMSK);
    mmio.write(
        regs::UOS_RSA_SCRATCH_BASE,
        fw_obj.ggtt + info.upload_bytes as u32,
    );

    // ---- DMA upload: css header + ucode to WOPCM + 0x2000 ----
    mmio.write(regs::DMA_ADDR_0_LOW, fw_obj.ggtt);
    mmio.write(regs::DMA_ADDR_0_HIGH, regs::DMA_ADDRESS_SPACE_GGTT);
    mmio.write(regs::DMA_ADDR_1_LOW, 0x2000);
    mmio.write(regs::DMA_ADDR_1_HIGH, regs::DMA_ADDRESS_SPACE_WOPCM);
    mmio.write(regs::DMA_COPY_SIZE, info.upload_bytes as u32);
    fence(Ordering::SeqCst);
    const DMA_FLAGS: u32 = regs::UOS_MOVE | regs::START_DMA;
    mmio.write(regs::DMA_CTRL, (DMA_FLAGS << 16) | DMA_FLAGS);
    let dma_done = poll_ms(200, || mmio.read(regs::DMA_CTRL) & regs::START_DMA == 0);
    // xe clears UOS_MOVE with masked-write semantics even when the wait
    // times out: a DMA in progress does not prove it will ever finish.
    mmio.write(regs::DMA_CTRL, regs::UOS_MOVE << 16);
    if !dma_done {
        return Err(Fail::DmaTimeout);
    }
    log("exec: firmware DMA complete, waiting for ukernel");

    // ---- wait for ukernel ready, terminal states decoded ----
    let deadline = pic_pit::uptime_ms() + 3000;
    loop {
        let status = mmio.read(regs::GUC_STATUS);
        match bootseq::load_done(status) {
            bootseq::LoadState::Ready => break,
            bootseq::LoadState::Failed(raw) => {
                logf!("exec: GuC load failed, GUC_STATUS {:#010x}", raw);
                dump_guc_log(&log_obj);
                return Err(Fail::LoadFailed(raw));
            }
            bootseq::LoadState::Progress => {
                if pic_pit::uptime_ms() > deadline {
                    logf!("exec: GuC load timeout, GUC_STATUS {:#010x}", status);
                    dump_guc_log(&log_obj);
                    return Err(Fail::LoadTimeout(status));
                }
                core::hint::spin_loop();
            }
        }
    }
    logf!(
        "exec: GuC READY (GUC_STATUS {:#010x})",
        mmio.read(regs::GUC_STATUS)
    );

    // ---- CT channels over MMIO self-config ----
    let mut ct = Ct::new(h2g_obj.clone(), g2h_obj.clone());
    if let Err(fail) = ct.init_mmio(&mmio) {
        dump_guc_log(&log_obj);
        return Err(fail);
    }
    log("exec: CT channels enabled");

    // ---- hwconfig size probe (diagnostic only) ----
    match ct.mmio_xfer(&mmio, &hxg::get_hwconfig(0, 0)) {
        Ok(size) if size != 0 && size <= 4096 => {
            logf!("exec: hwconfig table {} bytes", size);
        }
        Ok(other) => logf!("exec: hwconfig size query returned {:#x}", other),
        Err(fail) => logf!("exec: hwconfig query failed: {:?}", fail),
    }

    if !execute {
        log("exec: boot-only mode — CT live, skipping submission as requested");
        return Ok(ProofOutcome {
            passed: false,
            detail: alloc::string::String::from(
                "GuC boot + CT established; submission skipped (intel-guc=boot)",
            ),
        });
    }

    // ---- copy-engine kernel context ----
    let mut staging = alloc::vec![0u8; lrc_layout.total_bytes];
    let init_tail = lrc::init_image(
        &mut staging,
        &lrc_layout,
        class,
        lrc_obj.ggtt,
        regs::BLT_RING_BASE,
    );
    lrc_obj.write_bytes(0, &staging);

    let guc_id: u32 = 0;
    let descriptor = lrc::descriptor(lrc_obj.ggtt);
    // Registration is a fast request: no fenced response exists for it.
    // Failure evidence surfaces as a missing MODE_DONE event later.
    let action = hxg::register_context_action(guc_id, class.guc_class(), 1, descriptor);
    if let Err(fail) = ct.send_fast(&mmio, &action) {
        dump_guc_log(&log_obj);
        return Err(fail);
    }
    logf!(
        "exec: BCS context registered (guc_id {}, lrca {:#x})",
        guc_id,
        descriptor
    );

    let mut policy = [0u32; 12];
    let policy_len = hxg::update_policies_action(
        guc_id,
        hxg::CLIENT_PRIORITY_KMD_NORMAL,
        1000,
        500_000,
        &mut policy,
    );
    if let Err(fail) = ct.send_fast(&mmio, &policy[..policy_len]) {
        dump_guc_log(&log_obj);
        return Err(fail);
    }
    log("exec: context policies accepted");

    // ---- proof batch: 8 patterned stores, then a fence dword, then IRQ ----
    const PATTERN: [u32; 8] = [
        0x1337_c0de, 0x5eed_5eed, 0xdead_beef, 0xcafe_f00d,
        0xa5a5_5a5a, 0x0bad_f00d, 0xfeed_face, 0x1b1e_2024,
    ];
    const FENCE_VALUE: u32 = 0x600d_f00d;
    let fence_ggtt = proof_obj.ggtt + 0x100;
    let mut batch = [0u32; 64];
    let batch_len = mi::ProofBatch::emit(
        &mut batch,
        proof_obj.ggtt,
        &PATTERN,
        fence_ggtt,
        FENCE_VALUE,
    )
    .ok_or(Fail::Layout)?;

    // Append after the initial arbitration pair and publish the tail in the
    // context image. The write barrier matters before the GuC reads memory.
    let mut image = alloc::vec![0u8; lrc_layout.total_bytes];
    lrc_obj.read_bytes(0, &mut image);
    let tail = lrc::write_ring(
        &mut image[..lrc_layout.ring_bytes],
        lrc_layout.ring_bytes,
        init_tail,
        &batch[..batch_len],
    );
    lrc::set_ring_tail(&mut image, &lrc_layout, tail);
    lrc_obj.write_bytes(0, &image);
    fence(Ordering::SeqCst);

    if let Err(fail) = ct.send_expect_event(
        &mmio,
        &hxg::sched_context_mode_set_action(guc_id, true),
        hxg::ACTION_SCHED_CONTEXT_MODE_DONE,
        guc_id,
    ) {
        dump_guc_log(&log_obj);
        return Err(fail);
    }
    logf!("exec: context enabled; batch live on BCS (tail {} bytes)", tail);

    // ---- verify byte-exact ----
    let deadline = pic_pit::uptime_ms() + 2000;
    let mut data_seen = false;
    let mut fence_seen = false;
    while pic_pit::uptime_ms() < deadline {
        if proof_obj.read32(0) == PATTERN[0] {
            data_seen = true;
        }
        if proof_obj.read32(0x100) == FENCE_VALUE {
            fence_seen = true;
            break;
        }
        core::hint::spin_loop();
    }
    let mut readback = [0u32; 8];
    for (i, slot) in readback.iter_mut().enumerate() {
        *slot = proof_obj.read32(i * 4);
    }
    let fence_value = proof_obj.read32(0x100);
    let detail = alloc::format!(
        "data[{}] fence {:#010x} data_seen={} fence_seen={}",
        readback
            .iter()
            .map(|v| alloc::format!("{v:08x}"))
            .collect::<Vec<_>>()
            .join(" "),
        fence_value,
        data_seen,
        fence_seen
    );
    if !fence_seen {
        logf!("exec: proof TIMEOUT — {}", detail);
        // Execution-progress evidence: the hardware ring registers show
        // whether the context ever ran. head==0 means never scheduled,
        // head>0 means execution started and stalled mid-stream.
        let bcs = u64::from(regs::BLT_RING_BASE);
        let hw_head = mmio.read(bcs + 0x34);
        let hw_tail = mmio.read(bcs + 0x30);
        let hw_start = mmio.read(bcs + 0x38);
        let hw_ctl = mmio.read(bcs + 0x3c);
        let img_head = lrc_obj.read32(lrc_layout.regs_offset() + lrc::CTX_RING_HEAD * 4);
        logf!(
            "exec: BCS ring regs head {:#x} tail {:#x} start {:#x} ctl {:#x}; image head {:#x}",
            hw_head,
            hw_tail,
            hw_start,
            hw_ctl,
            img_head
        );
        dump_guc_log(&log_obj);
        return Err(Fail::ProofTimeout);
    }
    if readback != PATTERN || fence_value != FENCE_VALUE {
        logf!("exec: proof MISMATCH — {}", detail);
        return Err(Fail::ProofMismatch);
    }
    logf!("exec: PROOF PASS — {}", detail);
    let mut outcome = ProofOutcome {
        passed: true,
        detail,
    };

    // ---- render-engine proof: same memory evidence on RCS0 ----
    // Never fatal: the copy chain is already proven and carries composition.
    match render_proof(&mut ct, &mmio, &lrc_rcs_obj, &proof_obj) {
        Ok(report) => {
            logf!("exec: RENDER PROOF PASS — {}", report);
            outcome.detail = alloc::format!("{} | rcs: {}", outcome.detail, report);
        }
        Err(report) => {
            logf!("exec: render proof failed — {}", report);
            outcome.detail = alloc::format!("{} | rcs failed: {}", outcome.detail, report);
        }
    }


    // Composition acceleration needs scanout and back both mapped. Build the
    // persistent channel first: the benchmark and the visible fill both run
    // through it, and nothing is ever torn down.
    if let (Some((scanout_info, scanout_base)), Some((back_base, back_width))) =
        (scanout_ggtt, back_ggtt)
    {
        let mut accel = Accel {
            mmio,
            ct,
            objects,
            lrc_obj,
            lrc_layout,
            proof_obj,
            scanout: scanout_info,
            scanout_ggtt: scanout_base,
            back_ggtt: back_base,
            back_virt: back_virt.unwrap_or(0),
            back_width,
            tail,
            guc_id,
            frames: 0,
            stats_frames: 0,
            stats_spans: 0,
            stats_bytes: 0,
            stats_waits_ms: 0,
        };
        accel.bench(&mut outcome);
        match accel.scanout_fill() {
            Ok(report) => {
                logf!("exec: SCANOUT PASS — {}", report);
                outcome.detail = alloc::format!("{} | scanout: {}", outcome.detail, report);
            }
            Err(report) => {
                logf!("exec: scanout stage failed — {}", report);
                outcome.detail = alloc::format!("{} | scanout failed: {}", outcome.detail, report);
            }
        }
        *ACCEL.lock() = Some(accel);
        log("exec: composition acceleration channel live");
        outcome.detail = alloc::format!("{} | accel live", outcome.detail);
    }
    Ok(outcome)
}

const SCANOUT_FILL_COLOR: u32 = 0x0000_d700; // bright green in XRGB8888
const SCANOUT_FENCE: u32 = 0x5ca0_beef;

/// Second submission on the live context: fill the upper-left quarter of the
/// scanout with a solid color using XY_FAST_COLOR_BLT, fence it, and verify
/// pixels CPU-side. Failure here never walks back the memory proof.
impl Accel {
    /// End-to-end comparison of the blitter copy engine against CPU memcpy
    /// for one full frame of volume. Both sides move identical byte counts
    /// through write-back memory; rdtsc ticks need no frequency calibration
    /// for the ratio. The GPU side includes ring write, GuC round trip and
    /// fence wait — honest end-to-end time, not engine-only time.
    fn bench(&mut self, outcome: &mut ProofOutcome) {
        let width = self.scanout.width.min(self.back_width);
        if width < 64 || self.scanout.height < 64 {
            return;
        }
        let frame_bytes = (width * self.scanout.height * 4) as usize;
        let spans: Vec<(u32, u32, u32)> =
            (0..self.scanout.height).map(|row| (row, 0, width)).collect();
        let gpu_start = unsafe { core::arch::x86_64::_rdtsc() };
        let gpu_ok = self.submit(&spans);
        let gpu_end = unsafe { core::arch::x86_64::_rdtsc() };

        let mut buf = alloc::vec![0u8; frame_bytes * 2];
        for i in 0..frame_bytes {
            buf[i] = (i * 31 + 7) as u8;
        }
        let cpu_start = unsafe { core::arch::x86_64::_rdtsc() };
        unsafe {
            core::ptr::copy_nonoverlapping(buf.as_ptr(), buf.as_mut_ptr().add(frame_bytes), frame_bytes);
        }
        let cpu_end = unsafe { core::arch::x86_64::_rdtsc() };
        core::hint::black_box(&buf);

        let gpu_ticks = gpu_end - gpu_start;
        let cpu_ticks = cpu_end - cpu_start;
        if gpu_ok && gpu_ticks > 0 {
            let x100 = cpu_ticks.saturating_mul(100) / gpu_ticks.max(1);
            logf!(
                "exec: bench {} KiB — gpu {} ticks, cpu {} ticks, ratio {}.{:02}x",
                frame_bytes >> 10,
                gpu_ticks,
                cpu_ticks,
                x100 / 100,
                x100 % 100
            );
            outcome.detail = alloc::format!(
                "{} | bench {}.{:02}x",
                outcome.detail,
                x100 / 100,
                x100 % 100
            );
        } else {
            logf!(
                "exec: bench gpu side {} (ticks {})",
                if gpu_ok { "zero-time" } else { "failed" },
                gpu_ticks
            );
        }
    }

    /// Visible proof: fill the upper-left quarter of scanout bright green
    /// through the blitter, then read pixels back with the CPU.
    fn scanout_fill(&mut self) -> Result<alloc::string::String, alloc::string::String> {
        let scanout = self.scanout;
        let width = (scanout.width / 2).min(960).max(16);
        let height = (scanout.height / 2).min(540).max(16);
        if scanout.pitch == 0 || scanout.pitch % 4 != 0 {
            return Err(alloc::format!("bad pitch {}", scanout.pitch));
        }

        let mut batch = [0u32; 64];
        let mut len = mi::xy_fast_color_blt(
            &mut batch,
            self.scanout_ggtt,
            scanout.pitch,
            width,
            height,
            SCANOUT_FILL_COLOR,
            bootseq::MTL_UC_INDEX,
        );
        let fence_ggtt = self.proof_obj.ggtt + 0x104;
        len += mi::emit_flush_imm_ggtt(&mut batch[len..], fence_ggtt, SCANOUT_FENCE, 0);
        len += mi::emit_user_interrupt(&mut batch[len..]);

        let new_tail = self.ring_append(&batch[..len]);
        let tail_slot = self.lrc_layout.regs_offset() + lrc::CTX_RING_TAIL * 4;
        self.lrc_obj.write32(tail_slot, new_tail);
        fence(Ordering::SeqCst);

        self.ct
            .send_fast(&self.mmio, &hxg::sched_context_action(self.guc_id))
            .map_err(|_| alloc::format!("scanout sched action transport failure"))?;

        // Completion evidence: the fence dword in proof memory.
        let deadline = pic_pit::uptime_ms() + 2000;
        let mut seen = false;
        while pic_pit::uptime_ms() < deadline {
            if self.proof_obj.read32(0x104) == SCANOUT_FENCE {
                seen = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !seen {
            return Err(alloc::format!(
                "scanout fence timeout (last {:#010x})",
                self.proof_obj.read32(0x104)
            ));
        }

        // Byte evidence: probe the center and a corner of the filled rectangle.
        let center = sample_pixel(scanout, width / 2, height / 2);
        let corner = sample_pixel(scanout, 8, 8);
        let outside = sample_pixel(scanout, width + width / 2, height + height / 2);
        if center != SCANOUT_FILL_COLOR || corner != SCANOUT_FILL_COLOR {
            return Err(alloc::format!(
                "scanout pixels mismatch center={:#010x} corner={:#010x}",
                center,
                corner
            ));
        }
        Ok(alloc::format!(
            "{}x{} rect color {:#010x} verified center+corner (outside {:#010x})",
            width,
            height,
            SCANOUT_FILL_COLOR,
            outside
        ))
    }
}

/// Second-engine execution evidence: register a render-class kernel
/// context, submit the same style of patterned-store batch on RCS0 and
/// verify byte-exact writes plus the completion fence. Uses distinct proof
/// memory offsets so both engines' evidence is independently readable.
fn render_proof(
    ct: &mut Ct,
    mmio: &Mmio,
    lrc_rcs_obj: &Object,
    proof_obj: &Object,
) -> Result<alloc::string::String, alloc::string::String> {
    const RCS_PATTERN: [u32; 8] = [
        0xac50_0001, 0xac50_0002, 0xac50_0003, 0xac50_0004,
        0xac50_0005, 0xac50_0006, 0xac50_0007, 0xac50_0008,
    ];
    const RCS_FENCE: u32 = 0xec5f_000d;
    let class = lrc::EngineClass::Render;
    let layout = lrc::Layout::new(class);
    let guc_id: u32 = 1;

    let mut staging = alloc::vec![0u8; layout.total_bytes];
    let init_tail = lrc::init_image(
        &mut staging,
        &layout,
        class,
        lrc_rcs_obj.ggtt,
        regs::RENDER_RING_BASE,
    );
    lrc_rcs_obj.write_bytes(0, &staging);

    let descriptor = lrc::descriptor(lrc_rcs_obj.ggtt);
    let action = hxg::register_context_action(guc_id, class.guc_class(), 1, descriptor);
    ct.send_fast(mmio, &action)
        .map_err(|_| alloc::format!("rcs registration transport failure"))?;

    let mut policy = [0u32; 12];
    let policy_len = hxg::update_policies_action(
        guc_id,
        hxg::CLIENT_PRIORITY_KMD_NORMAL,
        1000,
        500_000,
        &mut policy,
    );
    ct.send_fast(mmio, &policy[..policy_len])
        .map_err(|_| alloc::format!("rcs policies transport failure"))?;

    let fence_ggtt = proof_obj.ggtt + 0x180;
    let mut batch = [0u32; 64];
    // Render engines signal completion through PIPE_CONTROL post-sync
    // writes; MI_FLUSH_DW is the copy-engine form.
    let batch_len = mi::ProofBatch::emit_styled(
        &mut batch,
        proof_obj.ggtt + 0x140,
        &RCS_PATTERN,
        fence_ggtt,
        RCS_FENCE,
        true,
    )
    .ok_or(alloc::format!("rcs batch layout overflow"))?;

    let mut image = alloc::vec![0u8; layout.total_bytes];
    lrc_rcs_obj.read_bytes(0, &mut image);
    let tail = lrc::write_ring(
        &mut image[..layout.ring_bytes],
        layout.ring_bytes,
        init_tail,
        &batch[..batch_len],
    );
    lrc::set_ring_tail(&mut image, &layout, tail);
    lrc_rcs_obj.write_bytes(0, &image);
    fence(Ordering::SeqCst);

    ct.send_expect_event(
        mmio,
        &hxg::sched_context_mode_set_action(guc_id, true),
        hxg::ACTION_SCHED_CONTEXT_MODE_DONE,
        guc_id,
    )
    .map_err(|fail| alloc::format!("rcs enable failed: {:?}", fail))?;

    let deadline = pic_pit::uptime_ms() + 2000;
    while pic_pit::uptime_ms() < deadline {
        if proof_obj.read32(0x180) == RCS_FENCE {
            break;
        }
        core::hint::spin_loop();
    }
    let fence_value = proof_obj.read32(0x180);
    if fence_value != RCS_FENCE {
        let rcs = u64::from(regs::RENDER_RING_BASE);
        return Err(alloc::format!(
            "rcs fence timeout (last {:#010x}); RCS ring head {:#x} tail {:#x}",
            fence_value,
            mmio.read(rcs + 0x34),
            mmio.read(rcs + 0x30)
        ));
    }
    let mut readback = [0u32; 8];
    for (i, slot) in readback.iter_mut().enumerate() {
        *slot = proof_obj.read32(0x140 + i * 4);
    }
    if readback != RCS_PATTERN {
        return Err(alloc::format!(
            "rcs data mismatch: {}",
            readback
                .iter()
                .map(|v| alloc::format!("{v:08x}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    Ok(alloc::format!(
        "8 patterned stores + fence {:#010x} verified on RCS0",
        RCS_FENCE
    ))
}

fn sample_pixel(scanout: Scanout, x: u32, y: u32) -> u32 {
    if x >= scanout.width || y >= scanout.height {
        return 0;
    }
    let offset = y * scanout.pitch + x * 4;
    let virt = crate::mm::phys_to_virt(scanout.phys + offset as u64);
    unsafe { core::ptr::read_volatile(virt as *const u32) }
}

fn engine_info(class: lrc::EngineClass, mmio_base: u32) -> ads::EngineInfo {
    let hang_replay = match class {
        lrc::EngineClass::Render => 13 * PAGE,
        _ => PAGE,
    };
    let reg_bytes = 96 * 4; // Xe-LPG register area is 96 dwords
    ads::EngineInfo {
        guc_class: class.guc_class() as usize,
        instance: 0,
        lrc_bytes: hang_replay + PAGE,
        engine_state_bytes: (hang_replay - reg_bytes) as u32,
        regset: [
            ads::RegsetEntry {
                offset: mmio_base + 0x80, // RING_HWS_PGA
                flags: 0,
            },
            ads::RegsetEntry {
                offset: mmio_base + 0xa8, // RING_IMR
                flags: 0,
            },
        ],
    }
}

fn poll_ms(ms: u64, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = pic_pit::uptime_ms() + ms;
    loop {
        if condition() {
            return true;
        }
        if pic_pit::uptime_ms() >= deadline {
            return false;
        }
        core::hint::spin_loop();
    }
}

/// ASCII dump of the GuC event-log region: first-class failure evidence.
/// Buffer sections in order: crash dump (4 KiB), then event data (64 KiB).
fn dump_guc_log(logbuf: &Object) {
    let mut row = [0u8; 64];
    let mut any = false;
    for line in 0..32usize {
        logbuf.read_bytes(PAGE + line * 64, &mut row);
        if row.iter().all(|&b| b == 0) {
            break;
        }
        any = true;
        let text: alloc::string::String = row
            .iter()
            .map(|&b| {
                if (0x20..0x7f).contains(&b) {
                    b as char
                } else if b == 0 {
                    ' '
                } else {
                    '.'
                }
            })
            .collect();
        logf!("guc-log[{:03x}]: {}", line * 64, text.trim_end());
    }
    if !any {
        log("guc-log: event buffer empty");
    }
}

/// CT channel driver state. Reads and writes go straight to object memory;
/// the GuC is polled, never interrupt-driven.
struct Ct {
    h2g_mem: Object,
    g2h_mem: Object,
    h2g: hxg::H2g,
    g2h: hxg::G2h,
    fence: u16,
    pending: Vec<(u16, Vec<u32>)>,
}

impl Ct {
    fn new(h2g_mem: Object, g2h_mem: Object) -> Self {
        Self {
            h2g_mem,
            g2h_mem,
            h2g: hxg::H2g::new(),
            g2h: hxg::G2h::new(),
            fence: 0,
            pending: Vec::new(),
        }
    }

    fn init_mmio(&mut self, mmio: &Mmio) -> Result<(), Fail> {
        let h2g_ggtt = u64::from(self.h2g_mem.ggtt);
        let g2h_ggtt = u64::from(self.g2h_mem.ggtt);
        let cfgs = [
            hxg::self_cfg64(hxg::KLV_H2G_CTB_ADDR, h2g_ggtt + hxg::CTB_H2G_BUFFER_OFFSET as u64),
            hxg::self_cfg64(hxg::KLV_H2G_CTB_DESCRIPTOR_ADDR, h2g_ggtt),
            hxg::self_cfg32(hxg::KLV_H2G_CTB_SIZE, hxg::CTB_H2G_BUFFER_SIZE as u32),
            hxg::self_cfg64(hxg::KLV_G2H_CTB_ADDR, g2h_ggtt + hxg::CTB_G2H_BUFFER_OFFSET as u64),
            hxg::self_cfg64(hxg::KLV_G2H_CTB_DESCRIPTOR_ADDR, g2h_ggtt + hxg::CTB_DESC_SIZE as u64),
            hxg::self_cfg32(hxg::KLV_G2H_CTB_SIZE, hxg::CTB_G2H_BUFFER_SIZE as u32),
        ];
        for cfg in cfgs {
            self.mmio_xfer(mmio, &cfg)?;
        }
        self.mmio_xfer(mmio, &hxg::control_ctb(true))?;
        let h2g_desc = self.h2g_desc();
        let g2h_desc = self.g2h_desc();
        if h2g_desc.status != 0 || g2h_desc.status != 0 {
            return Err(Fail::CtBroken((h2g_desc.status << 16) | g2h_desc.status));
        }
        Ok(())
    }

    fn h2g_desc(&self) -> hxg::Desc {
        hxg::Desc {
            head: self.h2g_mem.read32(hxg::CTB_DESC_HEAD),
            tail: self.h2g_mem.read32(hxg::CTB_DESC_TAIL),
            status: self.h2g_mem.read32(hxg::CTB_DESC_STATUS),
        }
    }

    fn g2h_desc(&self) -> hxg::Desc {
        hxg::Desc {
            head: self.g2h_mem.read32(hxg::CTB_DESC_SIZE + hxg::CTB_DESC_HEAD),
            tail: self.g2h_mem.read32(hxg::CTB_DESC_SIZE + hxg::CTB_DESC_TAIL),
            status: self.g2h_mem.read32(hxg::CTB_DESC_SIZE + hxg::CTB_DESC_STATUS),
        }
    }

    /// MMIO transport exchange used before the CT rings are live.
    fn mmio_xfer(&mut self, mmio: &Mmio, request: &[u32; 4]) -> Result<u32, Fail> {
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            for (i, &dword) in request.iter().enumerate() {
                mmio.write(regs::VF_SW_FLAG_BASE + (i as u64) * 4, dword);
            }
            mmio.read(regs::VF_SW_FLAG_BASE + 3 * 4);
            mmio.write(regs::GUC_HOST_INTERRUPT, 0);
            let deadline = pic_pit::uptime_ms() + 500;
            let mut header;
            loop {
                header = mmio.read(regs::VF_SW_FLAG_BASE);
                if hxg::origin_of(header) == hxg::ORIGIN_GUC {
                    break;
                }
                if pic_pit::uptime_ms() > deadline {
                    return Err(Fail::MmioReplyTimeout);
                }
                core::hint::spin_loop();
            }
            match hxg::type_of(header) {
                hxg::TYPE_RESPONSE_SUCCESS => return Ok(hxg::response_data0(header)),
                hxg::TYPE_NO_RESPONSE_RETRY => {
                    if attempt > 8 {
                        return Err(Fail::MmioReplyTimeout);
                    }
                    continue;
                }
                hxg::TYPE_NO_RESPONSE_BUSY => {
                    let deadline = pic_pit::uptime_ms() + 2000;
                    loop {
                        header = mmio.read(regs::VF_SW_FLAG_BASE);
                        let t = hxg::type_of(header);
                        if hxg::origin_of(header) == hxg::ORIGIN_GUC
                            && (t == hxg::TYPE_RESPONSE_SUCCESS || t == hxg::TYPE_RESPONSE_FAILURE)
                        {
                            break;
                        }
                        if pic_pit::uptime_ms() > deadline {
                            return Err(Fail::MmioReplyTimeout);
                        }
                        core::hint::spin_loop();
                    }
                    if hxg::type_of(header) == hxg::TYPE_RESPONSE_SUCCESS {
                        return Ok(hxg::response_data0(header));
                    }
                    return Err(Fail::MmioReplyFailure(header));
                }
                hxg::TYPE_RESPONSE_FAILURE => return Err(Fail::MmioReplyFailure(header)),
                _ => return Err(Fail::MmioReplyProtocol(header)),
            }
        }
    }

    /// Append one action to the H2G ring with surgical writes: encode into a
    /// small buffer, copy at the tail position, publish the descriptor tail,
    /// then notify the GuC.
    fn write_h2g(&mut self, mmio: &Mmio, action: &[u32], fence_id: u16, want_response: bool) -> Result<(), Fail> {
        let full_len = action.len() as u32 + hxg::CTB_HDR_LEN;
        // xe ordering: the circular space check always runs against the
        // current tail, and a wrap re-checks afterwards. Checking once
        // before the wrap would count the slack region as free when it is
        // about to be occupied by NOPs, and a message written at zero could
        // overwrite unconsumed dwords near the head.
        loop {
            let desc = self.h2g_desc();
            if desc.status != 0 {
                return Err(Fail::CtBroken(desc.status));
            }
            if self.h2g.space(desc.head) < full_len + 1 {
                return Err(Fail::CtSpace);
            }
            if self.h2g.fits(full_len) {
                break;
            }
            // Zero the slack, publish tail 0 and notify before rewriting.
            // The space check above passing implies head <= tail here, so
            // the slack really is unconsumed.
            let slack_dwords = (hxg::CTB_H2G_BUFFER_DWORDS - self.h2g.tail) as usize;
            self.h2g_mem.zero_range(
                hxg::CTB_H2G_BUFFER_OFFSET + self.h2g.tail as usize * 4,
                slack_dwords * 4,
            );
            fence(Ordering::SeqCst);
            self.h2g_mem.write32(hxg::CTB_DESC_TAIL, 0);
            fence(Ordering::SeqCst);
            mmio.write(regs::GUC_HOST_INTERRUPT, 0);
            self.h2g.wrap_reset();
        }
        let mut encoded = [0u32; 260];
        let written = self.h2g.encode(&mut encoded, action, fence_id, want_response);
        let mut bytes = alloc::vec![0u8; written as usize * 4];
        for (i, &dword) in encoded[..written as usize].iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&dword.to_le_bytes());
        }
        self.h2g_mem.write_bytes(
            hxg::CTB_H2G_BUFFER_OFFSET + self.h2g.tail as usize * 4,
            &bytes,
        );
        let new_tail = self.h2g.advance(full_len);
        fence(Ordering::SeqCst);
        self.h2g_mem.write32(hxg::CTB_DESC_TAIL, new_tail);
        fence(Ordering::SeqCst);
        mmio.write(regs::GUC_HOST_INTERRUPT, 0);
        Ok(())
    }

    /// Fire-and-forget fast request: the scheduler-path actions xe uses
    /// carry no fenced response at all.
    fn send_fast(&mut self, mmio: &Mmio, action: &[u32]) -> Result<(), Fail> {
        // xe increments the sequence number for fast requests too; the GuC
        // uses it when reporting asynchronous failures.
        self.fence = self.fence.wrapping_add(1).max(1);
        let fence_id = self.fence;
        self.write_h2g(mmio, action, fence_id, false)
    }

    /// Send an action and wait for its fenced response.
    #[allow(dead_code)]
    fn send(&mut self, mmio: &Mmio, action: &[u32]) -> Result<u32, Fail> {
        self.fence = self.fence.wrapping_add(1).max(1);
        let fence_id = self.fence;
        self.write_h2g(mmio, action, fence_id, true)?;
        self.wait_response(fence_id)
    }

    fn wait_response(&mut self, fence_id: u16) -> Result<u32, Fail> {
        let deadline = pic_pit::uptime_ms() + 1000;
        loop {
            self.drain_g2h();
            let mut hit = None;
            for (i, (fence, _)) in self.pending.iter().enumerate() {
                if *fence == fence_id {
                    hit = Some(i);
                    break;
                }
            }
            if let Some(i) = hit {
                let (_, payload) = self.pending.remove(i);
                return match hxg::type_of(payload[0]) {
                    hxg::TYPE_RESPONSE_SUCCESS => Ok(hxg::response_data0(payload[0])),
                    _ => Err(Fail::CtFailure(fence_id, payload[0])),
                };
            }
            if pic_pit::uptime_ms() > deadline {
                return Err(Fail::CtNoResponse(fence_id));
            }
            core::hint::spin_loop();
        }
    }

    /// Drain every available G2H message into the pending list, publishing
    /// the consumed head after each pop.
    fn drain_g2h(&mut self) {
        loop {
            let desc = self.g2h_desc();
            if desc.tail == self.g2h.head {
                return;
            }
            let tail = desc.tail;
            // Pop a single message using a window of the command ring.
            let mut cmds = alloc::vec![0u32; hxg::CTB_G2H_BUFFER_DWORDS as usize];
            let mut raw = alloc::vec![0u8; cmds.len() * 4];
            self.g2h_mem.read_bytes(hxg::CTB_G2H_BUFFER_OFFSET, &mut raw);
            for (i, chunk) in raw.chunks_exact(4).enumerate() {
                cmds[i] = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            }
            let mut out = [0u32; 260];
            let Some((msg, new_head)) = self.g2h.read(&cmds, tail, &mut out) else {
                return;
            };
            // The host consumes G2H, so it publishes head; tail belongs to
            // the firmware. Writing head into the tail slot corrupts the
            // firmware's produce position and hides consumed space, which
            // wedges multi-message exchanges.
            self.g2h_mem.write32(hxg::CTB_DESC_SIZE + hxg::CTB_DESC_HEAD, new_head);
            let payload = out[..msg.len_dwords as usize].to_vec();
            self.pending.push((msg.fence, payload));
        }
    }

    /// Send SCHED_CONTEXT_MODE_SET and wait for the fenced response plus the
    /// asynchronous MODE_DONE event carrying this context id.
    fn send_expect_event(
        &mut self,
        mmio: &Mmio,
        action: &[u32],
        event_action: u32,
        guc_id: u32,
    ) -> Result<(), Fail> {
        self.send_fast(mmio, action)?;
        let deadline = pic_pit::uptime_ms() + 1000;
        loop {
            self.drain_g2h();
            let mut hit = None;
            for (i, (_, payload)) in self.pending.iter().enumerate() {
                if payload.len() >= 3
                    && payload[0] & hxg::ACTION_MASK == event_action
                    && payload[1] == guc_id
                {
                    hit = Some(i);
                    break;
                }
            }
            if let Some(i) = hit {
                self.pending.remove(i);
                return Ok(());
            }
            if pic_pit::uptime_ms() > deadline {
                return Err(Fail::ModeSetTimeout);
            }
            core::hint::spin_loop();
        }
    }
}

// ---------------------------------------------------------------------------
// Persistent composition acceleration. When the proof passes with scanout and
// back-buffer mappings in place, the channel stays alive and the desktop can
// submit copy batches each frame. Everything is synchronous in v1: the fence
// wait before returning is what makes ring reuse safe without head tracking.

pub struct Accel {
    mmio: Mmio,
    ct: Ct,
    objects: Objects,
    lrc_obj: Object,
    lrc_layout: lrc::Layout,
    proof_obj: Object,
    scanout: Scanout,
    scanout_ggtt: u32,
    back_ggtt: u32,
    back_virt: u64,
    back_width: u32,
    tail: u32,
    guc_id: u32,
    frames: u32,
    stats_frames: u32,
    stats_spans: u32,
    stats_bytes: u64,
    stats_waits_ms: u64,
}

static ACCEL: spin::Mutex<Option<Accel>> = spin::Mutex::new(None);

/// True once the exec proof passed with everything composition needs.
pub fn acceleration_ready() -> bool {
    ACCEL.lock().is_some()
}

/// One frame of copy spans: (row, x0, x1) in pixel coordinates shared by the
/// back buffer and the scanout, plus the back buffer's current allocation
/// pointer. Returns false when acceleration is unusable; the caller then
/// copies on the CPU. A fence timeout disables the channel permanently -
/// falling back forever beats stuttering forever.
///
/// The pointer identity check guards the GGTT mapping: the pages inserted
/// at boot belong to the compositor's original back allocation, so if the
/// buffer is ever replaced the GPU would read freed or repurposed heap while
/// every fence still completes. Composition copies composited frames back
/// into the persistent allocation precisely to keep this true; the check is
/// the safety net for any future path that forgets.
pub fn blit_frame(spans: &[(u32, u32, u32)], back_ptr: u64) -> bool {
    let mut guard = ACCEL.lock();
    let Some(accel) = guard.as_mut() else {
        return false;
    };
    if spans.is_empty() {
        return true;
    }
    if accel.back_virt != 0 && back_ptr != accel.back_virt {
        log("accel: back buffer allocation moved; disabling GPU composition");
        *guard = None;
        return false;
    }
    if !accel.submit(spans) {
        log("accel: frame submission failed; disabling GPU composition");
        *guard = None;
        return false;
    }
    true
}

impl Accel {
    fn submit(&mut self, spans: &[(u32, u32, u32)]) -> bool {
        // Asynchronous events (reset notifications, mode completions) must
        // not accumulate in the g2h ring over uptime.
        self.ct.drain_g2h();
        // Dense merging: when the scanout stride equals the back stride in
        // bytes, adjacent full-width rows are contiguous memory on both
        // sides and merge into a single copy command. A full-frame redraw
        // collapses from hundreds of commands and several fence round-trips
        // into one. Partial-width spans never merge - their row starts are
        // not contiguous in the scanout.
        let dense = self.scanout.pitch == self.back_width * 4;
        let mut merged: Vec<(u32, u32, u32)> = Vec::with_capacity(spans.len());
        let mut run: Option<(u32, u32)> = None; // (start_row, rows) full-width
        let width = self.back_width;
        let flush = |run: &mut Option<(u32, u32)>, merged: &mut Vec<(u32, u32, u32)>| {
            if let Some((start, rows)) = run.take() {
                merged.push((start, rows, u32::MAX));
            }
        };
        for &(row, x0, x1) in spans {
            if dense && x0 == 0 && x1 == width {
                match run {
                    Some((start, rows)) if start + rows == row => run = Some((start, rows + 1)),
                    _ => {
                        flush(&mut run, &mut merged);
                        run = Some((row, 1));
                    }
                }
            } else {
                flush(&mut run, &mut merged);
                merged.push((row, x0, x1));
            }
        }
        flush(&mut run, &mut merged);

        // A full-frame redraw is hundreds of spans; one ring batch holds at
        // most a fraction of the 4096-dword ring. Chunk into independent
        // synchronous submissions - completion of each before the next is
        // written is what makes ring reuse safe without head tracking.
        const CHUNK: usize = 256;
        for chunk in merged.chunks(CHUNK) {
            if !self.submit_chunk(chunk) {
                return false;
            }
        }
        true
    }

    fn submit_chunk(&mut self, spans: &[(u32, u32, u32)]) -> bool {
        self.frames = self.frames.wrapping_add(1);
        let fence_value = 0xf0a0_0000 | (self.frames & 0xffff);
        let mut batch = Vec::with_capacity(spans.len() * mi::XY_FAST_COPY_BLT_DW * 2 + 8);
        let mut tmp = [0u32; mi::XY_FAST_COPY_BLT_DW * 4];
        let pitch = self.scanout.pitch;
        let mut valid = 0usize;
        for &(row, x0, x1) in spans {
            let (src, dst, bytes) = if x1 == u32::MAX {
                // Dense multi-row run: contiguous on both sides because the
                // strides are equal and the rows full-width.
                let rows = x0;
                if rows == 0 || row + rows > self.scanout.height {
                    continue;
                }
                let src = self.back_ggtt + row * self.back_width * 4;
                let dst = self.scanout_ggtt + row * pitch;
                let bytes = rows * self.back_width * 4;
                (src, dst, bytes)
            } else {
                if x1 <= x0 || row >= self.scanout.height {
                    continue;
                }
                let src = self.back_ggtt + (row * self.back_width + x0) * 4;
                let dst = self.scanout_ggtt + (row * pitch / 4 + x0) * 4;
                let bytes = (x1 - x0) * 4;
                if bytes == 0 || bytes > pitch {
                    continue;
                }
                (src, dst, bytes)
            };
            let len = mi::xy_fast_copy_blt(&mut tmp, src, dst, bytes);
            batch.extend_from_slice(&tmp[..len]);
            valid += 1;
            self.stats_spans += 1;
            self.stats_bytes += bytes as u64;
        }
        if valid == 0 {
            return true;
        }
        let fence_ggtt = self.proof_obj.ggtt + 0x108;
        let mut tailbuf = [0u32; 8];
        let flen = mi::emit_flush_imm_ggtt(&mut tailbuf, fence_ggtt, fence_value, 0);
        batch.extend_from_slice(&tailbuf[..flen]);
        let ulen = mi::emit_user_interrupt(&mut tailbuf);
        batch.extend_from_slice(&tailbuf[..ulen]);

        let new_tail = self.ring_append(&batch);
        // Publish and kick.
        let tail_slot = self.lrc_layout.regs_offset() + lrc::CTX_RING_TAIL * 4;
        self.lrc_obj.write32(tail_slot, new_tail);
        fence(Ordering::SeqCst);
        if self
            .ct
            .send_fast(&self.mmio, &hxg::sched_context_action(self.guc_id))
            .is_err()
        {
            return false;
        }
        // Synchronous completion: bounded and brief.
        let start = pic_pit::uptime_ms();
        let deadline = start + 100;
        while pic_pit::uptime_ms() < deadline {
            if self.proof_obj.read32(0x108) == fence_value {
                self.stats_frames += 1;
                self.stats_waits_ms += pic_pit::uptime_ms() - start;
                if self.stats_frames % 600 == 0 {
                    logf!(
                        "accel: {} submissions, {} spans, {} KiB copied, avg wait {} ms",
                        self.stats_frames,
                        self.stats_spans,
                        self.stats_bytes >> 10,
                        self.stats_waits_ms / self.stats_frames.max(1) as u64
                    );
                    // Boot-time flush predates all runtime traffic; refresh so
                    // the proof file reflects ongoing acceleration evidence.
                    super::flush_evidence();
                }
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    /// Append dwords to the live ring with qword padding and wrap. Safe
    /// because submissions are synchronous: consumed bytes never overwrite
    /// in-flight commands.
    fn ring_append(&mut self, batch: &[u32]) -> u32 {
        let ring_bytes = self.lrc_layout.ring_bytes as u32;
        let mut bytes = Vec::with_capacity(batch.len() * 4 + 8);
        for dword in batch {
            bytes.extend_from_slice(&dword.to_le_bytes());
        }
        while (self.tail as usize + bytes.len()) % 8 != 0 {
            bytes.extend_from_slice(&mi::MI_NOOP.to_le_bytes());
        }
        let len = bytes.len() as u32;
        if self.tail + len > ring_bytes {
            // Fill the slack with NOPs and restart at zero.
            let slack = (ring_bytes - self.tail) as usize;
            let nops = alloc::vec![0u8; slack];
            self.lrc_obj.write_bytes(self.tail as usize, &nops);
            self.tail = 0;
        }
        self.lrc_obj.write_bytes(self.tail as usize, &bytes);
        self.tail += len;
        self.tail
    }
}
