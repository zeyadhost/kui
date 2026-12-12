//! Dispatch disjoint user contexts on idle secondary CPUs. SCHED
//! remains locked until every CPU has returned to its own kernel CR3.
//! No page table, task stack or descriptor can be reclaimed during a batch.
use super::*;
use crate::arch::{smp, worker};

#[cfg(feature = "selftest")]
static ACTIVE: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "selftest")]
pub fn worker_count() -> u32 {
    ACTIVE.load(Ordering::Acquire).count_ones()
}

#[cfg(feature = "selftest")]
static LINUX: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "selftest")]
pub fn linux_worker_count() -> u32 {
    LINUX.load(Ordering::Acquire).count_ones()
}

impl Scheduler {
    pub(super) fn dispatch_native(&mut self) {
        let cpus = smp::info();
        let limit = (cpus.online_cpus - 1).min(8);
        if limit == 0 {
            return;
        }
        let mut batch = [(0usize, 0u64, 0u64, 0usize, 0u64); 8];
        let mut n = 0;
        let first = self.ap_cursor;
        for offset in 0..self.tasks.len() {
            let index = (first + offset) % self.tasks.len();
            if index == self.current {
                continue;
            }
            let t = &mut self.tasks[index];
            if t.state != TaskState::Ready
                || t.stopped
                || t.needs_bsp
                || (!t.parallel_native && !t.linux)
            {
                continue;
            }
            batch[n] = (
                index,
                t.saved_rsp,
                t.cr3,
                &mut *t.process.fp as *mut fpu::State as usize,
                t.process.fs,
            );
            self.ap_cursor = index + 1;
            n += 1;
            if n == limit {
                break;
            }
        }
        if n == 0 {
            return;
        }
        let complete = AtomicU64::new(0);
        // One initial job per AP and an empty coordinator job on the BSP.
        // The serial fallback (e.g. nested framebuffer work) simply skips.
        smp::parallel_for(n + 1, |j, id| {
            if j >= n || id == cpus.bsp_lapic_id {
                return;
            }
            let Some(cpu) = smp::worker_index(id) else {
                return;
            };
            let (_, rsp, root, state, fs) = batch[j];
            // Each callback owns exactly one frozen task until the join.
            unsafe {
                let fp = &mut *(state as *mut fpu::State);
                fp.restore();
                process::set_fs(fs);
                worker::run(cpu, root, rsp as *mut TrapFrame);
                fp.save();
                process::set_fs(0);
            }
            complete.fetch_or(1 << j, Ordering::Release);
            #[cfg(feature = "selftest")]
            {
                ACTIVE.fetch_or(1 << cpu, Ordering::Release);
                if unsafe { (*(rsp as *const TrapFrame)).vector } == 256 {
                    LINUX.fetch_or(1 << cpu, Ordering::Release);
                }
            }
        });
        let mask = complete.load(Ordering::Acquire);
        for (j, &(index, rsp, ..)) in batch[..n].iter().enumerate() {
            if mask & (1 << j) == 0 {
                continue;
            }
            let t = &mut self.tasks[index];
            let f = unsafe { &mut *(rsp as *mut TrapFrame) };
            if f.vector == 64 {
                t.ticks += 1;
                continue;
            }
            if t.linux {
                // No kernel operation has executed yet. Retry the trapping
                // instruction exactly once on the BSP with its own CR3, stack
                // and shared syscall implementation. CPU faults retain RIP.
                if matches!(f.vector, 256 | 128) {
                    f.rip = f.rip.wrapping_sub(2);
                }
                t.needs_bsp = true;
                continue;
            }
            if f.vector != 128 {
                t.fault = Some(f.vector as u8);
                self.finish(index);
                self.tasks[index].image = None;
                continue;
            }
            t.syscalls += 1;
            SYSCALLS.fetch_add(1, Ordering::Relaxed);
            f.rax = match f.rax {
                SYS_GETPID => u64::from(t.pid),
                SYS_TICKS => pic_pit::ticks(),
                SYS_WRITE => t.write(f.rdi, f.rsi, false),
                SYS_YIELD => 0,
                _ => (-38i64) as u64,
            };
        }
    }
}

#[cfg(feature = "selftest")]
pub fn probe_batch() {
    let mut sched = SCHED.lock();
    // Start at the first ELF rather than the always-ready built-in jobs.
    let old = sched.ap_cursor;
    let index = sched
        .tasks
        .iter()
        .position(|t| t.linux && t.state == TaskState::Ready)
        .unwrap();
    sched.ap_cursor = index;
    sched.dispatch_native();
    sched.ap_cursor = old;
}
#[cfg(feature = "selftest")]
pub fn check_ap_fault() {
    if smp::info().online_cpus == 1 {
        return;
    }
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let pid = sched.spawn("ap-fault", Program::Heartbeat).unwrap();
        let index = sched.tasks.iter().position(|t| t.pid == pid).unwrap();
        let old = sched.ap_cursor;
        // Put the deliberately unmapped entry first in this isolated batch.
        sched.ap_cursor = index;
        unsafe {
            (*(sched.tasks[index].saved_rsp as *mut TrapFrame)).rip = 0;
        }
        sched.dispatch_native();
        sched.ap_cursor = old;
        assert_eq!(sched.tasks[index].fault, Some(14));
        assert!(sched.tasks[index].image.is_none());
        crate::serial_println!("KUI_TEST ap_fault=14");
    });
}
