//! Limine CPU bring-up. Only the bootstrap CPU currently schedules tasks.
use core::hint::spin_loop;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use limine::mp::Cpu;
use limine::response::MpResponse;

const AP_BOOT_SPIN_LIMIT: usize = 2_000_000;

static TOTAL_CPUS: AtomicUsize = AtomicUsize::new(1);
static ONLINE_CPUS: AtomicUsize = AtomicUsize::new(1);
static BSP_LAPIC_ID: AtomicU32 = AtomicU32::new(0);
#[derive(Debug, Clone)]
pub struct SmpInfo {
    pub total_cpus: usize,
    pub online_cpus: usize,
    pub bsp_lapic_id: u32,
}

/// Initializes SMP by waking all non-BSP cores reported by Limine's `MpResponse`.
pub fn init(mp_resp: Option<&MpResponse>) -> SmpInfo {
    let Some(resp) = mp_resp else {
        TOTAL_CPUS.store(1, Ordering::Release);
        ONLINE_CPUS.store(1, Ordering::Release);
        BSP_LAPIC_ID.store(0, Ordering::Release);

        crate::serial_println!("[kui] SMP: 1/1 CPU cores online (BSP LAPIC 0, no MP response)");
        return info();
    };

    let bsp_lapic_id = resp.bsp_lapic_id();
    let cpus = resp.cpus();
    let total = cpus.len().max(1);

    BSP_LAPIC_ID.store(bsp_lapic_id, Ordering::Release);
    TOTAL_CPUS.store(total, Ordering::Release);
    ONLINE_CPUS.store(1, Ordering::Release);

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

unsafe extern "C" fn ap_main(_: &Cpu) -> ! {
    ONLINE_CPUS.fetch_add(1, Ordering::Release);
    // APs have no interrupt handlers or run queues yet. Park with interrupts masked.
    loop {
        core::arch::asm!("cli", "hlt", options(nomem, nostack));
    }
}

pub fn info() -> SmpInfo {
    SmpInfo {
        total_cpus: TOTAL_CPUS.load(Ordering::Acquire),
        online_cpus: ONLINE_CPUS.load(Ordering::Acquire),
        bsp_lapic_id: BSP_LAPIC_ID.load(Ordering::Acquire),
    }
}
