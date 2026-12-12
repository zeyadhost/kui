//! Dispatch disjoint native user contexts on idle secondary CPUs. SCHED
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

impl Scheduler {
    pub(super) fn dispatch_native(&mut self) {
        let cpus = smp::info();
        let limit = (cpus.online_cpus - 1).min(8);
        if limit == 0 {
            return;
        }
        let mut batch = [(0usize, 0u64, 0u64); 8];
        let mut n = 0;
        for offset in 1..self.tasks.len() {
            let index = (self.current + offset) % self.tasks.len();
            let t = &self.tasks[index];
            if t.state != TaskState::Ready || !t.parallel_native {
                continue;
            }
            batch[n] = (index, t.saved_rsp, t.cr3);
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
            let (_, rsp, root) = batch[j];
            // Only kernel-built, bounded native code can enter this path.
            unsafe { worker::run(cpu, root, rsp as *mut TrapFrame) };
            complete.fetch_or(1 << j, Ordering::Release);
            #[cfg(feature = "selftest")]
            ACTIVE.fetch_or(1 << cpu, Ordering::Release);
        });
        let mask = complete.load(Ordering::Acquire);
        for (j, &(index, rsp, _)) in batch[..n].iter().enumerate() {
            if mask & (1 << j) == 0 {
                continue;
            }
            let t = &mut self.tasks[index];
            let f = unsafe { &mut *(rsp as *mut TrapFrame) };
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
pub fn check_ap_fault() {
    if smp::info().online_cpus == 1 {
        return;
    }
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let pid = sched.spawn("ap-fault", Program::Heartbeat).unwrap();
        let index = sched.tasks.iter().position(|t| t.pid == pid).unwrap();
        let old = sched.current;
        let n = sched.tasks.len();
        // Put the deliberately unmapped entry first in this isolated batch.
        sched.current = (index + n - 1) % n;
        unsafe {
            (*(sched.tasks[index].saved_rsp as *mut TrapFrame)).rip = 0;
        }
        sched.dispatch_native();
        sched.current = old;
        assert_eq!(sched.tasks[index].fault, Some(14));
        assert!(sched.tasks[index].image.is_none());
        crate::serial_println!("KUI_TEST ap_fault=14");
    });
}
