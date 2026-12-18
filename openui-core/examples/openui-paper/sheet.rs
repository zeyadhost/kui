//! Layout primitives shared by the OpenUI host and the fixed guest receipt.
use super::{font, pwg};
use alloc::{format, string::String, vec::Vec};

const BODY: usize = 7;

#[derive(Debug)]
pub(crate) enum Band {
    Text {
        x: usize,
        y: usize,
        scale: usize,
        text: String,
    },
    Rule {
        x: usize,
        y: usize,
        width: usize,
    },
}

pub(crate) struct Sheet {
    pub(crate) bands: Vec<Band>,
    pub(crate) width: usize,
    pub(crate) height: usize,
    y: usize,
}

impl Sheet {
    pub(crate) fn start(media: pwg::Media) -> Result<Self, String> {
        let mut page = Sheet {
            bands: Vec::new(),
            width: media.width(),
            height: media.height(),
            y: 300,
        };
        page.line("kui  /  SESSION RECEIPT", 6, false)?;
        page.rule()?;
        Ok(page)
    }

    pub(crate) fn finish(mut self, code: &str) -> Result<Self, String> {
        self.y += 64;
        self.rule()?;
        self.line("SESSION CODE", BODY, true)?;
        self.line(code, 36, true)?;
        self.rule()?;
        Ok(self)
    }

    fn span(&self) -> usize {
        (self.width - 600).min(3360)
    }
    fn cols(&self, scale: usize) -> usize {
        self.span() / (font::CHAR_W as usize * scale)
    }

    fn advance(&mut self, pixels: usize) -> Result<(), String> {
        self.y += pixels;
        if self.y > self.height - 300 {
            return Err("content exceeds one printable page".into());
        }
        Ok(())
    }

    pub(crate) fn rule(&mut self) -> Result<(), String> {
        self.bands.push(Band::Rule {
            x: (self.width - self.span()) / 2,
            y: self.y + 24,
            width: self.span(),
        });
        self.advance(64)
    }

    pub(crate) fn line(&mut self, text: &str, scale: usize, center: bool) -> Result<(), String> {
        if !text.bytes().all(|c| (32..=126).contains(&c)) {
            return Err("bitmap print host requires printable ASCII".into());
        }
        if text.len() > self.cols(scale) {
            return Err("line too wide for selected medium".into());
        }
        let width = if center {
            text.len() * font::CHAR_W as usize * scale
        } else {
            self.span()
        };
        self.bands.push(Band::Text {
            x: (self.width - width) / 2,
            y: self.y,
            scale,
            text: text.into(),
        });
        self.advance(font::CHAR_H as usize * scale + 20)
    }

    pub(crate) fn paragraph(&mut self, text: &str) -> Result<(), String> {
        let cols = self.cols(BODY);
        for mut part in text.lines() {
            while part.len() > cols {
                let prefix = part.get(..cols).ok_or("bitmap print host requires ASCII")?;
                let end = prefix.rfind(' ').filter(|&i| i > 0).unwrap_or(cols);
                self.line(&part[..end], BODY, false)?;
                part = part[end..].trim_start_matches(' ');
            }
            self.line(part, BODY, false)?;
        }
        Ok(())
    }

    pub(crate) fn stat(&mut self, label: &str, value: &str) -> Result<(), String> {
        let gap = self.cols(BODY).saturating_sub(label.len() + value.len());
        if gap == 0 {
            return Err("stat too wide for selected medium".into());
        }
        self.line(&format!("{label}{}{value}", " ".repeat(gap)), BODY, false)
    }
}
