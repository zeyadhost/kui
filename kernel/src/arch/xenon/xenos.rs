//! Xbox 360 Xenos display scanout driver (32x32 tiled BGRA framebuffer).
//!
//! Pure tiling, pixel packing, and register validation helpers compile on the host
//! as well so `openui-core/tests/xenon.rs` verifies the exact kernel code.

#[cfg(target_arch = "powerpc64")]
use alloc::{vec, vec::Vec};

/// Standard physical Xenos framebuffer address configured by XeLL Reloaded (480 MiB).
pub const DEFAULT_FB_BASE: usize = 0x1E00_0000;
/// entry.S disables data translation. XeLL's PCI range maps BAR0 into
/// the SoC window (0x200_ec800000). EA bit 0 bypasses the HRMOR offset.
pub const XENOS_MMIO_BASE: usize = 0x8000_0200_EC80_0000;
/// `D1GRPH_PRIMARY_SURFACE_ADDRESS` (`0x1844 * 4`).
pub const REG_PRIMARY_SURFACE_ADDR: usize = 0x6110;
const REG_PITCH: usize = 0x6120;
const REG_VIEWPORT_SIZE: usize = 0x6584;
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
    Viewport,
    DefaultFallback,
    HdFallback,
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

#[derive(Debug, Clone, Copy)]
pub struct DisplayRegs {
    pub base: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub viewport: u32,
}

impl DisplayRegs {
    pub fn read(read: impl Fn(usize) -> u32) -> Self {
        Self {
            base: read(XENOS_MMIO_BASE + REG_PRIMARY_SURFACE_ADDR),
            width: read(XENOS_MMIO_BASE + REG_X_END),
            height: read(XENOS_MMIO_BASE + REG_Y_END),
            pitch: read(XENOS_MMIO_BASE + REG_PITCH),
            viewport: read(XENOS_MMIO_BASE + REG_VIEWPORT_SIZE),
        }
    }

    pub fn mode(self, hd_fallback: bool) -> XenosMode {
        // XeLL's 480 MiB memory node excludes the reserved video region.
        const XENON_RAM_END: u64 = 512 << 20;
        // XeLL programs both the graphics plane and the scaler viewport.
        // Prefer the plane, since other firmware may use a scaled viewport.
        for (width, height, origin) in [
            (self.width, self.height, ScanoutOrigin::XenosRegs),
            (self.viewport >> 16, self.viewport & 0xffff, ScanoutOrigin::Viewport),
        ] {
            if let Some(mut mode) =
                validate_display_regs(self.base, width, height, self.pitch, XENON_RAM_END)
            {
                mode.origin = origin;
                return mode;
            }
        }

        // Only use the reserved XeLL surface when the register tuple is invalid.
        let (width, height, origin) = if hd_fallback {
            (1280, 720, ScanoutOrigin::HdFallback)
        } else {
            (DEFAULT_WIDTH, DEFAULT_HEIGHT, ScanoutOrigin::DefaultFallback)
        };
        XenosMode {
            base: DEFAULT_FB_BASE,
            width,
            height,
            stride_w: tile_stride(width),
            stride_h: tile_stride(height),
            origin,
        }
    }
}

/// D1GRPH_PITCH is in pixels. Bound the padded surface, including the last tile row.
pub fn validate_display_regs(
    base: u32,
    width: u32,
    height: u32,
    pitch: u32,
    ram_limit: u64,
) -> Option<XenosMode> {
    let base = base as usize;
    let width = width as usize;
    let height = height as usize;
    if !(MIN_WIDTH..=MAX_WIDTH).contains(&width) || !(MIN_HEIGHT..=MAX_HEIGHT).contains(&height) {
        return None;
    }
    if base < MIN_FB_BASE || base % 4096 != 0 {
        return None;
    }
    let stride_w = match pitch {
        0 | u32::MAX => tile_stride(width),
        p if (width..=MAX_WIDTH).contains(&(p as usize)) => tile_stride(p as usize),
        _ => return None,
    };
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

pub const POLL_MS: u64 = 4;

/// Input and cursor updates run independently of the desktop's paint budget.
#[derive(Default)]
pub struct DesktopClock {
    next_paint: u64,
    buttons: (bool, bool, bool),
}

impl DesktopClock {
    pub fn due(&mut self, now: u64, buttons: (bool, bool, bool), keys: bool, wheel: i32) -> bool {
        let edge = self.buttons != buttons;
        self.buttons = buttons;
        edge || keys || wheel != 0 || now >= self.next_paint
    }

    pub fn painted(&mut self, start: u64, end: u64, animating: bool) {
        let interval = if self.buttons.0 { 16 } else if animating { 30 } else { 50 };
        // Even an over-budget frame must leave time for cursor-only polls.
        self.next_paint = (start + interval).max(end + POLL_MS * 2);
    }
}

/// Each bit covers a single contiguous 4 KiB macro-tile. Even a padded
/// 1920-wide display needs only 60 bits per tile row.
#[derive(Debug)]
pub struct DirtyTiles([u64; MAX_HEIGHT.div_ceil(32)]);

impl DirtyTiles {
    pub fn new() -> Self {
        Self([0; MAX_HEIGHT.div_ceil(32)])
    }

    #[inline]
    fn mark(&mut self, x: usize, y: usize) {
        self.0[y / 32] |= 1 << (x / 32);
    }

    pub fn visit(&self, stride_w: usize, mut emit: impl FnMut(usize)) {
        for (row, &bits) in self.0.iter().enumerate() {
            let mut pending = bits;
            while pending != 0 {
                let col = pending.trailing_zeros() as usize;
                emit(row * 32 * stride_w + col * 1024);
                pending &= pending - 1;
            }
        }
    }
}

/// The saved scene never contains the pointer. Restore the old footprint
/// before drawing the new one, including when they overlap.
pub fn composite_cursor(
    mode: XenosMode,
    scene: &[u32],
    old: Option<(usize, usize)>,
    new: Option<(usize, usize)>,
    dirty: &mut DirtyTiles,
    mut write: impl FnMut(usize, u32),
) {
    for (position, erase) in [(old, true), (new, false)] {
        let Some((x, y)) = position else { continue };
        crate::gfx::framebuffer::visit_cursor(x, y, mode.width, mode.height, |xx, yy, color| {
            let pixel = if erase { scene[yy * mode.width + xx] } else { color };
            write(tile_index(xx, yy, mode.stride_w), pack_bgra_be(pixel));
            dirty.mark(xx, yy);
        });
    }
}

#[cfg(target_arch = "powerpc64")]
pub struct XenosScanout {
    mode: XenosMode,
    pub(super) registers: Option<DisplayRegs>,
    target: *mut u32,
    _scratch: Vec<u32>,
    previous: Option<Vec<u32>>,
    cursor: Option<(usize, usize)>,
}

#[cfg(target_arch = "powerpc64")]
impl XenosScanout {
    /// Probes Xenos MMIO registers when running on Xenon/Xbox 360 hardware, or falls
    /// back cleanly to default `0x1E000000` (direct Xenon ELF) or scratch RAM (QEMU).
    pub fn probe(xenon_hw: bool, xell_handoff: bool) -> Self {
        let registers = xenon_hw.then(|| unsafe {
            core::arch::asm!("sync", options(nostack));
            let regs = DisplayRegs::read(|addr| core::ptr::read_volatile(addr as *const u32));
            core::arch::asm!("eieio", options(nostack));
            regs
        });
        let mode = if let Some(regs) = registers {
            let hd = xell_handoff && option_env!("KUI_XENON_FALLBACK") == Some("720p");
            regs.mode(hd)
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
            registers,
            target,
            _scratch: scratch,
            previous: None,
            cursor: None,
        }
    }

    pub fn mode(&self) -> XenosMode {
        self.mode
    }

    /// None for the scene means that only the cursor can have changed.
    pub fn present(&mut self, scene: Option<&[u32]>, cursor: Option<(usize, usize)>) {
        if scene.is_none() && self.cursor == cursor {
            return;
        }
        let mode = self.mode;
        let target = self.target;
        let first = self.previous.is_none();
        let saved = self.previous.get_or_insert_with(|| vec![0; mode.width * mode.height]);
        let mut dirty = DirtyTiles::new();
        let write = |index: usize, word: u32| unsafe {
            target.add(index).write_volatile(word);
        };
        if let Some(pixels) = scene {
            assert!(pixels.len() >= saved.len());
            // Compare words once. The bare-metal memcmp walks one byte at a
            // time, and a span between distant changes can cover a whole row.
            for (y, row) in saved.chunks_exact_mut(mode.width).enumerate() {
                let src = &pixels[y * mode.width..][..mode.width];
                for (x, (dst, &rgb)) in row.iter_mut().zip(src).enumerate() {
                    if first || *dst != rgb {
                        *dst = rgb;
                        write(tile_index(x, y, mode.stride_w), pack_bgra_be(rgb));
                        dirty.mark(x, y);
                    }
                }
            }
            if first {
                for y in mode.height..mode.stride_h {
                    for x in 0..mode.stride_w {
                        write(tile_index(x, y, mode.stride_w), pack_bgra_be(0));
                        dirty.mark(x, y);
                    }
                }
            }
        }
        let old = if self.cursor == cursor { None } else { self.cursor };
        composite_cursor(mode, saved, old, cursor, &mut dirty, write);
        self.cursor = cursor;
        if mode.origin != ScanoutOrigin::ScratchRam {
            flush_dirty_tiles(mode, &dirty);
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
fn flush_dirty_tiles(mode: XenosMode, dirty: &DirtyTiles) {
    dirty.visit(mode.stride_w, |offset| {
        let start = mode.base + offset * 4;
        for addr in (start..start + 4096).step_by(CACHELINE_BYTES) {
            unsafe {
                core::arch::asm!("dcbst 0, {0}", in(reg) addr, options(nostack));
            }
        }
    });
    unsafe {
        core::arch::asm!("sync", options(nostack));
    }
}
