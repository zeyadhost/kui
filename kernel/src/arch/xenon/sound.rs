//! Non-blocking Xbox 360 square-wave synthesizer (48 kHz s16 LE stereo DMA ring).
//!
//! Voice mixing is pure Rust and host-testable. Hardware ring buffers sit in
//! low physical `.bss` (below the 32 MiB audio DMA limit) and never busy-wait.

pub const SAMPLE_RATE: u32 = 48_000;
pub const RING_BYTES: usize = 65_536;
pub const DESCR_COUNT: usize = 32;
pub const CHUNK_BYTES: usize = RING_BYTES / DESCR_COUNT;
pub const LOW_RAM_LIMIT: usize = 0x0200_0000;
const MAX_UNPLAYED: usize = 32_768;

#[derive(Debug, Clone, Copy)]
pub struct Voice {
    pub active: bool,
    pub freq_hz: u32,
    pub amp: i16,
    pub phase: u32,
    pub phase_step: u32,
    pub end_ms: u64,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            active: false,
            freq_hz: 0,
            amp: 0,
            phase: 0,
            phase_step: 0,
            end_ms: 0,
        }
    }
}

impl Voice {
    pub fn start(&mut self, freq_hz: u32, ms: u32, wave: u32, now_ms: u64) {
        let freq = freq_hz.clamp(30, 16_000);
        self.active = true;
        self.freq_hz = freq;
        self.amp = if wave == 2 { 5000 } else { 3800 };
        self.phase = 0;
        self.phase_step = (((u64::from(freq)) << 32) / u64::from(SAMPLE_RATE)) as u32;
        self.end_ms = now_ms.saturating_add(u64::from(ms.max(10)));
    }
}

/// Mixes active voices into 16-bit LE stereo frames; returns number of frames written.
pub fn render_frames(voices: &mut [Voice], out_bytes: &mut [u8], now_ms: u64) -> usize {
    let frames = out_bytes.len() / 4;
    for v in voices.iter_mut() {
        if v.active && now_ms >= v.end_ms {
            v.active = false;
        }
    }
    for frame in 0..frames {
        let mut acc: i32 = 0;
        for v in voices.iter_mut().filter(|v| v.active) {
            let wave_val = if v.phase & 0x8000_0000 != 0 {
                -i32::from(v.amp)
            } else {
                i32::from(v.amp)
            };
            acc += wave_val;
            v.phase = v.phase.wrapping_add(v.phase_step);
        }
        let sample = acc.clamp(-12000, 12000) as i16;
        let le = sample.to_le_bytes();
        let off = frame * 4;
        out_bytes[off] = le[0];
        out_bytes[off + 1] = le[1];
        out_bytes[off + 2] = le[0];
        out_bytes[off + 3] = le[1];
    }
    frames
}

#[cfg(target_arch = "powerpc64")]
mod hw {
    use super::*;
    use core::cell::UnsafeCell;
    use core::ptr;
    use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

    #[repr(C, align(256))]
    struct PcmRing([u8; RING_BYTES]);
    #[repr(C, align(256))]
    struct DescRing([u32; DESCR_COUNT * 2]);

    static mut PCM_RING: PcmRing = PcmRing([0; RING_BYTES]);
    static mut DESCR_RING: DescRing = DescRing([0; DESCR_COUNT * 2]);

    struct MixerState {
        voices: [Voice; 4],
    }

    struct GlobalMixer(UnsafeCell<MixerState>);
    // Single-threaded access from CPU 0 only; sound functions never reenter one another.
    unsafe impl Sync for GlobalMixer {}

    static MIXER: GlobalMixer = GlobalMixer(UnsafeCell::new(MixerState {
        voices: [Voice {
            active: false,
            freq_hz: 0,
            amp: 0,
            phase: 0,
            phase_step: 0,
            end_ms: 0,
        }; 4],
    }));

    fn with_mixer<R>(f: impl FnOnce(&mut [Voice; 4]) -> R) -> R {
        unsafe { f(&mut (*MIXER.0.get()).voices) }
    }

    static READY: AtomicBool = AtomicBool::new(false);
    static SPEAKER_ON: AtomicBool = AtomicBool::new(true);
    static CURRENT_HZ: AtomicU32 = AtomicU32::new(0);
    static WPTR: AtomicUsize = AtomicUsize::new(0);

    const SND_BASE: usize = 0xEA00_1600;
    const SMC_BASE: usize = 0xEA00_1000;
    const CACHE_LINE: usize = 128;

    #[inline]
    unsafe fn csr_read32(addr: usize) -> u32 {
        ptr::read_volatile(addr as *const u32).swap_bytes()
    }

    #[inline]
    unsafe fn csr_write32(addr: usize, value: u32) {
        ptr::write_volatile(addr as *mut u32, value.swap_bytes());
        core::arch::asm!("eieio", options(nostack));
    }

    fn flush_range(start: usize, len: usize) {
        let first = start & !(CACHE_LINE - 1);
        let end = (start + len + CACHE_LINE - 1) & !(CACHE_LINE - 1);
        let mut p = first;
        while p < end {
            unsafe { core::arch::asm!("dcbst 0, {0}", in(reg) p, options(nostack)) };
            p += CACHE_LINE;
        }
        unsafe { core::arch::asm!("sync", options(nostack)) };
    }

    fn smc_send(msg: &[u8; 16], tb_hz: u64) -> bool {
        let _ = tb_hz;
        let mut iters: u32 = 2_000_000;
        unsafe {
            while csr_read32(SMC_BASE + 0x84) & 4 == 0 {
                iters = iters.saturating_sub(1);
                if iters == 0 {
                    return false;
                }
            }
            csr_write32(SMC_BASE + 0x84, 4);
            for i in 0..4 {
                let w = u32::from_be_bytes([msg[i * 4], msg[i * 4 + 1], msg[i * 4 + 2], msg[i * 4 + 3]]);
                ptr::write_volatile((SMC_BASE + 0x80) as *mut u32, w);
            }
            core::arch::asm!("sync", options(nostack));
            csr_write32(SMC_BASE + 0x84, 0);
        }
        true
    }

    pub fn power_action(reboot: bool, tb_hz: u64) {
        let msg = if !reboot {
            [0x82u8, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        } else {
            [0x82u8, 0x04, 0x30, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        };
        let _ = smc_send(&msg, tb_hz);
    }

    pub fn init(xenon_hw: bool) {
        if !xenon_hw {
            return;
        }
        let buf_addr = ptr::addr_of!(PCM_RING) as usize;
        let desc_addr = ptr::addr_of!(DESCR_RING) as usize;
        if buf_addr + RING_BYTES > LOW_RAM_LIMIT || desc_addr + 256 > LOW_RAM_LIMIT {
            return;
        }
        unsafe {
            ptr::write_bytes(ptr::addr_of_mut!(PCM_RING.0).cast::<u8>(), 0, RING_BYTES);
            let mut descs = [0u32; DESCR_COUNT * 2];
            for i in 0..DESCR_COUNT {
                descs[i * 2] = ((buf_addr + CHUNK_BYTES * i) as u32).to_le();
                descs[i * 2 + 1] = (0x8000_0000u32 | CHUNK_BYTES as u32).to_le();
            }
            for (i, &word) in descs.iter().enumerate() {
                ptr::write_volatile(ptr::addr_of_mut!(DESCR_RING.0).cast::<u32>().add(i), word);
            }
            flush_range(buf_addr, RING_BYTES);
            flush_range(desc_addr, 256);

            csr_write32(SND_BASE + 8, 0);
            csr_write32(SND_BASE + 8, 0x0200_0000);
            csr_write32(SND_BASE, desc_addr as u32);
            csr_write32(SND_BASE + 8, 0x1D08_001C);
            csr_write32(SND_BASE + 0xC, 0x1C);
        }
        WPTR.store(0, Ordering::Relaxed);
        READY.store(true, Ordering::Relaxed);
    }

    fn unplayed() -> usize {
        let reg = unsafe { csr_read32(SND_BASE + 4) };
        let rptr_descr = (reg & 0x1F) as usize;
        let last_descr = ((reg >> 8) & 0x1F) as usize;
        let cur_len = ((reg >> 16) & 0xFFFF) as usize;
        let mut blocks = last_descr as isize - rptr_descr as isize;
        if blocks < 0 {
            blocks += DESCR_COUNT as isize;
        }
        blocks as usize * CHUNK_BYTES + cur_len
    }

    pub fn is_enabled() -> bool {
        SPEAKER_ON.load(Ordering::Relaxed)
    }

    pub fn set_enabled(on: bool) {
        SPEAKER_ON.store(on, Ordering::Relaxed);
        if !on {
            stop_all();
        }
    }

    pub fn current_hz() -> u32 {
        CURRENT_HZ.load(Ordering::Relaxed)
    }

    fn update_hz_label(voices: &[Voice; 4]) {
        let hz = voices.iter().find(|v| v.active).map_or(0, |v| v.freq_hz);
        CURRENT_HZ.store(hz, Ordering::Relaxed);
    }

    pub fn play_tone(freq: u32, ms: u32, wave: u32, now_ms: u64) {
        if !is_enabled() {
            return;
        }
        with_mixer(|voices| {
            if wave == 3 {
                voices[0].start(freq, ms, 0, now_ms);
                voices[1].start(freq * 5 / 4, ms, 0, now_ms);
                voices[2].start(freq * 3 / 2, ms, 0, now_ms);
            } else if let Some(slot) = voices.iter_mut().find(|v| !v.active) {
                slot.start(freq, ms, wave, now_ms);
            } else {
                voices[0].start(freq, ms, wave, now_ms);
            }
            update_hz_label(voices);
        });
    }

    pub fn stop_all() {
        with_mixer(|voices| {
            for v in voices.iter_mut() {
                v.active = false;
            }
            CURRENT_HZ.store(0, Ordering::Relaxed);
        });
    }

    pub fn poll(now_ms: u64) {
        with_mixer(|voices| {
            for v in voices.iter_mut() {
                if v.active && now_ms >= v.end_ms {
                    v.active = false;
                }
            }
            update_hz_label(voices);
        });
        if !READY.load(Ordering::Relaxed) || !is_enabled() {
            return;
        }
        if unplayed() >= MAX_UNPLAYED {
            return;
        }
        let mut chunk = [0u8; 1024];
        let active = with_mixer(|voices| {
            if voices.iter().all(|v| !v.active) {
                return false;
            }
            render_frames(voices, &mut chunk, now_ms);
            true
        });
        if !active {
            return;
        }
        let wptr = WPTR.load(Ordering::Relaxed);
        unsafe {
            ptr::copy_nonoverlapping(
                chunk.as_ptr(),
                ptr::addr_of_mut!(PCM_RING.0).cast::<u8>().add(wptr),
                chunk.len(),
            );
        }
        flush_range(ptr::addr_of!(PCM_RING) as usize + wptr, chunk.len());
        let next = (wptr + chunk.len()) % RING_BYTES;
        WPTR.store(next, Ordering::Relaxed);
        let cur_descr = (next / CHUNK_BYTES).wrapping_sub(1) & 0x1F;
        unsafe {
            csr_write32(SND_BASE + 4, (cur_descr as u32) << 8);
            let ctrl = csr_read32(SND_BASE + 8);
            csr_write32(SND_BASE + 8, ctrl | 0x0100_0000);
        }
    }
}

#[cfg(target_arch = "powerpc64")]
pub use hw::{current_hz, init, is_enabled, play_tone, poll, power_action, set_enabled, stop_all};
