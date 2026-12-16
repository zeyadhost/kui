//! Host-only receipt printer. No desktop actions, modules or hardware calls.
#[path = "../../../kernel/src/gfx/font.rs"]
mod font;
extern crate alloc;
mod ipp;
mod pwg;
#[path = "../../../kernel/src/monid/receipt.rs"]
mod receipt;

use openui_core::{KernelHost, Runtime, StreamingParser, UiNode, Value};
use std::{env, fs, io::Read, process::ExitCode};

const USAGE: &str = "openui-paper (FILE.oui | --monid CODE) (--file PATH.pwg | --printer ipp://HOST/ipp/print) [--code KUI7V2PM] [--media letter|a4|a5]";
const BASE32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const MAX_SOURCE: u64 = 32768;
const BODY: usize = 7;

struct Paper;
impl KernelHost for Paper {
    fn query(&mut self, _: &str, _: &Value) -> Option<Value> {
        None
    }
    fn syscall(&mut self, _: &str, _: &Value) -> Value {
        Value::Null
    }
}

#[derive(Debug)]
enum Band {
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

struct Sheet {
    bands: Vec<Band>,
    width: usize,
    height: usize,
    y: usize,
}

impl Sheet {
    fn layout(source: &str, code: &str, media: pwg::Media) -> Result<Self, String> {
        if code.len() != 8 || !code.bytes().all(|b| BASE32.contains(&b)) {
            return Err("expected eight uppercase base32 characters (A-Z, 2-7)".into());
        }
        let mut parser = StreamingParser::new();
        parser
            .push_chunk(source)
            .and_then(|_| parser.finish())
            .map_err(|e| e.to_string())?;
        let result = Runtime::new()
            .evaluate(&parser.program, &mut Paper)
            .map_err(|e| e.to_string())?;
        let root = result.root.ok_or("no printable root")?;
        if !result.new_mutations.is_empty() {
            return Err("kernel declarations cannot be printed".into());
        }
        let mut page = Sheet {
            bands: Vec::new(),
            width: media.width(),
            height: media.height(),
            y: 300,
        };
        page.line("kui  /  SESSION RECEIPT", 6, false)?;
        page.rule()?;
        page.node(&root)?;
        page.y += 64;
        page.rule()?;
        page.line("SESSION CODE", BODY, true)?;
        page.line(code, 36, true)?;
        page.rule()?;
        Ok(page)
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

    fn rule(&mut self) -> Result<(), String> {
        self.bands.push(Band::Rule {
            x: (self.width - self.span()) / 2,
            y: self.y + 24,
            width: self.span(),
        });
        self.advance(64)
    }

    fn line(&mut self, text: &str, scale: usize, center: bool) -> Result<(), String> {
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

    fn paragraph(&mut self, text: &str) -> Result<(), String> {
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

    fn node(&mut self, n: &UiNode) -> Result<(), String> {
        match n.kind.as_str() {
            "Window" | "Card" | "Column" | "Stack" | "Row" => {
                let (title, index) = match n.kind.as_str() {
                    "Window" => (n.display_arg(0), 3),
                    "Card" => (n.display_arg(1), 0),
                    _ => (String::new(), 0),
                };
                if !title.is_empty() {
                    self.line(&title, 12, false)?;
                }
                let children = n.children_arg(index);
                if children.is_empty() {
                    return Err("empty print container".into());
                }
                for child in children {
                    self.node(child)?;
                }
                Ok(())
            }
            "Header" => {
                self.line(&n.display_arg(0), 12, false)?;
                self.paragraph(&n.display_arg(1))
            }
            "Text" | "TextContent" => self.paragraph(&n.display_arg(0)),
            "Stat" => {
                let (label, value) = (n.display_arg(0), n.display_arg(1));
                let gap = self.cols(BODY).saturating_sub(label.len() + value.len());
                if gap == 0 {
                    return Err("stat too wide for selected medium".into());
                }
                self.line(&format!("{label}{}{value}", " ".repeat(gap)), BODY, false)?;
                self.paragraph(&n.display_arg(2))
            }
            "Divider" => self.rule(),
            other => Err(format!("unsupported paper component {other}")),
        }
    }
}

fn random_code() -> Result<String, String> {
    let mut bytes = [0; 8];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| "random source unavailable, supply --code")?;
    Ok(bytes
        .iter()
        .map(|b| BASE32[(b & 31) as usize] as char)
        .collect())
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let input = args.next().ok_or(USAGE)?;
    let monid = if input == "--monid" {
        let code = args.next().ok_or(USAGE)?;
        Some(receipt::Receipt::decode(&code).ok_or("invalid Monid receipt code")?)
    } else {
        None
    };
    let (mut dest, mut handle, mut paper) = (None, None, None);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--code" if handle.is_none() => handle = Some(value),
            "--media" if paper.is_none() => paper = Some(pwg::Media::parse(&value)?),
            "--file" | "--printer" if dest.is_none() => dest = Some((flag, value)),
            _ => return Err(USAGE.into()),
        }
    }
    let (mode, output) = dest.ok_or(USAGE)?;
    let media = paper.unwrap_or(pwg::Media::LETTER);
    let (code, source) = if let Some(r) = monid {
        if handle.is_some() {
            return Err(USAGE.into());
        }
        (r.code(), r.surface())
    } else {
        let code = match handle {
            Some(s) => s,
            None => random_code()?,
        };
        let mut source = String::new();
        fs::File::open(&input)
            .and_then(|f| f.take(MAX_SOURCE + 1).read_to_string(&mut source))
            .map_err(|e| format!("{input}: {e}"))?;
        if source.len() as u64 > MAX_SOURCE {
            return Err("source exceeds 32 KiB".into());
        }
        (code, source)
    };
    let sheet = Sheet::layout(&source, &code, media)?;
    let bytes = pwg::encode(&sheet, media);
    if mode == "--file" {
        fs::write(&output, &bytes).map_err(|e| format!("{output}: {e}"))?;
        println!("Wrote {output} ({} bytes)", bytes.len());
    } else {
        let job = ipp::submit(&output, media, &bytes)?;
        println!("IPP accepted job {job}");
    }
    println!(
        "{}x{} at 600 dpi, session {code}",
        sheet.width, sheet.height
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[test]
fn printed_meter_matches_the_display_code() {
    let record = receipt::Receipt::Completed {
        fixture: true,
        charge: Some(124),
        ms: 520,
        release: 33,
    };
    let code = record.code();
    let source = receipt::Receipt::decode(&code).unwrap().surface();
    let sheet = Sheet::layout(&source, &code, pwg::Media::LETTER).unwrap();
    let text = format!("{:?}", sheet.bands);
    for label in [
        "litescrape /github/releases",
        "$0.000150",
        "$0.000124",
        "Fixture",
        "520 ms",
        "v0.2.1",
        &code,
    ] {
        assert!(text.contains(label), "{label}");
    }
    assert!(!text.contains("Authorization") && !text.contains("Bearer"));
}
