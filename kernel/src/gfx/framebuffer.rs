use alloc::vec;
use alloc::vec::Vec;

use crate::gfx::{font, typography::{self, TextFace}};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    #[inline]
    pub fn intersect(&self, other: Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.w).min(other.x + other.w);
        let y1 = (self.y + self.h).min(other.y + other.h);
        if x1 > x0 && y1 > y0 {
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        } else {
            None
        }
    }
}

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
struct Scanout {
    pixels:*mut u32,
    saved:Option<Vec<u32>>,
    y:u16,
}

pub struct Framebuffer {
    #[cfg(all(target_os = "none", target_arch = "x86_64"))]
    alternate:Option<Scanout>,
    pub width: i32,
    pub height: i32,
    pitch_pixels: usize,
    mmio: *mut u32,
    pub back: Vec<u32>,
    presented: Option<Vec<u32>>,
    cursor: Option<(i32, i32)>,
    clip: Option<Rect>,
    text_face: TextFace,
}

/// Share one clipped pointer mask between linear and tiled scanout.
pub(crate) fn visit_cursor(
    mx: usize, my: usize, width: usize, height: usize, mut pixel: impl FnMut(usize, usize, u32),
) {
    const CURSOR: [&str; 19] = [
        "X...........",
        "XX..........",
        "XOX.........",
        "XOOX........",
        "XOOOX.......",
        "XOOOOX......",
        "XOOOOOX.....",
        "XOOOOOOX....",
        "XOOOOOOOX...",
        "XOOOOOOOOX..",
        "XOOOOOOOOOX.",
        "XOOOOOOOOOOX",
        "XOOOOOOXXXXX",
        "XOOOXOOX....",
        "XOOX.XOOX...",
        "XOX..XOOX...",
        "XX....XOOX..",
        "......XOOX..",
        ".......XX...",
    ];
    for (dy, row) in CURSOR.iter().enumerate() {
        let y = my + dy;
        if y >= height {
            break;
        }
        for (dx, ch) in row.bytes().enumerate() {
            let x = mx + dx;
            if x >= width {
                break;
            }
            let color = match ch {
                b'X' => 0x000000,
                b'O' => 0xffffff,
                _ => continue,
            };
            pixel(x, y, color);
        }
    }
}

impl Framebuffer {
    pub unsafe fn new(addr: *mut u8, width: usize, height: usize, pitch_bytes: usize) -> Self {
        let mut fb = Self::offscreen(width, height);
        fb.mmio = addr.cast();
        fb.pitch_pixels = pitch_bytes / 4;
        fb
    }

    /// Draw directly into the back buffer for platforms with a separate scanout driver.
    pub fn offscreen(width: usize, height: usize) -> Self {
        let back = vec![0x008080u32; width * height];
        Self {
            #[cfg(all(target_os = "none", target_arch = "x86_64"))]
            alternate:None,
            width: width as i32,
            height: height as i32,
            pitch_pixels: width,
            mmio: core::ptr::null_mut(),
            back,
            presented: None,
            cursor: None,
            clip: None,
            text_face: TextFace::Bitmap,
        }
    }

    #[inline]
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip;
    }

    #[inline]
    pub fn clip(&self) -> Option<Rect> {
        self.clip
    }

    #[inline(always)]
    fn clip_bounds(&self) -> (i32, i32, i32, i32) {
        match self.clip {
            Some(c) => (
                c.x.max(0),
                c.y.max(0),
                (c.x + c.w).min(self.width),
                (c.y + c.h).min(self.height),
            ),
            None => (0, 0, self.width, self.height),
        }
    }

    #[inline(always)]
    pub fn put_pixel(&mut self, x: i32, y: i32, color: u32) {
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        if x >= cx0 && y >= cy0 && x < cx1 && y < cy1 {
            self.back[(y * self.width + x) as usize] = color;
        }
    }

    #[allow(dead_code)]
    #[inline(always)]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: u32, alpha: u32) {
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        if x < cx0 || y < cy0 || x >= cx1 || y >= cy1 {
            return;
        }
        let a = alpha.min(255);
        if a == 0 {
            return;
        }
        let idx = (y * self.width + x) as usize;
        if a == 255 {
            self.back[idx] = color;
            return;
        }
        let dst = self.back[idx];
        let inv = 255 - a;
        let sr = (color >> 16) & 0xFF;
        let sg = (color >> 8) & 0xFF;
        let sb = color & 0xFF;
        let dr = (dst >> 16) & 0xFF;
        let dg = (dst >> 8) & 0xFF;
        let db = dst & 0xFF;
        let r = (sr * a + dr * inv + 128) >> 8;
        let g = (sg * a + dg * inv + 128) >> 8;
        let b = (sb * a + db * inv + 128) >> 8;
        self.back[idx] = (r << 16) | (g << 8) | b;
    }

    /// Clears the entire backbuffer unconditionally (ignores clip).
    pub fn clear(&mut self, color: u32) {
        self.back.fill(color);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        let x0 = x.max(cx0);
        let y0 = y.max(cy0);
        let x1 = (x + w).min(cx1);
        let y1 = (y + h).min(cy1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let span = (x1 - x0) as usize;
        let stride = self.width as usize;
        for py in y0..y1 {
            let start = (py as usize) * stride + (x0 as usize);
            self.back[start..start + span].fill(color);
        }
    }

    #[allow(dead_code)]
    pub fn fill_rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32, alpha: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let a = alpha.min(255);
        if a == 0 {
            return;
        }
        if a == 255 {
            self.fill_rect(x, y, w, h, color);
            return;
        }
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        let x0 = x.max(cx0);
        let y0 = y.max(cy0);
        let x1 = (x + w).min(cx1);
        let y1 = (y + h).min(cy1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let inv = 255 - a;
        let sr = ((color >> 16) & 0xFF) * a;
        let sg = ((color >> 8) & 0xFF) * a;
        let sb = (color & 0xFF) * a;
        let stride = self.width as usize;
        for py in y0..y1 {
            let row_off = (py as usize) * stride;
            for px in x0..x1 {
                let idx = row_off + (px as usize);
                let dst = self.back[idx];
                let dr = (dst >> 16) & 0xFF;
                let dg = (dst >> 8) & 0xFF;
                let db = dst & 0xFF;
                let r = (sr + dr * inv + 128) >> 8;
                let g = (sg + dg * inv + 128) >> 8;
                let b = (sb + db * inv + 128) >> 8;
                self.back[idx] = (r << 16) | (g << 8) | b;
            }
        }
    }

    /// Horizontal linear color gradient from `left_col` to `right_col`, honoring `self.clip`.
    pub fn fill_hgradient(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        left_col: u32,
        right_col: u32,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        if left_col == right_col {
            self.fill_rect(x, y, w, h, left_col);
            return;
        }
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        let x0 = x.max(cx0);
        let y0 = y.max(cy0);
        let x1 = (x + w).min(cx1);
        let y1 = (y + h).min(cy1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let lr = ((left_col >> 16) & 0xFF) as i32;
        let lg = ((left_col >> 8) & 0xFF) as i32;
        let lb = (left_col & 0xFF) as i32;
        let rr = ((right_col >> 16) & 0xFF) as i32;
        let rg = ((right_col >> 8) & 0xFF) as i32;
        let rb = (right_col & 0xFF) as i32;
        let dr = rr - lr;
        let dg = rg - lg;
        let db = rb - lb;
        let denom = (w - 1).max(1);

        let stride = self.width as usize;
        let first_row = (y0 as usize) * stride;
        for px in x0..x1 {
            let t = px - x;
            let r = (lr + (dr * t) / denom).clamp(0, 255) as u32;
            let g = (lg + (dg * t) / denom).clamp(0, 255) as u32;
            let b = (lb + (db * t) / denom).clamp(0, 255) as u32;
            self.back[first_row + px as usize] = (r << 16) | (g << 8) | b;
        }

        let span = (x1 - x0) as usize;
        let src_start = first_row + (x0 as usize);
        let src_end = src_start + span;
        for py in (y0 + 1)..y1 {
            let dst_start = (py as usize) * stride + (x0 as usize);
            self.back.copy_within(src_start..src_end, dst_start);
        }
    }

    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        if h > 1 {
            self.fill_rect(x, y + h - 1, w, 1, color);
        }
        if h > 2 {
            self.fill_rect(x, y + 1, 1, h - 2, color);
            if w > 1 {
                self.fill_rect(x + w - 1, y + 1, 1, h - 2, color);
            }
        }
    }

    pub fn draw_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, color: u32) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.put_pixel(x0, y0, color);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    pub fn fill_circle(&mut self, cx: i32, cy: i32, r: i32, color: u32) {
        if r < 0 {
            return;
        }
        if r == 0 {
            self.put_pixel(cx, cy, color);
            return;
        }
        let r2 = r * r;
        for dy in -r..=r {
            let py = cy + dy;
            let rem = r2 - dy * dy;
            let mut dx = 0;
            while (dx + 1) * (dx + 1) <= rem {
                dx += 1;
            }
            self.fill_rect(cx - dx, py, dx * 2 + 1, 1, color);
        }
    }

    pub fn set_text_face(&mut self, face: TextFace) {
        self.text_face = face;
    }

    pub fn text_face(&self) -> TextFace {
        self.text_face
    }

    pub fn text_width(&self, text: &str, semibold: bool) -> i32 {
        self.text_face.measure(text, semibold)
    }

    pub fn draw_char(&mut self, x: i32, y: i32, ch: char, color: u32, bold: bool) {
        match self.text_face {
            TextFace::Bitmap => self.draw_bitmap_char(x, y, ch, color, bold),
            TextFace::Compact | TextFace::Terminal | TextFace::Wat | TextFace::WatTitle | TextFace::WatMono => {
                self.draw_atlas_glyph(x, y, ch, color, bold);
            }
        }
    }

    fn draw_atlas_glyph(&mut self, x: i32, y: i32, ch: char, color: u32, semibold: bool) -> i32 {
        let glyph = if self.text_face == TextFace::Terminal {
            typography::terminal_glyph(ch, semibold)
        } else {
            typography::glyph(self.text_face, ch, semibold)
        };
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        let left = x + glyph.left;
        let top = y + glyph.top;
        for py in top.max(cy0)..(top + glyph.height).min(cy1) {
            let src = ((py - top) * glyph.width) as usize;
            for px in left.max(cx0)..(left + glyph.width).min(cx1) {
                let alpha = u32::from(glyph.pixels[src + (px - left) as usize]);
                self.blend_pixel(px, py, color, alpha);
            }
        }
        glyph.advance
    }

    /// Renders a crisp 8x16 bitmap glyph; when `bold` is true, overstrikes at `x + 1`.
    fn draw_bitmap_char(&mut self, x: i32, y: i32, ch: char, color: u32, bold: bool) {
        let g = font::glyph_16(ch);
        let (cx0, cy0, cx1, cy1) = self.clip_bounds();
        let glyph_w = font::CHAR_W + if bold { 1 } else { 0 };
        if x + glyph_w <= cx0 || x >= cx1 || y + font::CHAR_H <= cy0 || y >= cy1 {
            return;
        }
        let stride = self.width as usize;
        for (row, &bits) in g.iter().enumerate() {
            if bits == 0 {
                continue;
            }
            let py = y + row as i32;
            if py < cy0 || py >= cy1 {
                continue;
            }
            let row_off = (py as usize) * stride;
            let eff = if bold { bits | (bits >> 1) } else { bits };
            for col in 0..8 {
                if (eff & (0x80 >> col)) != 0 {
                    let px = x + col;
                    if px >= cx0 && px < cx1 {
                        self.back[row_off + px as usize] = color;
                    }
                }
            }
            if bold && (bits & 0x01) != 0 {
                let px = x + 8;
                if px >= cx0 && px < cx1 {
                    self.back[row_off + px as usize] = color;
                }
            }
        }
    }

    pub fn draw_text(&mut self, x: i32, y: i32, text: &str, color: u32, bold: bool) {
        let mut pen = x;
        for ch in text.chars().take_while(|&ch| ch != '\n') {
            pen += match self.text_face {
                TextFace::Bitmap => {
                    self.draw_bitmap_char(pen, y, ch, color, bold);
                    font::CHAR_W
                }
                TextFace::Compact | TextFace::Terminal | TextFace::Wat | TextFace::WatTitle | TextFace::WatMono => {
                    self.draw_atlas_glyph(pen, y, ch, color, bold)
                }
            };
        }
    }

    /// Draw one line within a pixel budget and ellipsize clipped text.
    pub fn draw_text_clipped(
        &mut self, x: i32, y: i32, max_w: i32, text: &str, color: u32, bold: bool,
    ) {
        if self.text_face == TextFace::Bitmap {
            self.draw_mono_text_clipped(x, y, max_w, text, color, bold);
            return;
        }
        if max_w <= 0 {
            return;
        }

        let previous = self.clip;
        let line = Rect::new(x, y, max_w, self.text_face.line_height());
        let clip = previous.map_or(Some(line), |rect| rect.intersect(line));
        if clip.is_none() {
            return;
        }
        self.clip = clip;

        let truncated = self.text_width(text, bold) > max_w;
        let suffix = if truncated { self.text_face.advance('…', bold) } else { 0 };
        let mut used = 0;
        for ch in text.chars().take_while(|&ch| ch != '\n') {
            if used + self.text_face.advance(ch, bold) + suffix > max_w {
                break;
            }
            used += self.draw_atlas_glyph(x + used, y, ch, color, bold);
        }
        if truncated && suffix <= max_w {
            self.draw_atlas_glyph(x + used, y, '…', color, bold);
        }
        self.clip = previous;
    }

    /// Draw single-line monospace text with the original bitmap clipping rules.
    pub fn draw_mono_text_clipped(
        &mut self, x: i32, y: i32, max_w: i32, text: &str, color: u32, bold: bool,
    ) {
        if self.text_face == TextFace::WatMono {
            self.draw_text_clipped(x, y, max_w, text, color, bold);
            return;
        }
        let max_chars = (max_w / font::CHAR_W).max(0) as usize;
        if max_chars == 0 {
            return;
        }
        let line = text.split('\n').next().unwrap_or("");
        let total = line.chars().count();
        let mut cx = x;
        if total <= max_chars {
            for ch in line.chars() {
                self.draw_bitmap_char(cx, y, ch, color, bold);
                cx += font::CHAR_W;
            }
        } else if max_chars <= 2 {
            for _ in 0..max_chars {
                self.draw_bitmap_char(cx, y, '.', color, bold);
                cx += font::CHAR_W;
            }
        } else {
            for ch in line.chars().take(max_chars - 2) {
                self.draw_bitmap_char(cx, y, ch, color, bold);
                cx += font::CHAR_W;
            }
            self.draw_bitmap_char(cx, y, '.', color, bold);
            self.draw_bitmap_char(cx + font::CHAR_W, y, '.', color, bold);
        }
    }

    /// Renders integer-scaled 8x16 text (e.g., for boot screen banner).
    pub fn draw_text_scaled(&mut self, x: i32, y: i32, text: &str, color: u32, scale: i32) {
        if self.text_face == TextFace::Compact {
            self.draw_text(x, y, text, color, false);
            return;
        }
        let scale = scale.max(1);
        if matches!(
            self.text_face,
            TextFace::Wat | TextFace::WatTitle | TextFace::WatMono
        ) {
            let mut pen = x;
            for ch in text.chars().take_while(|&ch| ch != '\n') {
                let g = if self.text_face == TextFace::Terminal {
                    typography::terminal_glyph(ch, false)
                } else {
                    typography::glyph(self.text_face, ch, false)
                };
                self.draw_scaled_glyph(pen, y, &g, color, scale);
                pen += g.advance * scale;
            }
            return;
        }
        let step = font::CHAR_W * scale;
        let mut cx = x;
        for ch in text.chars() {
            if ch == '\n' {
                break;
            }
            let g = font::glyph_16(ch);
            for (row, &bits) in g.iter().enumerate() {
                if bits == 0 {
                    continue;
                }
                let py = y + (row as i32) * scale;
                for col in 0..8 {
                    if (bits & (0x80 >> col)) != 0 {
                        if scale == 1 {
                            self.put_pixel(cx + col, py, color);
                        } else {
                            self.fill_rect(cx + col * scale, py, scale, scale, color);
                        }
                    }
                }
            }
            cx += step;
        }
    }

    fn draw_scaled_glyph(
        &mut self, x: i32, y: i32, glyph: &typography::Glyph, color: u32, scale: i32,
    ) {
        let left = x + glyph.left * scale;
        let top = y + glyph.top * scale;
        for row in 0..glyph.height {
            let src = row * glyph.width;
            for col in 0..glyph.width {
                let alpha = u32::from(glyph.pixels[(src + col) as usize]);
                if alpha == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        self.blend_pixel(
                            left + col * scale + sx,
                            top + row * scale + sy,
                            color,
                            alpha,
                        );
                    }
                }
            }
        }
    }

    pub fn move_cursor(&mut self, mx: i32, my: i32) {
        if self.mmio.is_null() || self.cursor == Some((mx, my)) {
            return;
        }
        self.erase_cursor();
        visit_cursor(
            mx as usize, my as usize, self.width as usize, self.height as usize,
            |x, y, color| unsafe {
                self.mmio.add(y * self.pitch_pixels + x).write_volatile(color);
            },
        );
        self.cursor = Some((mx, my));
        #[cfg(all(target_os = "none", target_arch = "x86_64"))]
        crate::drivers::svga::update();
    }

    fn erase_cursor(&mut self) {
        let Some((x, y)) = self.cursor.take() else {
            return;
        };
        let Some(previous) = &self.presented else {
            return;
        };
        let (x, y) = (x as usize, y as usize);
        let w = self.width as usize;
        let span = 12.min(w.saturating_sub(x));
        for row in y..(y + 19).min(self.height as usize) {
            let source = &previous[row * w + x..][..span];
            unsafe {
                core::ptr::copy_nonoverlapping(
                    source.as_ptr(),
                    self.mmio.add(row * self.pitch_pixels + x),
                    span,
                );
            }
        }
    }

    #[cfg(all(target_os = "none", target_arch = "x86_64"))]
    pub fn enable_page_flips(&mut self, devices:&[crate::drivers::pci::PciDevice]){
        if let Some(pixels)=crate::drivers::bochs::init(devices,self.mmio,self.width as usize,self.height as usize,self.pitch_pixels) {
            self.alternate=Some(Scanout{pixels,saved:None,y:self.height as u16});
        } else {
            crate::drivers::svga::init(devices,self.mmio,self.width as usize,self.height as usize,self.pitch_pixels);
        }
    }

    pub fn present(&mut self) {
        if self.mmio.is_null() {
            return;
        }
        self.erase_cursor();
        let w = self.width as usize;
        #[cfg(all(target_os = "none", target_arch = "x86_64"))]
        if let Some(next)=self.alternate.as_mut(){
            if self.presented.as_deref()==Some(self.back.as_slice()){return}
            core::mem::swap(&mut self.mmio,&mut next.pixels);
            core::mem::swap(&mut self.presented,&mut next.saved);
        }
        let first = self.presented.is_none();
        let previous = self
            .presented
            .get_or_insert_with(|| vec![0; self.back.len()]);
        // Compare horizontal bands on APs. Keep MMIO writes and cursor
        // composition on the BSP, and join before mutating the saved frame.
        #[cfg(all(target_os = "none", target_arch = "x86_64"))]
        let dirty = if !first && self.height >= 128 && crate::arch::smp::info().online_cpus > 1 {
            use core::sync::atomic::{AtomicU64, Ordering};
            let changed = AtomicU64::new(0);
            let back = self.back.as_slice();
            let saved = previous.as_slice();
            let rows = (self.height as usize).div_ceil(64);
            let pixels = rows * w;
            crate::arch::smp::parallel_for(back.len().div_ceil(pixels), |band, _| {
                let range = band * pixels..((band + 1) * pixels).min(back.len());
                if back[range.clone()] != saved[range] {
                    changed.fetch_or(1 << band, Ordering::Relaxed);
                }
            });
            Some((changed.into_inner(), rows))
        } else {
            None
        };
        for (y, (row, old)) in self
            .back
            .chunks_exact(w)
            .zip(previous.chunks_exact_mut(w))
            .enumerate()
        {
            #[cfg(all(target_os = "none", target_arch = "x86_64"))]
            if dirty.is_some_and(|(mask, rows)| mask & (1 << (y / rows)) == 0) {
                continue;
            }
            let (left, right) = if first {
                (0, w)
            } else {
                if row == old {
                    continue;
                }
                let left = row
                    .iter()
                    .zip(old.iter())
                    .take_while(|(a, b)| a == b)
                    .count();
                let right = w - row
                    .iter()
                    .zip(old.iter())
                    .rev()
                    .take_while(|(a, b)| a == b)
                    .count();
                (left, right)
            };
            #[cfg(all(target_os = "none", target_arch = "x86_64"))]
            if crate::drivers::svga::fill(left,y,&row[left..right]){
                old[left..right].copy_from_slice(&row[left..right]);
                continue;
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    row[left..right].as_ptr(),
                    self.mmio.add(y * self.pitch_pixels + left),
                    right - left,
                );
            }
            old[left..right].copy_from_slice(&row[left..right]);
        }
        #[cfg(all(target_os = "none", target_arch = "x86_64"))]
        if let Some(next)=self.alternate.as_mut(){
            crate::drivers::bochs::select(next.y);
            next.y=self.height as u16-next.y;
        } else {
            crate::drivers::svga::update();
        }
    }
}

#[inline]
pub fn lighten(color: u32, delta: i32) -> u32 {
    let r = (((color >> 16) & 0xFF) as i32 + delta).clamp(0, 255) as u32;
    let g = (((color >> 8) & 0xFF) as i32 + delta).clamp(0, 255) as u32;
    let b = ((color & 0xFF) as i32 + delta).clamp(0, 255) as u32;
    (r << 16) | (g << 8) | b
}
