//! Test ISO only. QMP dumps this bounded buffer after the scene, so tracing
//! never waits for serial I/O or sends pixels or guest pointers to the helper.
use core::arch::x86_64::{_mm_lfence, _rdtsc};
use core::sync::atomic::{AtomicUsize, Ordering};

const CAPACITY: usize = 65536;
static BUFFER: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    let buf = alloc::vec![[0u64; 3]; CAPACITY].leak().as_mut_ptr() as usize;
    // The kernel heap is a contiguous HHDM extent.
    crate::serial_println!(
        "TRACE_PHYS {} {}",
        buf as u64 - crate::mm::hhdm_offset(),
        CAPACITY * 24
    );
    BUFFER.store(buf, Ordering::Release);
}

pub fn record(name: &str, value: u64) {
    let base = BUFFER.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let index = NEXT.fetch_add(1, Ordering::Relaxed);
    if index >= CAPACITY {
        return;
    }
    let mut tag = [0; 8];
    tag[..name.len()].copy_from_slice(name.as_bytes());
    // Each writer owns a distinct slot for the lifetime of the test VM.
    unsafe {
        _mm_lfence();
        let time = _rdtsc();
        _mm_lfence();
        (base as *mut [u64; 3])
            .add(index)
            .write_volatile([time, u64::from_le_bytes(tag), value]);
    }
}
