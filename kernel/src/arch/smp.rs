//! Scoped kernel work scheduler. Ring-3 transitions remain BSP-only.
use core::hint::spin_loop;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, Ordering};

use limine::mp::Cpu;
use limine::response::MpResponse;

use super::{gdt_idt, lapic};

const AP_BOOT_SPIN_LIMIT: usize = 2_000_000;
const MAX_WORKERS: usize = 63;
const OFFLINE: u32 = u32::MAX;

static TOTAL_CPUS: AtomicUsize = AtomicUsize::new(1);
static ONLINE_CPUS: AtomicUsize = AtomicUsize::new(1);
static BSP_LAPIC_ID: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);

#[repr(align(64))]
struct Worker {
    id: AtomicU32,
    job: AtomicPtr<Job>,
    first: AtomicUsize,
}

static WORKERS: [Worker; MAX_WORKERS] = [const {
    Worker {
        id: AtomicU32::new(OFFLINE),
        job: AtomicPtr::new(null_mut()),
        first: AtomicUsize::new(0),
    }
}; MAX_WORKERS];

struct Job {
    callback: unsafe fn(*const (), usize, u32),
    context: *const (),
    count: usize,
    next: AtomicUsize,
}

impl Job {
    unsafe fn run(&self, mut index: usize, id: u32) {
        while index < self.count {
            (self.callback)(self.context, index, id);
            index = self.next.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Schedule independent, bounded kernel computations and join them before
/// returning. Each receives its index and the physical LAPIC ID executing it.
/// Callbacks run with interrupts masked on APs, and must not block, call BSP
/// services or touch mappings private to the current user address space.
pub fn parallel_for<F: Fn(usize, u32) + Sync>(count: usize, callback: F) {
    let bsp = BSP_LAPIC_ID.load(Ordering::Acquire);
    if count < 2 || ONLINE_CPUS.load(Ordering::Acquire) == 1 || BUSY.swap(true, Ordering::Acquire) {
        for i in 0..count {
            callback(i, bsp);
        }
        return;
    }
    unsafe fn invoke<F: Fn(usize, u32) + Sync>(context: *const (), i: usize, id: u32) {
        (*context.cast::<F>())(i, id);
    }

    let mut selected = [0; MAX_WORKERS];
    let mut n = 0;
    for (index, worker) in WORKERS.iter().enumerate() {
        if worker.id.load(Ordering::Acquire) != OFFLINE {
            selected[n] = index;
            n += 1;
            if n == count - 1 {
                break;
            }
        }
    }
    // Give each participating CPU one initial item. Remaining items form a
    // shared queue so that faster CPUs can take work from slower peers.
    let job = Job {
        callback: invoke::<F>,
        context: core::ptr::from_ref(&callback).cast(),
        count,
        next: AtomicUsize::new(n + 1),
    };
    for (first, &index) in selected[..n].iter().enumerate() {
        let worker = &WORKERS[index];
        worker.first.store(first, Ordering::Relaxed);
        worker
            .job
            .store(core::ptr::from_ref(&job).cast_mut(), Ordering::Release);
        lapic::wake(worker.id.load(Ordering::Relaxed));
    }
    // SAFETY: both job and callback stay live until all release acknowledgements
    // are observed. The busy flag excludes any concurrent or nested publisher.
    unsafe { job.run(n, bsp) };
    for &index in &selected[..n] {
        while !WORKERS[index].job.load(Ordering::Acquire).is_null() {
            spin_loop();
        }
    }
    BUSY.store(false, Ordering::Release);
}

#[derive(Debug, Clone)]
pub struct SmpInfo {
    pub total_cpus: usize,
    pub online_cpus: usize,
    pub bsp_lapic_id: u32,
}

pub fn init(mp_resp: Option<&MpResponse>) -> SmpInfo {
    if let Some(resp) = mp_resp {
        let bsp = resp.bsp_lapic_id();
        BSP_LAPIC_ID.store(bsp, Ordering::Release);
        TOTAL_CPUS.store(resp.cpus().len().max(1), Ordering::Release);
        if lapic::init_local() == Some(bsp) {
            for (index, cpu) in resp
                .cpus()
                .iter()
                .filter(|cpu| cpu.lapic_id != bsp)
                .take(MAX_WORKERS)
                .enumerate()
            {
                cpu.extra.store(index as u64, Ordering::Release);
                cpu.goto_address.write(ap_main);
            }
            let target = resp.cpus().len().min(1 + MAX_WORKERS);
            for _ in 0..AP_BOOT_SPIN_LIMIT {
                if ONLINE_CPUS.load(Ordering::Acquire) >= target {
                    break;
                }
                spin_loop();
            }
        }
    }
    let state = info();
    crate::serial_println!(
        "[kui] SMP: {}/{} CPU cores online (BSP LAPIC {})",
        state.online_cpus,
        state.total_cpus,
        state.bsp_lapic_id
    );
    #[cfg(feature = "selftest")]
    check_workers(state.online_cpus);
    state
}

unsafe extern "C" fn ap_main(cpu: &Cpu) -> ! {
    gdt_idt::disable_interrupts();
    gdt_idt::init_worker(cpu.extra.load(Ordering::Acquire) as usize);
    let worker = &WORKERS[cpu.extra.load(Ordering::Acquire) as usize];
    if lapic::init_worker() != Some(cpu.lapic_id) {
        loop {
            core::arch::asm!("hlt", options(nomem, nostack));
        }
    }
    worker.id.store(cpu.lapic_id, Ordering::Release);
    ONLINE_CPUS.fetch_add(1, Ordering::Release);
    loop {
        let task = worker.job.load(Ordering::Acquire);
        if task.is_null() {
            // STI's interrupt shadow closes the empty-check/sleep race.
            core::arch::asm!("sti", "hlt", "cli", options(nostack));
        } else {
            (*task).run(worker.first.load(Ordering::Relaxed), cpu.lapic_id);
            worker.job.store(null_mut(), Ordering::Release);
        }
    }
}

#[cfg(feature = "selftest")]
fn check_workers(online: usize) {
    // Every participant must be inside its callback before any can leave.
    // A serial executor or a worker that never wakes cannot pass this check.
    let arrived = AtomicUsize::new(0);
    parallel_for(online, |_, _| {
        arrived.fetch_add(1, Ordering::AcqRel);
        while arrived.load(Ordering::Acquire) != online {
            spin_loop();
        }
    });
    let ids = [const { AtomicU32::new(OFFLINE) }; MAX_WORKERS + 1];
    let visits = [const { AtomicU32::new(0) }; 257];
    for _ in 0..16 {
        parallel_for(visits.len(), |i, id| {
            if i < online {
                ids[i].store(id, Ordering::Relaxed);
            }
            visits[i].fetch_add(1, Ordering::Relaxed);
        });
        for i in 0..online {
            let id = ids[i].load(Ordering::Relaxed);
            assert!(
                id != OFFLINE
                    && ids[..i]
                        .iter()
                        .all(|other| other.load(Ordering::Relaxed) != id)
            );
        }
    }
    assert!(visits.iter().all(|item| item.load(Ordering::Relaxed) == 16));
    crate::serial_println!(
        "KUI_TEST smp_workers={} jobs={}",
        online - 1,
        16 * visits.len()
    );
}

pub fn info() -> SmpInfo {
    SmpInfo {
        total_cpus: TOTAL_CPUS.load(Ordering::Acquire),
        online_cpus: ONLINE_CPUS.load(Ordering::Acquire),
        bsp_lapic_id: BSP_LAPIC_ID.load(Ordering::Acquire),
    }
}

pub(crate) fn worker_index(lapic_id: u32) -> Option<usize> {
    WORKERS.iter().position(|w| w.id.load(Ordering::Acquire) == lapic_id)
}
