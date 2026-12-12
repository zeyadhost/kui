//! Bare-metal Intel ICH AC'97 48 kHz 16-bit Stereo PCM Audio Driver.
//!
//! Discovers PCI class `0x04/0x01` (e.g., QEMU `-device AC97` `8086:2415`), initializes the
//! Native Audio Mixer (NAM) and Native Audio Bus Master (NABM), allocates a 32-entry DMA
//! Buffer Descriptor List (BDL) and a 64 KiB contiguous DMA PCM buffer, and synthesizes
//! clean 48 kHz stereo audio with a 64-entry sine LUT and 5 ms linear attack/release envelope.

use core::hint::spin_loop;
use core::ptr::write_volatile;
use core::sync::atomic::{fence, Ordering};
use spin::Mutex;

use crate::arch::gdt_idt::without_interrupts;
use crate::arch::port::{inb, inl, inw, outb, outl, outw};
use crate::drivers::pci::PciDevice;
use crate::mm::{phys_to_virt, pmm};

const DEFAULT_SAMPLE_RATE: u32 = 48_000;
const PCM_DMA_PAGES: usize = 16; // 16 * 4096 = 65,536 bytes = 16,384 stereo frames (~341 ms)
const MAX_STEREO_FRAMES: usize = (PCM_DMA_PAGES * 4096) / 4; // 16,384 stereo frames
const ENVELOPE_FRAMES: usize = 240; // 5 ms @ 48 kHz
const MAX_BDL_ENTRIES: usize = 32;
const RESET_SPIN_LIMIT: usize = 500_000;

// Native Audio Mixer (NAM) register offsets (16-bit I/O ports)
const NAM_RESET: u16 = 0x00;
const NAM_MASTER_VOL: u16 = 0x02;
const NAM_AUX_OUT_VOL: u16 = 0x04;
const NAM_PCM_OUT_VOL: u16 = 0x18;
const NAM_EXT_AUDIO_ID: u16 = 0x28;
const NAM_EXT_AUDIO_CTRL: u16 = 0x2A;
const NAM_PCM_FRONT_DAC_RATE: u16 = 0x2C;

// Native Audio Bus Master (NABM) register offsets
const NABM_PO_BDBAR: u16 = 0x10; // 32-bit physical BDL base address
const NABM_PO_LVI: u16 = 0x15;   // 8-bit Last Valid Index
const NABM_PO_SR: u16 = 0x16;    // 16-bit Status Register
const NABM_PO_CR: u16 = 0x1B;    // 8-bit Control Register
const NABM_GLOB_CNT: u16 = 0x2C; // 32-bit Global Control
const NABM_GLOB_STA: u16 = 0x30; // 32-bit Global Status

// PO_SR bits
const PO_SR_DCH: u16 = 1 << 0;   // DMA Controller Halted
const PO_SR_CLEAR_ALL: u16 = 0x1C; // LVBCI (bit 2) | BCIS (bit 3) | FIFOE (bit 4)

// PO_CR bits
const PO_CR_RPBM: u8 = 1 << 0; // Run/Pause Bus Master
const PO_CR_RR: u8 = 1 << 1;   // Reset Registers

// BDL flags
const BDL_FLAG_BUP: u16 = 1 << 14; // Buffer Underrun Policy: output silence after last valid buffer

/// 64-entry full-period signed 16-bit sine lookup table (`round(sin(2*pi*i/64) * 32767)`).
const SINE_LUT_64: [i16; 64] = [
    0, 3212, 6393, 9512, 12539, 15446, 18204, 20787,
    23170, 25329, 27245, 28898, 30273, 31356, 32137, 32609,
    32767, 32609, 32137, 31356, 30273, 28898, 27245, 25329,
    23170, 20787, 18204, 15446, 12539, 9512, 6393, 3212,
    0, -3212, -6393, -9512, -12539, -15446, -18204, -20787,
    -23170, -25329, -27245, -28898, -30273, -31356, -32137, -32609,
    -32767, -32609, -32137, -31356, -30273, -28898, -27245, -25329,
    -23170, -20787, -18204, -15446, -12539, -9512, -6393, -3212,
];

#[repr(C)]
#[derive(Clone, Copy)]
struct BdlEntry {
    addr: u32,
    samples: u16, // Number of 16-bit mono samples (2 per stereo frame)
    flags: u16,
}

#[derive(Debug, Clone)]
pub struct Ac97Info {
    pub present: bool,
    pub nam_base: u16,
    pub nabm_base: u16,
    pub sample_rate: u32,
    pub playing: bool,
    pub active_hz: u32,
    pub buffers_played: u64,
}

struct Ac97State {
    present: bool,
    nam_base: u16,
    nabm_base: u16,
    sample_rate: u32,
    playing: bool,
    active_hz: u32,
    buffers_played: u64,
    bdl_phys: u32,
    pcm_phys: u32,
}

impl Ac97State {
    const fn empty() -> Self {
        Self {
            present: false,
            nam_base: 0,
            nabm_base: 0,
            sample_rate: DEFAULT_SAMPLE_RATE,
            playing: false,
            active_hz: 0,
            buffers_played: 0,
            bdl_phys: 0,
            pcm_phys: 0,
        }
    }

    fn to_info(&self) -> Ac97Info {
        Ac97Info {
            present: self.present,
            nam_base: self.nam_base,
            nabm_base: self.nabm_base,
            sample_rate: self.sample_rate,
            playing: self.playing,
            active_hz: self.active_hz,
            buffers_played: self.buffers_played,
        }
    }
}

static STATE: Mutex<Ac97State> = Mutex::new(Ac97State::empty());

/// Resets the PCM Out DMA channel and waits (bounded) for the self-clearing RR bit.
unsafe fn reset_pcm_out_channel(nabm: u16) {
    outb(nabm + NABM_PO_CR, 0x00);
    outb(nabm + NABM_PO_CR, PO_CR_RR);
    for _ in 0..RESET_SPIN_LIMIT {
        if (inb(nabm + NABM_PO_CR) & PO_CR_RR) == 0 {
            break;
        }
        spin_loop();
    }
    outw(nabm + NABM_PO_SR, PO_SR_CLEAR_ALL);
}

/// Linearly interpolated lookup into `SINE_LUT_64` from a 32-bit phase accumulator (`0..2^32`).
#[inline(always)]
fn sample_sine(phase: u32) -> i32 {
    let idx = (phase >> 26) as usize; // top 6 bits: 0..63
    let next = (idx + 1) & 63;
    let frac = ((phase >> 10) & 0xFFFF) as i32; // next 16 bits for linear interpolation
    let s0 = SINE_LUT_64[idx] as i32;
    let s1 = SINE_LUT_64[next] as i32;
    s0 + (((s1 - s0) * frac) >> 16)
}

/// Evaluates one audio sample (`-32767..=32767`, pre-scaled for clean headroom) at `phase`.
#[inline(always)]
fn synth_sample(waveform: u8, phase: u32, phase_third: u32, phase_fifth: u32) -> i32 {
    match waveform {
        // 0: Warm pure sine wave (~55% amplitude)
        0 => (sample_sine(phase) * 18_000) >> 15,
        // 1: Smooth triangle wave (~55% amplitude)
        1 => {
            let p = (phase >> 16) as i32; // 0..65535
            let tri = if p < 32_768 {
                (p * 2) - 32_768
            } else {
                98_303 - (p * 2)
            };
            (tri * 18_000) >> 15
        }
        // 2: Soft-leveled square wave (~36% amplitude so loudness matches sine)
        2 => {
            if (phase & 0x8000_0000) == 0 {
                11_800
            } else {
                -11_800
            }
        }
        // 3: Lush Major Triad Chord (root + major third 5:4 + perfect fifth 3:2)
        _ => {
            let root = sample_sine(phase);
            let third = sample_sine(phase_third);
            let fifth = sample_sine(phase_fifth);
            let mix = (root + third + fifth) / 3;
            (mix * 19_000) >> 15
        }
    }
}

/// Computes the 32-bit phase increment per sample for `hz` at `sample_rate`.
#[inline(always)]
pub(super) fn phase_step(hz: u32, sample_rate: u32) -> u32 {
    let sr = sample_rate.max(8_000) as u64;
    (((hz as u64) << 32) / sr) as u32
}

/// Writes `count` stereo frames into `dst` starting at `(p1, p2, p3)` with optional fade-in/out.
/// Returns the updated phase accumulators `(p1, p2, p3)`.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_stereo_chunk(
    dst: &mut [i16],
    count: usize,
    waveform: u8,
    mut p1: u32,
    mut p2: u32,
    mut p3: u32,
    step1: u32,
    step2: u32,
    step3: u32,
    fade_in: bool,
    fade_out: bool,
) -> (u32, u32, u32) {
    let ramp_in = if fade_in {
        ENVELOPE_FRAMES.min(count / 2).max(1)
    } else {
        0
    };
    let ramp_out = if fade_out {
        ENVELOPE_FRAMES.min(count / 2).max(1)
    } else {
        0
    };

    for i in 0..count {
        let mut s = synth_sample(waveform, p1, p2, p3);
        if fade_in && i < ramp_in {
            s = (s * (i as i32)) / (ramp_in as i32);
        }
        if fade_out && i >= count - ramp_out {
            let rem = (count - 1).saturating_sub(i);
            s = (s * (rem as i32)) / (ramp_out as i32);
        }
        let sample = s.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let base = i * 2;
        dst[base] = sample;
        dst[base + 1] = sample;

        p1 = p1.wrapping_add(step1);
        p2 = p2.wrapping_add(step2);
        p3 = p3.wrapping_add(step3);
    }

    (p1, p2, p3)
}

/// Discovers and initializes an Intel ICH AC'97 PCI Audio Controller.
pub fn init(pci_devices: &[PciDevice]) -> Ac97Info {
    let Some(dev) = pci_devices
        .iter()
        .find(|d| d.class_code == 0x04 && d.subclass == 0x01)
    else {
        crate::serial_println!("[kui] AC97: no AC'97 audio controller found on PCI");
        return info();
    };

    dev.enable_bus_master_io();
    let bar0 = dev.read_bar(0);
    let bar1 = dev.read_bar(1);
    if !bar0.is_io || !bar1.is_io || bar0.base == 0 || bar1.base == 0
        || bar0.base > 0xFFFF || bar1.base > 0xFFFF
    {
        crate::serial_println!(
            "[kui] AC97: invalid I/O BARs (BAR0={:#x} io={}, BAR1={:#x} io={})",
            bar0.base,
            bar0.is_io,
            bar1.base,
            bar1.is_io
        );
        return info();
    }

    let nam = bar0.base as u16;
    let nabm = bar1.base as u16;

    // Allocate 1 page for 32-entry BDL and 16 contiguous pages (64 KiB) for PCM DMA buffer.
    let Some(bdl_phys64) = pmm::alloc_dma32(1) else {
        crate::serial_println!("[kui] AC97: failed to allocate BDL DMA frame");
        return info();
    };
    let Some(pcm_phys64) = pmm::alloc_dma32(PCM_DMA_PAGES) else {
        pmm::free_contiguous(bdl_phys64, 1);
        crate::serial_println!("[kui] AC97: failed to allocate 64 KiB PCM DMA buffer");
        return info();
    };

    // AC'97 bus master descriptors use 32-bit physical addresses.
    if bdl_phys64.saturating_add(4096) > 0xFFFF_FFFF
        || pcm_phys64.saturating_add((PCM_DMA_PAGES * 4096) as u64) > 0xFFFF_FFFF
    {
        pmm::free_contiguous(bdl_phys64, 1);
        pmm::free_contiguous(pcm_phys64, PCM_DMA_PAGES);
        crate::serial_println!(
            "[kui] AC97: DMA buffers outside 32-bit address space (bdl={:#x}, pcm={:#x})",
            bdl_phys64,
            pcm_phys64
        );
        return info();
    }

    let actual_rate = unsafe {
        // 1. Cold reset via NABM Global Control (deassert cold reset, wake primary codec).
        outl(nabm + NABM_GLOB_CNT, 0x02);
        // Wait (bounded) for Primary Codec Ready (GLOB_STA bit 8) plus a short settle spin.
        for _ in 0..RESET_SPIN_LIMIT {
            if (inl(nabm + NABM_GLOB_STA) & (1 << 8)) != 0 {
                break;
            }
            spin_loop();
        }
        for _ in 0..20_000 {
            spin_loop();
        }

        // 2. Reset mixer registers.
        outw(nam + NAM_RESET, 0);

        // 3. Unmute Master Volume, Aux Out Volume, and PCM Out Volume (0 dB attenuation).
        outw(nam + NAM_MASTER_VOL, 0x0000);
        outw(nam + NAM_AUX_OUT_VOL, 0x0000);
        outw(nam + NAM_PCM_OUT_VOL, 0x0000);

        // 4. Enable Variable Rate Audio (VRA) if supported and program 48 kHz Front DAC rate.
        let ext_id = inw(nam + NAM_EXT_AUDIO_ID);
        if (ext_id & 0x0001) != 0 {
            let ext_ctrl = inw(nam + NAM_EXT_AUDIO_CTRL);
            outw(nam + NAM_EXT_AUDIO_CTRL, ext_ctrl | 0x0001);
        }
        outw(nam + NAM_PCM_FRONT_DAC_RATE, DEFAULT_SAMPLE_RATE as u16);
        let rate_readback = inw(nam + NAM_PCM_FRONT_DAC_RATE) as u32;

        // 5. Reset PCM Out DMA channel cleanly.
        reset_pcm_out_channel(nabm);

        if rate_readback >= 8_000 {
            rate_readback
        } else {
            DEFAULT_SAMPLE_RATE
        }
    };

    let snapshot = without_interrupts(|| {
        let mut st = STATE.lock();
        st.present = true;
        st.nam_base = nam;
        st.nabm_base = nabm;
        st.sample_rate = actual_rate;
        st.playing = false;
        st.active_hz = 0;
        st.buffers_played = 0;
        st.bdl_phys = bdl_phys64 as u32;
        st.pcm_phys = pcm_phys64 as u32;
        st.to_info()
    });

    crate::serial_println!(
        "[kui] AC97: {:04x}:{:04x} online | NAM={:#06x} NABM={:#06x} rate={} Hz BDL={:#x} PCM={:#x}",
        dev.vendor_id,
        dev.device_id,
        nam,
        nabm,
        actual_rate,
        bdl_phys64,
        pcm_phys64
    );

    snapshot
}

/// Set the native stereo master gain. AC'97 uses attenuation in 1.5 dB steps.
pub fn set_output(level: u8, balance: i8) -> Option<u16> {
    if let Some(output)=super::hda::set_output(level,balance) {return Some(output)}
    let level = u32::from(level.min(100));
    let balance = i32::from(balance.clamp(-100, 100));
    let left = level * (100 - balance.max(0)) as u32;
    let right = level * (100 + balance.min(0)) as u32;
    let register = if level == 0 {
        0x8000
    } else {
        (master_attenuation(left) << 8) | master_attenuation(right)
    };
    without_interrupts(|| {
        let st = STATE.lock();
        st.present.then(|| unsafe {
            let port = st.nam_base + NAM_MASTER_VOL;
            outw(port, register);
            inw(port)
        })
    })
}

fn master_attenuation(gain: u32) -> u16 {
    let gain = gain * 100;
    let mut threshold = 917_276; // Half a 1.5 dB step below unity gain.
    for step in 0..31 {
        if gain >= threshold {
            return step;
        }
        threshold = threshold * 841 / 1000;
    }
    31
}

/// Synthesizes and plays a 48 kHz 16-bit stereo PCM tone or chord via AC'97 bus-master DMA.
///
/// `waveform`: `0` = sine, `1` = triangle, `2` = square, `3` = major triad chord.
/// Returns `true` if AC'97 hardware is present and playback started; `false` otherwise.
pub fn play_tone(hz: u32, ms: u32, waveform: u8) -> bool {
    let clamped_hz = hz.clamp(55, 8_000);
    let clamped_ms = ms.clamp(20, 1_200);
    if super::hda::play(clamped_hz,clamped_ms,waveform){return true}

    without_interrupts(|| {
        let mut st = STATE.lock();
        if !st.present {
            return false;
        }

        let nabm = st.nabm_base;
        let sample_rate = st.sample_rate.max(8_000);
        let bdl_phys = st.bdl_phys;
        let pcm_phys = st.pcm_phys;

        // Halt and reset PCM Out channel before reprogramming BDL/PCM memory.
        unsafe {
            reset_pcm_out_channel(nabm);
        }

        let total_frames = ((sample_rate as u64 * clamped_ms as u64) / 1000) as usize;
        let step1 = phase_step(clamped_hz, sample_rate);
        let step2 = phase_step((clamped_hz * 5) / 4, sample_rate); // Major third
        let step3 = phase_step((clamped_hz * 3) / 2, sample_rate); // Perfect fifth

        let pcm_slice = unsafe {
            core::slice::from_raw_parts_mut(
                phys_to_virt(pcm_phys as u64) as *mut i16,
                MAX_STEREO_FRAMES * 2,
            )
        };
        let bdl_ptr = phys_to_virt(bdl_phys as u64) as *mut BdlEntry;

        let num_entries: usize = if total_frames <= MAX_STEREO_FRAMES {
            // Single-shot buffer: fits completely inside our 64 KiB DMA buffer (~341 ms).
            let frames = total_frames.max(ENVELOPE_FRAMES * 2).min(MAX_STEREO_FRAMES);
            let _ = write_stereo_chunk(
                pcm_slice,
                frames,
                waveform,
                0,
                0,
                0,
                step1,
                step2,
                step3,
                true,
                true,
            );
            unsafe {
                write_volatile(
                    bdl_ptr,
                    BdlEntry {
                        addr: pcm_phys,
                        samples: (frames * 2) as u16,
                        flags: BDL_FLAG_BUP,
                    },
                );
            }
            1
        } else {
            // Multi-descriptor seamless playback for durations up to 1200 ms:
            // Partition the 64 KiB DMA buffer into [Attack | Sustain (looped via BDL) | Release].
            // Pick exact integer cycle counts (multiples of 4 cycles for major triad 4:5:6)
            // so looped sustain boundaries wrap with near-zero phase error (zero clicks/pops).
            let attack_frames = 2_048usize;
            let release_frames = 2_048usize;
            let max_sustain_chunk = MAX_STEREO_FRAMES - attack_frames - release_frames;

            let desired_sustain = total_frames.saturating_sub(attack_frames + release_frames);
            let max_loop_entries = MAX_BDL_ENTRIES - 2; // Reserve slot 0 (attack) and last slot (release)
            let reps = ((desired_sustain + max_sustain_chunk - 1) / max_sustain_chunk)
                .clamp(1, max_loop_entries);
            let raw_chunk = (desired_sustain / reps).clamp(ENVELOPE_FRAMES * 2, max_sustain_chunk);

            let raw_cycles = ((raw_chunk as u64) * (clamped_hz as u64) / (sample_rate as u64)).max(1);
            let aligned_cycles = if waveform >= 3 {
                ((raw_cycles / 4).max(1)) * 4
            } else {
                raw_cycles
            };
            let exact_frames = ((aligned_cycles * (sample_rate as u64) + (clamped_hz as u64) / 2)
                / (clamped_hz as u64)) as usize;
            let sustain_frames = exact_frames.clamp(ENVELOPE_FRAMES * 2, max_sustain_chunk);

            // 1. Attack chunk at offset 0.
            let (p1, p2, p3) = write_stereo_chunk(
                &mut pcm_slice[0..attack_frames * 2],
                attack_frames,
                waveform,
                0,
                0,
                0,
                step1,
                step2,
                step3,
                true,
                false,
            );

            // 2. Sustain loop chunk immediately following attack.
            let sustain_off_samples = attack_frames * 2;
            let (p1, p2, p3) = write_stereo_chunk(
                &mut pcm_slice[sustain_off_samples..sustain_off_samples + sustain_frames * 2],
                sustain_frames,
                waveform,
                p1,
                p2,
                p3,
                step1,
                step2,
                step3,
                false,
                false,
            );

            // 3. Release chunk immediately following sustain.
            let release_off_samples = (attack_frames + sustain_frames) * 2;
            let _ = write_stereo_chunk(
                &mut pcm_slice[release_off_samples..release_off_samples + release_frames * 2],
                release_frames,
                waveform,
                p1,
                p2,
                p3,
                step1,
                step2,
                step3,
                false,
                true,
            );

            let sustain_phys = pcm_phys + (attack_frames * 4) as u32;
            let release_phys = pcm_phys + ((attack_frames + sustain_frames) * 4) as u32;

            unsafe {
                write_volatile(
                    bdl_ptr.add(0),
                    BdlEntry {
                        addr: pcm_phys,
                        samples: (attack_frames * 2) as u16,
                        flags: 0,
                    },
                );
                for i in 0..reps {
                    write_volatile(
                        bdl_ptr.add(1 + i),
                        BdlEntry {
                            addr: sustain_phys,
                            samples: (sustain_frames * 2) as u16,
                            flags: 0,
                        },
                    );
                }
                write_volatile(
                    bdl_ptr.add(1 + reps),
                    BdlEntry {
                        addr: release_phys,
                        samples: (release_frames * 2) as u16,
                        flags: BDL_FLAG_BUP,
                    },
                );
            }
            reps + 2
        };

        let lvi = (num_entries.saturating_sub(1)).min(MAX_BDL_ENTRIES - 1) as u8;
        fence(Ordering::SeqCst);

        unsafe {
            outl(nabm + NABM_PO_BDBAR, bdl_phys);
            outw(nabm + NABM_PO_SR, PO_SR_CLEAR_ALL);
            outb(nabm + NABM_PO_LVI, lvi);
            outb(nabm + NABM_PO_CR, PO_CR_RPBM);
        }

        st.playing = true;
        st.active_hz = clamped_hz;
        st.buffers_played = st.buffers_played.saturating_add(num_entries as u64);
        true
    })
}

/// Immediately halts PCM Out DMA and resets the channel.
pub fn stop() {
    super::hda::stop();
    without_interrupts(|| {
        let mut st = STATE.lock();
        if !st.present {
            return;
        }
        let nabm = st.nabm_base;
        unsafe {
            reset_pcm_out_channel(nabm);
        }
        st.playing = false;
        st.active_hz = 0;
    });
}

/// Polls PCM Out status (`PO_SR.DCH`) to mark playback complete once DMA finishes.
pub fn poll() {
    super::hda::poll();
    without_interrupts(|| {
        let mut st = STATE.lock();
        if !st.present || !st.playing {
            return;
        }
        let sr = unsafe { inw(st.nabm_base + NABM_PO_SR) };
        if (sr & PO_SR_DCH) != 0 {
            unsafe {
                outw(st.nabm_base + NABM_PO_SR, PO_SR_CLEAR_ALL);
            }
            st.playing = false;
            st.active_hz = 0;
        }
    });
}

/// Returns a snapshot of the AC'97 controller and playback state.
pub fn info() -> Ac97Info {
    without_interrupts(|| STATE.lock().to_info())
}


pub fn audio_name()->&'static str {
    if super::hda::present(){"HD Audio"}else if info().present{"AC97 PCM"}else{"PC speaker"}
}
