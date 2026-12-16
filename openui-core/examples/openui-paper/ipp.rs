//! RFC 8010 Print-Job. curl supplies HTTP framing, timeout and TLS validation.
//! Do not follow redirects or retry a POST that may already have printed.
use super::pwg::Media;
use std::io::Write;
use std::process::{Command, Stdio};

const ID: [u8; 4] = 1u32.to_be_bytes();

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

fn attribute(body: &mut Vec<u8>, tag: u8, name: &str, value: &[u8]) {
    body.push(tag);
    for field in [name.as_bytes(), value] {
        body.extend_from_slice(&(field.len() as u16).to_be_bytes());
        body.extend_from_slice(field);
    }
}

fn request(uri: &str, media: Media, raster: &[u8]) -> Vec<u8> {
    let mut data = vec![2, 0, 0, 2]; // IPP 2.0, Print-Job
    data.extend_from_slice(&ID);
    data.push(1);
    attribute(&mut data, 0x47, "attributes-charset", b"utf-8");
    attribute(&mut data, 0x48, "attributes-natural-language", b"en");
    attribute(&mut data, 0x45, "printer-uri", uri.as_bytes());
    attribute(&mut data, 0x42, "requesting-user-name", b"kui");
    attribute(&mut data, 0x42, "job-name", b"OpenUI receipt");
    attribute(&mut data, 0x49, "document-format", b"image/pwg-raster");
    data.push(2);
    attribute(&mut data, 0x44, "media", media.name.as_bytes());
    attribute(&mut data, 0x44, "sides", b"one-sided");
    attribute(&mut data, 0x21, "copies", &1u32.to_be_bytes());
    data.push(3);
    data.extend_from_slice(raster);
    data
}

fn field<'a>(d: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = u16::from_be_bytes(d.get(..2)?.try_into().ok()?) as usize;
    let data = d.get(2..2 + n)?;
    *d = &d[2 + n..];
    Some(data)
}

fn response(bytes: &[u8]) -> Result<i32, String> {
    let invalid = "invalid IPP reply, check the printer queue before retrying";
    if bytes.len() < 9 || !matches!(bytes[0], 1 | 2) || bytes[4..8] != ID {
        return Err(invalid.into());
    }
    let status = u16::from_be_bytes([bytes[2], bytes[3]]);
    if status > 2 {
        return Err(format!("IPP status 0x{status:04x}"));
    }
    let (mut group, mut job) = (0, None);
    let mut data = &bytes[8..];
    while let Some((&tag, rest)) = data.split_first() {
        data = rest;
        if tag == 3 {
            return job.filter(|id| *id > 0).ok_or(invalid.into());
        }
        if tag < 16 {
            group = tag;
            continue;
        }
        let name = field(&mut data).ok_or(invalid)?;
        let value = field(&mut data).ok_or(invalid)?;
        if group == 2 && tag == 0x21 && name == b"job-id" {
            job = Some(i32::from_be_bytes(value.try_into().map_err(|_| invalid)?));
        }
    }
    Err(invalid.into())
}

pub fn submit(uri: &str, media: Media, raster: &[u8]) -> Result<i32, String> {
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
        let mut reply = vec![2, 0, 0, 0, 0, 0, 0, 1, 1, 2];
        attribute(&mut reply, 0x21, "job-id", &42u32.to_be_bytes());
        reply.push(3);
        assert_eq!(response(&reply), Ok(42));
        for n in 0..reply.len() {
            assert!(response(&reply[..n]).is_err());
        }
        reply[7] = 2;
        assert!(response(&reply).is_err());
        reply[7] = 1;
        reply[2] = 4;
        assert!(response(&reply).unwrap_err().contains("0x0400"));
    }
}
