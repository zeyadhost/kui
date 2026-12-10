use alloc::vec;
use alloc::vec::Vec;

use crate::gfx::font;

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

pub struct Framebuffer {
    pub width: i32,
    pub height: i32,
    pitch_pixels: usize,
    mmio: *mut u32,
    pub back: Vec<u32>,
    clip: Option<Rect>,
}

impl Framebuffer {
    pub unsafe fn new(addr: *mut u8, width: usize, height: usize, pitch_bytes: usize) -> Self {
        let back = vec![0x008080u32; width * height];
        Self {
            width: width as i32,
            height: height as i32,
            pitch_pixels: pitch_bytes / 4,
            mmio: addr as *mut u32,
            back,
            clip: None,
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

    /// Renders a crisp 8x16 bitmap glyph; when `bold` is true, overstrikes at `x + 1`.
    pub fn draw_char(&mut self, x: i32, y: i32, ch: char, color: u32, bold: bool) {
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
        let mut cx = x;
        for ch in text.chars() {
            if ch == '\n' {
                break;
            }
            self.draw_char(cx, y, ch, color, bold);
            cx += font::CHAR_W;
        }
    }

    /// Draws single-line text clipped cleanly to `max_w` pixels, truncating with `".."` if needed.
    pub fn draw_text_clipped(
        &mut self,
        x: i32,
        y: i32,
        max_w: i32,
        text: &str,
        color: u32,
        bold: bool,
    ) {
        let max_chars = (max_w / font::CHAR_W).max(0) as usize;
        if max_chars == 0 {
            return;
        }
        let line = text.split('\n').next().unwrap_or("");
        let total = line.chars().count();
        let mut cx = x;
        if total <= max_chars {
            for ch in line.chars() {
                self.draw_char(cx, y, ch, color, bold);
                cx += font::CHAR_W;
            }
        } else if max_chars <= 2 {
            for _ in 0..max_chars {
                self.draw_char(cx, y, '.', color, bold);
                cx += font::CHAR_W;
            }
        } else {
            for ch in line.chars().take(max_chars - 2) {
                self.draw_char(cx, y, ch, color, bold);
                cx += font::CHAR_W;
            }
            self.draw_char(cx, y, '.', color, bold);
            self.draw_char(cx + font::CHAR_W, y, '.', color, bold);
        }
    }

    /// Renders integer-scaled 8x16 text (e.g., for boot screen banner).
    pub fn draw_text_scaled(&mut self, x: i32, y: i32, text: &str, color: u32, scale: i32) {
        let scale = scale.max(1);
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

    /// Crisp classic Windows 95 white arrow pointer with 1px black outline (12x19).
    pub fn draw_cursor(&mut self, mx: i32, my: i32) {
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
        let saved_clip = self.clip;
        self.clip = None;
        for (ry, row) in CURSOR.iter().enumerate() {
            for (rx, ch) in row.bytes().enumerate() {
                match ch {
                    b'X' => self.put_pixel(mx + rx as i32, my + ry as i32, 0x000000),
                    b'O' => self.put_pixel(mx + rx as i32, my + ry as i32, 0xFFFFFF),
                    _ => {}
                }
            }
        }
        self.clip = saved_clip;
    }

    pub fn present(&self) {
        let w = self.width as usize;
        let h = self.height as usize;
        unsafe {
            if self.pitch_pixels == w {
                core::ptr::copy_nonoverlapping(self.back.as_ptr(), self.mmio, w * h);
            } else {
                for y in 0..h {
                    let src = self.back.as_ptr().add(y * w);
                    let dst = self.mmio.add(y * self.pitch_pixels);
                    core::ptr::copy_nonoverlapping(src, dst, w);
                }
            }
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
