//! One preflight followed by at most one Print-Job. Only local strings and
//! validated numbers reach Terminal, never printer-provided display text.
use super::{pwg, wire, Sheet};
use alloc::{format, string::String, vec::Vec};
use core::net::{Ipv4Addr, SocketAddrV4};

pub fn target(arg: &str) -> Option<SocketAddrV4> {
    let addr = arg
        .parse::<SocketAddrV4>()
        .ok()
        .or_else(|| Some(SocketAddrV4::new(arg.parse::<Ipv4Addr>().ok()?, 631)))?;
    let ip = addr.ip();
    (addr.port() != 0 && !ip.is_unspecified() && !ip.is_broadcast() && !ip.is_multicast())
        .then_some(addr)
}

// Match receipt.oui without shipping an evaluator or accepting arbitrary files.
pub fn practice(media: pwg::Media, code: &str) -> Result<Vec<u8>, String> {
    let mut page = Sheet::start(media)?;
    page.line("Practice log", 12, false)?;
    page.paragraph("Movement session")?;
    page.rule()?;
    page.stat("Drill", "Wall jumps")?;
    page.stat("Sets", "5")?;
    page.stat("Reps per set", "8")?;
    page.stat("Total reps", "40")?;
    page.rule()?;
    page.paragraph("Next time: hold each landing for two seconds.")?;
    Ok(pwg::encode(&page.finish(code)?, media))
}

const FORMAT: &[u8] = b"document-format-supported";
const COLOR: &[u8] = b"pwg-raster-document-type-supported";
const RESOLUTION: &[u8] = b"pwg-raster-document-resolution-supported";
const MEDIA: &[u8] = b"media-supported";
const DPI: &[u8] = &[0, 0, 2, 88, 0, 0, 2, 88, 3]; // 600 x 600, dots per inch

pub const CHECK_ID: u32 = 2;

pub fn inspect(uri: &str) -> Vec<u8> {
    let mut data = wire::operation(uri, 11, CHECK_ID); // Get-Printer-Attributes
    let mut name = "requested-attributes";
    for attr in [FORMAT, COLOR, RESOLUTION, MEDIA] {
        wire::attribute(&mut data, 0x44, name, attr);
        name = ""; // subsequent values in the same set
    }
    data.push(3);
    data
}

#[derive(Default)]
pub struct Reply {
    format: bool,
    gray: bool,
    dpi: bool,
    media: bool,
    job: Option<i32>,
    state: Option<i32>,
    pub warning: bool,
}

impl Reply {
    pub fn compatible(&self) -> Result<(), String> {
        for (ok, why) in [
            (self.format, "Missing image/pwg-raster"),
            (self.gray, "Missing sgray_8"),
            (self.dpi, "Missing PWG 600 dpi"),
            (self.media, "Media not advertised"),
        ] {
            if !ok {
                return Err(why.into());
            }
        }
        Ok(())
    }

    pub fn job(&self) -> Result<(i32, &'static str), String> {
        let id = self.job.filter(|n| *n > 0).ok_or("Missing IPP job id")?;
        let state = match self.state {
            Some(3) => "pending",
            Some(4) => "held",
            Some(5) => "processing",
            Some(6) => "stopped",
            Some(7) => return Err(format!("Job {id} canceled")),
            Some(8) => return Err(format!("Job {id} aborted")),
            Some(9) => "completed",
            _ => return Err(format!("Job {id} state unknown")),
        };
        Ok((id, state))
    }
}

pub fn reply(bytes: &[u8], id: u32, media: pwg::Media) -> Result<Reply, String> {
    const BAD: &str = "Invalid IPP reply";
    if bytes.len() < 9
        || !matches!(bytes[..2], [1, 0..=1] | [2, 0..=2])
        || bytes[4..8] != id.to_be_bytes()
    {
        return Err(BAD.into());
    }
    let status = u16::from_be_bytes([bytes[2], bytes[3]]);
    if status > 2 {
        return Err(format!("IPP status 0x{status:04x}"));
    }
    let mut result = Reply {
        warning: status != 0,
        ..Reply::default()
    };
    if bytes[8] != 1 {
        return Err(BAD.into());
    }
    let mut data = &bytes[9..];
    let mut group = 1;
    let mut name = &[][..];
    while let Some((&tag, rest)) = data.split_first() {
        data = rest;
        match tag {
            3 if data.is_empty() => return Ok(result),
            // Do not combine capabilities or job fields from distinct groups.
            2 | 4 | 5 if group == 1 || (group == 5 && tag != 5) => {
                group = tag;
                name = &[];
                continue;
            }
            0..=15 => return Err(BAD.into()),
            _ => {}
        }
        let key = wire::field(&mut data).ok_or(BAD)?;
        if !key.is_empty() {
            name = key;
        }
        if name.is_empty() {
            return Err(BAD.into());
        }
        let val = wire::field(&mut data).ok_or(BAD)?;
        match (group, tag, name) {
            (4, 0x49, FORMAT) => result.format |= val == b"image/pwg-raster",
            (4, 0x44, COLOR) => result.gray |= val == b"sgray_8",
            (4, 0x32, RESOLUTION) => result.dpi |= val == DPI,
            (4, 0x44, MEDIA) => result.media |= val == media.name.as_bytes(),
            (2, 0x21, b"job-id") | (2, 0x23, b"job-state") => {
                let slot = if tag == 0x21 {
                    &mut result.job
                } else {
                    &mut result.state
                };
                let number = i32::from_be_bytes(val.try_into().map_err(|_| BAD)?);
                if slot.replace(number).is_some() {
                    return Err(BAD.into());
                }
            }
            _ => {}
        }
    }
    Err(BAD.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::attribute;

    #[test]
    fn guest_matches_openui_receipt_on_all_media() {
        for paper in ["letter", "a4", "a5"] {
            let media = pwg::Media::parse(paper).unwrap();
            let sheet = Sheet::layout(
                include_str!("../../openui-core/examples/openui-paper/receipt.oui"),
                "KUI7V2PM",
                media,
            )
            .unwrap();
            assert_eq!(
                practice(media, "KUI7V2PM").unwrap(),
                pwg::encode(&sheet, media)
            );
        }
    }

    #[test]
    fn numeric_targets_only() {
        assert_eq!(target("192.0.2.1").unwrap().port(), 631);
        assert_eq!(target("192.0.2.1:8631").unwrap().port(), 8631);
        for bad in [
            "",
            "0.0.0.0",
            "224.0.0.1",
            "printer",
            "192.0.2.1:0",
            "192.0.2.1\r\nX: y",
        ] {
            assert!(target(bad).is_none());
        }
        assert!(inspect("ipp://192.0.2.1/ipp/print").starts_with(&[2, 0, 0, 11, 0, 0, 0, 2, 1]));
    }

    #[test]
    fn capabilities_must_belong_to_one_printer_and_use_dpi() {
        let mut data = vec![2, 0, 0, 1, 0, 0, 0, 2, 1, 4];
        attribute(
            &mut data,
            0x49,
            "document-format-supported",
            b"image/pwg-raster",
        );
        attribute(
            &mut data,
            0x44,
            "pwg-raster-document-type-supported",
            b"sgray_8",
        );
        let split = data.len();
        attribute(&mut data, 0x44, "media-supported", b"na_letter_8.5x11in");
        attribute(
            &mut data,
            0x32,
            "pwg-raster-document-resolution-supported",
            DPI,
        );
        data.push(3);
        let parse = |d: &[u8]| reply(d, 2, pwg::Media::LETTER);
        let r = parse(&data).unwrap();
        assert!(r.warning);
        r.compatible().unwrap();
        let units = data.len() - 2;
        data[units] = 4;
        assert_eq!(
            parse(&data).unwrap().compatible().unwrap_err(),
            "Missing PWG 600 dpi"
        );
        data[units] = 3;
        data.insert(split, 4);
        assert!(parse(&data).is_err());
    }

    #[test]
    fn require_matching_and_complete_job_response() {
        let mut data = vec![2, 0, 0, 0, 0, 0, 0, 1, 1, 2];
        attribute(&mut data, 0x21, "job-id", &31i32.to_be_bytes());
        attribute(&mut data, 0x23, "job-state", &5i32.to_be_bytes());
        data.push(3);
        let parse = |d: &[u8]| reply(d, 1, pwg::Media::LETTER).and_then(|r| r.job());
        assert_eq!(parse(&data).unwrap(), (31, "processing"));
        assert!(reply(&data, 2, pwg::Media::LETTER).is_err());
        for n in 0..data.len() {
            assert!(parse(&data[..n]).is_err());
        }
        let last = data.len() - 2;
        data[last] = 8;
        assert!(parse(&data).unwrap_err().contains("aborted"));
    }
}
