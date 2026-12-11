//! Bare-metal x86_64 SMP (Symmetric Multi-Processing) bootstrap via Limine MP protocol.
//!
//! Wakes all Application Processors (APs) detected by ACPI MADT, assigns each core a
//! dedicated slot in lock-free atomic telemetry arrays, and runs a real per-core loop
//! with live heartbeat counters while interrupts remain masked on APs.

use alloc::vec::Vec;
use core::hint::spin_loop;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use limine::mp::Cpu;
use limine::response::MpResponse;

const MAX_CPUS: usize = 16;
const AP_BOOT_SPIN_LIMIT: usize = 2_000_000;

#[allow(clippy::declare_interior_mutable_const)]
const ZERO_U32: AtomicU32 = AtomicU32::new(0);
#[allow(clippy::declare_interior_mutable_const)]
const ZERO_U64: AtomicU64 = AtomicU64::new(0);

static TOTAL_CPUS: AtomicUsize = AtomicUsize::new(1);
static ONLINE_CPUS: AtomicUsize = AtomicUsize::new(1);
static BSP_LAPIC_ID: AtomicU32 = AtomicU32::new(0);
static LAPIC_IDS: [AtomicU32; MAX_CPUS] = [ZERO_U32; MAX_CPUS];
static AP_HEARTBEATS: [AtomicU64; MAX_CPUS] = [ZERO_U64; MAX_CPUS];

#[derive(Debug, Clone)]
pub struct SmpInfo {
    pub total_cpus: usize,
    pub online_cpus: usize,
    pub bsp_lapic_id: u32,
    pub lapic_ids: Vec<u32>,
    pub ap_heartbeats: Vec<u64>,
}

/// Initializes SMP by waking all non-BSP cores reported by Limine's `MpResponse`.
pub fn init(mp_resp: Option<&MpResponse>) -> SmpInfo {
    for hb in &AP_HEARTBEATS {
        hb.store(0, Ordering::Relaxed);
    }

    let Some(resp) = mp_resp else {
        TOTAL_CPUS.store(1, Ordering::Release);
        ONLINE_CPUS.store(1, Ordering::Release);
        BSP_LAPIC_ID.store(0, Ordering::Release);
        LAPIC_IDS[0].store(0, Ordering::Release);
        crate::serial_println!(
            "[kui] SMP: 1/1 CPU cores online (BSP LAPIC 0, no MP response)"
        );
        return info();
    };

    let bsp_lapic_id = resp.bsp_lapic_id();
    let cpus = resp.cpus();
    let total = cpus.len().min(MAX_CPUS).max(1);

    BSP_LAPIC_ID.store(bsp_lapic_id, Ordering::Release);
    TOTAL_CPUS.store(total, Ordering::Release);
    ONLINE_CPUS.store(1, Ordering::Release);

    // Record all LAPIC IDs before waking any AP so APs can resolve their slot lock-free.
    for (idx, cpu) in cpus.iter().take(total).enumerate() {
        LAPIC_IDS[idx].store(cpu.lapic_id, Ordering::Release);
        cpu.extra.store(idx as u64, Ordering::Release);
    }

    // Wake every Application Processor (AP).
    for cpu in cpus.iter().take(total) {
        if cpu.lapic_id != bsp_lapic_id {
            cpu.goto_address.write(ap_main);
        }
    }

    // Bounded wait for APs to come online.
    let mut spins = 0usize;
    while ONLINE_CPUS.load(Ordering::Acquire) < total && spins < AP_BOOT_SPIN_LIMIT {
        spin_loop();
        spins += 1;
    }

    let online = ONLINE_CPUS.load(Ordering::Acquire);
    crate::serial_println!(
        "[kui] SMP: {}/{} CPU cores online (BSP LAPIC {})",
        online,
        total,
        bsp_lapic_id
    );

    info()
}

/// Entry point executed by each Application Processor (AP) on its own Limine-allocated stack.
///
/// Interrupts are disabled on entry and remain disabled; APs avoid all heap allocations and
/// spinlocks, touching only lock-free atomic counters.
unsafe extern "C" fn ap_main(cpu: &Cpu) -> ! {
    let total = TOTAL_CPUS.load(Ordering::Acquire).min(MAX_CPUS);
    let lapic_id = cpu.lapic_id;

    let mut slot = (cpu.extra.load(Ordering::Acquire) as usize).min(MAX_CPUS - 1);
    for idx in 0..total {
        if LAPIC_IDS[idx].load(Ordering::Acquire) == lapic_id {
            slot = idx;
            break;
        }
    }

    // Announce core online to BSP.
    ONLINE_CPUS.fetch_add(1, Ordering::AcqRel);

    loop {
        AP_HEARTBEATS[slot].fetch_add(1, Ordering::Relaxed);
        // Yield pipeline cleanly between heartbeat ticks without saturating bus/TCG.
        for _ in 0..512 {
            spin_loop();
        }
    }
}

/// Returns a live snapshot of SMP topology, online core count, and per-core AP heartbeats.
pub fn info() -> SmpInfo {
    let total_cpus = TOTAL_CPUS.load(Ordering::Acquire).min(MAX_CPUS).max(1);
    let online_cpus = ONLINE_CPUS.load(Ordering::Acquire);
    let bsp_lapic_id = BSP_LAPIC_ID.load(Ordering::Acquire);

    let mut lapic_ids = Vec::with_capacity(total_cpus);
    let mut ap_heartbeats = Vec::with_capacity(total_cpus);
    for i in 0..total_cpus {
        lapic_ids.push(LAPIC_IDS[i].load(Ordering::Acquire));
        ap_heartbeats.push(AP_HEARTBEATS[i].load(Ordering::Relaxed));
    }

    SmpInfo {
        total_cpus,
        online_cpus,
        bsp_lapic_id,
        lapic_ids,
        ap_heartbeats,
    }
}
