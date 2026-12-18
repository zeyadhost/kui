//! Binary IPP operations, independent of HTTP transport.
use super::pwg::Media;
use alloc::{vec, vec::Vec};

pub(crate) const PRINT_ID: u32 = 1;

pub(crate) fn attribute(body: &mut Vec<u8>, tag: u8, name: &str, value: &[u8]) {
    body.push(tag);
    for field in [name.as_bytes(), value] {
        body.extend_from_slice(&(field.len() as u16).to_be_bytes());
        body.extend_from_slice(field);
    }
}

pub(crate) fn operation(uri: &str, op: u8, id: u32) -> Vec<u8> {
    let mut data = vec![2, 0, 0, op]; // IPP 2.0
    data.extend_from_slice(&id.to_be_bytes());
    data.push(1);
    attribute(&mut data, 0x47, "attributes-charset", b"utf-8");
    attribute(&mut data, 0x48, "attributes-natural-language", b"en");
    attribute(&mut data, 0x45, "printer-uri", uri.as_bytes());
    attribute(&mut data, 0x42, "requesting-user-name", b"kui");
    data
}

pub(crate) fn request(uri: &str, media: Media, raster: &[u8]) -> Vec<u8> {
    let mut data = operation(uri, 2, PRINT_ID);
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

pub(crate) fn field<'a>(d: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = u16::from_be_bytes(d.get(..2)?.try_into().ok()?) as usize;
    let data = d.get(2..2 + n)?;
    *d = &d[2 + n..];
    Some(data)
}
