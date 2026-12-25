//! Xbox 360 Xenos display scanout driver (`0xEC806100` / 32x32 tiled BGRA framebuffer).
//!
//! Pure tiling, pixel packing, and register validation helpers compile on the host
//! as well so `openui-core/tests/xenon.rs` verifies the exact kernel code.

#[cfg(target_arch = "powerpc64")]
use alloc::{vec, vec::Vec};

/// Standard physical Xenos framebuffer address configured by XeLL Reloaded (480 MiB).
pub const DEFAULT_FB_BASE: usize = 0x1E00_0000;
/// Xenos GPU BAR0 MMIO base address.
pub const XENOS_MMIO_BASE: usize = 0xEC80_0000;
/// `D1GRPH_PRIMARY_SURFACE_ADDRESS` (`0x1844 * 4`).
pub const REG_PRIMARY_SURFACE_ADDR: usize = 0x6110;
/// `D1GRPH_X_END` (`0x184D * 4`).
pub const REG_X_END: usize = 0x6134;
/// `D1GRPH_Y_END` (`0x184E * 4`).
pub const REG_Y_END: usize = 0x6138;

pub const DEFAULT_WIDTH: usize = 640;
pub const DEFAULT_HEIGHT: usize = 480;
pub const MIN_WIDTH: usize = 320;
pub const MAX_WIDTH: usize = 1920;
pub const MIN_HEIGHT: usize = 240;
pub const MAX_HEIGHT: usize = 1080;
const MIN_FB_BASE: usize = 0x0400_0000;
#[cfg(target_arch = "powerpc64")]
const CACHELINE_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanoutOrigin {
    XenosRegs,
    DefaultFallback,
    ScratchRam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XenosMode {
    pub base: usize,
    pub width: usize,
    pub height: usize,
    pub stride_w: usize,
    pub stride_h: usize,
    pub origin: ScanoutOrigin,
}


/// Rounds a display dimension up to Xenos's 32-pixel macro-tile granularity.
#[inline]
pub const fn tile_stride(dim: usize) -> usize {
    (dim + 31) & !31
}

/// Maps linear `(x, y)` to a `u32` pixel index inside Xenos's 32x32 tiled framebuffer.
///
/// Matches libxenon's `console_pset32` and the Xenon GPU surface layout.
#[inline]
pub const fn tile_index(x: usize, y: usize, stride_w: usize) -> usize {
    (((y >> 5) * 32 * stride_w)
        + ((x >> 5) << 10)
        + (x & 3)
        + ((y & 1) << 2)
        + (((x & 31) >> 2) << 3)
        + (((y & 31) >> 1) << 6))
        ^ ((y & 8) << 2)
}

/// Encodes `0x00RRGGBB` into the big-endian `u32` whose memory bytes are `[B, G, R, 0xFF]`.
#[inline]
pub const fn pack_bgra_be(rgb: u32) -> u32 {
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    (b << 24) | (g << 16) | (r << 8) | 0xFF
}

/// Inverse of [`pack_bgra_be`], returning `0x00RRGGBB`.
#[inline]
pub const fn decode_bgra_be(word: u32) -> u32 {
    let b = (word >> 24) & 0xFF;
    let g = (word >> 16) & 0xFF;
    let r = (word >> 8) & 0xFF;
    (r << 16) | (g << 8) | b
}

/// Validates raw Xenos display registers (`D1GRPH_PRIMARY_SURFACE_ADDRESS`,
/// `D1GRPH_X_END`, `D1GRPH_Y_END`) against physical RAM bounds.
pub fn validate_display_regs(base: u32, width: u32, height: u32, ram_limit: u64) -> Option<XenosMode> {
    let base = base as usize;
    let width = width as usize;
    let height = height as usize;
    if !(MIN_WIDTH..=MAX_WIDTH).contains(&width) || !(MIN_HEIGHT..=MAX_HEIGHT).contains(&height) {
        return None;
    }
    if base < MIN_FB_BASE || base % 4096 != 0 {
        return None;
    }
    let stride_w = tile_stride(width);
    let stride_h = tile_stride(height);
    let bytes = stride_w.checked_mul(stride_h)?.checked_mul(4)?;
    let end = (base as u64).checked_add(bytes as u64)?;
    if end > ram_limit {
        return None;
    }
    Some(XenosMode {
        base,
        width,
        height,
        stride_w,
        stride_h,
        origin: ScanoutOrigin::XenosRegs,
    })
}

/// Blits a linear `0x00RRGGBB` buffer into a Xenos 32x32 tiled `u32` buffer.
/// Exercised directly by the host unit tests in `openui-core/tests/xenon.rs`.
#[cfg_attr(target_arch = "powerpc64", allow(dead_code))]
pub fn blit_tiled_slice(src_rgb: &[u32], width: usize, height: usize, dst_tiled: &mut [u32]) {
    let stride_w = tile_stride(width);
    let stride_h = tile_stride(height);
    assert!(src_rgb.len() >= width * height);
    assert!(dst_tiled.len() >= stride_w * stride_h);
    for y in 0..height {
        let row = &src_rgb[y * width..(y + 1) * width];
        let tile_row = (y >> 5) * 32 * stride_w;
        let sub_y = ((y & 1) << 2) | (((y & 31) >> 1) << 6);
        let xor_y = (y & 8) << 2;
        for (x, &rgb) in row.iter().enumerate() {
            let idx = (tile_row + ((x >> 5) << 10) + (x & 3) + (((x & 31) >> 2) << 3) + sub_y) ^ xor_y;
            dst_tiled[idx] = pack_bgra_be(rgb);
        }
    }
}

#[cfg(target_arch = "powerpc64")]
pub struct XenosScanout {
    mode: XenosMode,
    target: *mut u32,
    _scratch: Vec<u32>,
    previous: Option<Vec<u32>>,
}

#[cfg(target_arch = "powerpc64")]
impl XenosScanout {
    /// Probes Xenos MMIO registers when running on Xenon/Xbox 360 hardware, or falls
    /// back cleanly to default `0x1E000000` (direct Xenon ELF) or scratch RAM (QEMU).
    pub fn probe(ram_size: u64, xenon_hw: bool) -> Self {
        let ram_limit = ram_size.max(0x2000_0000);
        let mode = if xenon_hw {
            let (base, width, height) = unsafe {
                core::arch::asm!("sync", options(nostack));
                let b = core::ptr::read_volatile((XENOS_MMIO_BASE + REG_PRIMARY_SURFACE_ADDR) as *const u32);
                let w = core::ptr::read_volatile((XENOS_MMIO_BASE + REG_X_END) as *const u32);
                let h = core::ptr::read_volatile((XENOS_MMIO_BASE + REG_Y_END) as *const u32);
                core::arch::asm!("eieio", options(nostack));
                (b, w, h)
            };
            validate_display_regs(base, width, height, ram_limit).unwrap_or(XenosMode {
                base: DEFAULT_FB_BASE,
                width: DEFAULT_WIDTH,
                height: DEFAULT_HEIGHT,
                stride_w: tile_stride(DEFAULT_WIDTH),
                stride_h: tile_stride(DEFAULT_HEIGHT),
                origin: ScanoutOrigin::DefaultFallback,
            })
        } else {
            XenosMode {
                base: 0,
                width: DEFAULT_WIDTH,
                height: DEFAULT_HEIGHT,
                stride_w: tile_stride(DEFAULT_WIDTH),
                stride_h: tile_stride(DEFAULT_HEIGHT),
                origin: ScanoutOrigin::ScratchRam,
            }
        };

        let mut scratch = Vec::new();
        let (target, mode) = if mode.origin == ScanoutOrigin::ScratchRam {
            scratch = vec![0u32; mode.stride_w * mode.stride_h];
            let ptr = scratch.as_mut_ptr();
            let mut m = mode;
            m.base = ptr as usize;
            (ptr, m)
        } else {
            (mode.base as *mut u32, mode)
        };

        Self {
            mode,
            target,
            _scratch: scratch,
            previous: None,
        }
    }

    pub fn mode(&self) -> XenosMode {
        self.mode
    }

    /// Presents a linear `0x00RRGGBB` pixel buffer into the Xenos 32x32 tiled surface
    /// with per-row dirty spans and 128-byte cacheline `dcbst` + `sync` flushes.
    pub fn present_slice(&mut self, pixels: &[u32]) {
        let w = self.mode.width;
        let h = self.mode.height;
        assert!(pixels.len() >= w * h);
        let stride_w = self.mode.stride_w;
        let first = self.previous.is_none();
        let previous = self
            .previous
            .get_or_insert_with(|| vec![0u32; w * h]);

        let mut dirty_strips: u64 = 0;
        for y in 0..h {
            let row_off = y * w;
            let row = &pixels[row_off..row_off + w];
            let old = &mut previous[row_off..row_off + w];

            let (left, right) = if first {
                (0, w)
            } else if row == &old[..] {
                continue;
            } else {
                let left = row.iter().zip(old.iter()).take_while(|(a, b)| a == b).count();
                let right = w
                    - row.iter().zip(old.iter()).rev().take_while(|(a, b)| a == b).count();
                (left, right)
            };

            let tile_row = (y >> 5) * 32 * stride_w;
            let sub_y = ((y & 1) << 2) | (((y & 31) >> 1) << 6);
            let xor_y = (y & 8) << 2;

            for x in left..right {
                let rgb = row[x] & 0x00FF_FFFF;
                old[x] = rgb;
                let idx = (tile_row + ((x >> 5) << 10) + (x & 3) + (((x & 31) >> 2) << 3) + sub_y) ^ xor_y;
                unsafe {
                    self.target.add(idx).write_volatile(pack_bgra_be(rgb));
                }
            }
            dirty_strips |= 1u64 << ((y >> 5) & 63);
        }

        if first && self.mode.stride_h > h {
            for y in h..self.mode.stride_h {
                for x in 0..stride_w {
                    let idx = tile_index(x, y, stride_w);
                    unsafe {
                        self.target.add(idx).write_volatile(pack_bgra_be(0));
                    }
                }
                dirty_strips |= 1u64 << ((y >> 5) & 63);
            }
        }

        if dirty_strips != 0 && self.mode.origin != ScanoutOrigin::ScratchRam {
            flush_dirty_strips(self.target as usize, stride_w, self.mode.stride_h, dirty_strips);
        }
    }

    /// Reads back the decoded `0x00RRGGBB` pixel at `(x, y)` from the tiled scanout surface.
    pub fn read_pixel(&self, x: usize, y: usize) -> u32 {
        let idx = tile_index(x, y, self.mode.stride_w);
        let raw = unsafe {
            core::arch::asm!("sync", options(nostack));
            self.target.add(idx).read_volatile()
        };
        decode_bgra_be(raw)
    }
}

#[cfg(target_arch = "powerpc64")]
fn flush_dirty_strips(base: usize, stride_w: usize, stride_h: usize, dirty_strips: u64) {
    let strip_bytes = stride_w * 32 * 4;
    let strip_count = (stride_h / 32).min(64);
    for strip in 0..strip_count {
        if dirty_strips & (1u64 << strip) == 0 {
            continue;
        }
        let start = (base + strip * strip_bytes) & !(CACHELINE_BYTES - 1);
        let end = base + (strip + 1) * strip_bytes;
        let mut addr = start;
        while addr < end {
            unsafe {
                core::arch::asm!("dcbst 0, {0}", in(reg) addr, options(nostack));
            }
            addr += CACHELINE_BYTES;
        }
    }
    unsafe {
        core::arch::asm!("sync", options(nostack));
    }
}
