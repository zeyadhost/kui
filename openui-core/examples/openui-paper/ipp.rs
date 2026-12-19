//! RFC 8010 Print-Job. curl supplies HTTP framing, timeout and TLS validation.
//! Do not follow redirects or retry a POST that may already have printed.
use super::pwg::Media;
use std::io::Write;
use std::process::{Command, Stdio};

#[cfg(test)]
use super::wire::attribute;
use super::wire::{field, request, PRINT_ID};

const ID: [u8; 4] = PRINT_ID.to_be_bytes();

fn endpoint(uri: &str) -> Result<String, String> {
    let (scheme, rest) = uri.split_once("://").ok_or("missing IPP scheme")?;
    let protocol = match scheme {
        "ipp" => "http",
        "ipps" => "https",
        _ => return Err("expected ipp:// or ipps://".into()),
    };
    let (authority, path) = rest
        .split_once('/')
        .ok_or("missing printer resource path")?;
    if uri.len() > 1023
        || !uri.bytes().all(|b| b.is_ascii_graphic())
        || authority.is_empty()
        || authority.contains('@')
        || path.is_empty()
        || uri.contains(['#', '?', '\\'])
    {
        return Err("invalid printer URI".into());
    }
    let port = if authority.ends_with(']') || !authority.contains(':') {
        ":631"
    } else {
        ""
    };
    Ok(format!("{protocol}://{authority}{port}/{path}"))
}

#[derive(Debug)]
pub struct Accepted {
    pub id: i32,
    pub state: &'static str,
}

fn response(bytes: &[u8]) -> Result<Accepted, String> {
    let invalid = "invalid IPP reply, check the printer queue before retrying";
    if bytes.len() < 9 || !matches!(bytes[..2], [1, 0..=1] | [2, 0..=2]) || bytes[4..8] != ID {
        return Err(invalid.into());
    }
    let status = u16::from_be_bytes([bytes[2], bytes[3]]);
    if status > 2 {
        return Err(format!("IPP status 0x{status:04x}"));
    }
    if bytes[8] != 1 {
        return Err(invalid.into());
    }
    let (mut group, mut job, mut state) = (1, None, None);
    let mut name = &[][..];
    let mut data = &bytes[9..];
    while let Some((&tag, rest)) = data.split_first() {
        data = rest;
        match tag {
            3 if data.is_empty() => {
                let id = job.filter(|id| *id > 0).ok_or(invalid)?;
                let value = state.ok_or(invalid)?;
                let state = match value {
                    3 => "pending",
                    4 => "held",
                    5 => "processing",
                    6 => "stopped",
                    7 => return Err(format!("Job {id} canceled")),
                    8 => return Err(format!("Job {id} aborted")),
                    9 => "completed",
                    _ => return Err(format!("Job {id} state unknown")),
                };
                return Ok(Accepted { id, state });
            }
            // Match the Ring-3 client's group ordering and scalar duplicate rules.
            2 | 4 | 5 if group == 1 || (group == 5 && tag != 5) => {
                group = tag;
                name = &[];
                continue;
            }
            0..=15 => return Err(invalid.into()),
            _ => {}
        }
        let key = field(&mut data).ok_or(invalid)?;
        if !key.is_empty() {
            name = key;
        }
        if name.is_empty() {
            return Err(invalid.into());
        }
        let value = field(&mut data).ok_or(invalid)?;
        if group == 2 && matches!((tag, name), (0x21, b"job-id") | (0x23, b"job-state")) {
            let slot = if tag == 0x21 { &mut job } else { &mut state };
            let number = i32::from_be_bytes(value.try_into().map_err(|_| invalid)?);
            if slot.replace(number).is_some() {
                return Err(invalid.into());
            }
        }
    }
    Err(invalid.into())
}

pub fn submit(uri: &str, media: Media, raster: &[u8]) -> Result<Accepted, String> {
    let url = endpoint(uri)?;
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--fail",
            "--globoff",
            "--noproxy",
            "*",
            "--http1.1",
            "--connect-timeout",
            "5",
            "--max-time",
            "30",
            "--max-filesize",
            "65536",
            "-H",
            "Content-Type: application/ipp",
            "-H",
            "Expect:",
            "--data-binary",
            "@-",
            "--url",
            &url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("starting curl: {e}"))?;
    let sent = child
        .stdin
        .take()
        .unwrap()
        .write_all(&request(uri, media, raster));
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() || sent.is_err() {
        return Err("IPP transport failed, check the queue before retrying".into());
    }
    response(&output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_binary_document_and_matching_job_id() {
        let uri = "ipp://printer.local/ipp/print";
        assert_eq!(endpoint(uri).unwrap(), "http://printer.local:631/ipp/print");
        assert_eq!(
            endpoint("ipps://[::1]:8631/ipp/print").unwrap(),
            "https://[::1]:8631/ipp/print"
        );
        assert!(endpoint("file:///tmp/print").is_err());
        let body = request(uri, Media::LETTER, b"RaS2\0");
        assert!(body.starts_with(&[2, 0, 0, 2, 0, 0, 0, 1, 1]));
        assert!(body.ends_with(b"\x03RaS2\0"));
        let mut reply = vec![2, 0, 0, 0, 0, 0, 0, 1, 1];
        attribute(&mut reply, 0x47, "attributes-charset", b"utf-8");
        attribute(&mut reply, 0x48, "attributes-natural-language", b"en");
        reply.push(2);
        attribute(&mut reply, 0x21, "job-id", &42u32.to_be_bytes());
        attribute(&mut reply, 0x23, "job-state", &5u32.to_be_bytes());
        reply.push(3);
        assert_eq!(response(&reply).unwrap().id, 42);
        assert_eq!(response(&reply).unwrap().state, "processing");
        for n in 0..reply.len() {
            assert!(response(&reply[..n]).is_err());
        }
        let mut trailing = reply.clone();
        trailing.push(0);
        assert!(response(&trailing).is_err());
        let mut duplicate = reply[..reply.len() - 1].to_vec();
        attribute(&mut duplicate, 0x21, "job-id", &43u32.to_be_bytes());
        duplicate.push(3);
        assert!(response(&duplicate).is_err());
        let mut missing_state = vec![2, 0, 0, 0, 0, 0, 0, 1, 1];
        attribute(&mut missing_state, 0x47, "attributes-charset", b"utf-8");
        missing_state.push(2);
        attribute(&mut missing_state, 0x21, "job-id", &42u32.to_be_bytes());
        missing_state.push(3);
        assert!(response(&missing_state).is_err());
        let mut no_operation_group = reply.clone();
        no_operation_group[8] = 2;
        no_operation_group[9] = 1;
        assert!(response(&no_operation_group).is_err());
        reply[7] = 2;
        assert!(response(&reply).is_err());
        reply[7] = 1;
        reply[1] = 3;
        assert!(response(&reply).is_err());
        reply[1] = 0;
        reply[2] = 4;
        assert!(response(&reply).unwrap_err().contains("0x0400"));
    }
}
