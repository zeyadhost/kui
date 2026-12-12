//! Read-only inventory of constant _HID and _CID declarations. This
//! intentionally does not execute methods or enable hardware from a match.
#[derive(Default)]
pub struct Inventory {
    pub batteries: usize,
    pub i2c_hid: usize,
    pub ac_adapters: usize,
}

fn package(b: &[u8]) -> Option<(&[u8], usize)> {
    let first = *b.first()?;
    let extra = usize::from(first >> 6);
    if extra != 0 && first & 0x30 != 0 {
        return None;
    }
    let mut size = usize::from(first & if extra == 0 { 63 } else { 15 });
    for i in 0..extra {
        size |= usize::from(*b.get(i + 1)?) << (4 + 8 * i);
    }
    Some((b.get(1 + extra..size)?, size))
}

fn name_len(name: &[u8]) -> Option<usize> {
    let mut n = 0;
    while matches!(name.get(n), Some(b'\\' | b'^')) {
        n += 1;
    }
    let segments = match *name.get(n)? {
        0x2e => {
            n += 1;
            2
        }
        0x2f => {
            n += 2;
            usize::from(*name.get(n - 1)?)
        }
        _ => 1,
    };
    let end = n + segments * 4;
    if segments == 0
        || !name
            .get(n..end)?
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
    {
        return None;
    }
    Some(end)
}
#[derive(Default)]
struct Ids {
    battery: bool,
    hid: bool,
    ac: bool,
}
impl Ids {
    fn inspect(&mut self, data: &[u8]) {
        self.battery |=
            data.starts_with(b"\x0dPNP0C0A\0") || data.starts_with(b"\x0c\x41\xd0\x0c\x0a");
        self.hid |= data.starts_with(b"\x0dPNP0C50\0")
            || data.starts_with(b"\x0dACPI0C50\0")
            || data.starts_with(b"\x0c\x41\xd0\x0c\x50");
        self.ac |= data.starts_with(b"\x0dACPI0003\0");
    }
}
impl Inventory {
    pub fn scan(&mut self, table: &[u8]) {
        if let Some(aml) = table.get(36..) {
            self.terms(aml, 0);
        }
    }
    fn terms(&mut self, mut terms: &[u8], depth: usize) {
        if depth > 24 {
            return;
        }
        while !terms.is_empty() {
            // Do not interpret bytes of buffers, method bodies or literal
            // packages as device objects.
            if matches!(terms[0], 0x11..=0x14) {
                if let Some((_, len)) = package(&terms[1..]) {
                    terms = &terms[1 + len..];
                    continue;
                }
            }
            let device = terms.starts_with(b"\x5b\x82");
            let offset = if device {
                2
            } else if terms[0] == 0x10 {
                1
            } else {
                0
            };
            if offset != 0 {
                if let Some((body, len)) = package(&terms[offset..]) {
                    if let Some(name) = name_len(body) {
                        let fields = &body[name..];
                        if device {
                            let mut ids = Ids::default();
                            let mut bytes = fields;
                            while !bytes.is_empty() {
                                if bytes.starts_with(b"\x08_HID") || bytes.starts_with(b"\x08_CID")
                                {
                                    ids.inspect(&bytes[5..]);
                                }
                                let prefix = if bytes.starts_with(b"\x5b\x82") {
                                    2
                                } else if matches!(bytes[0], 0x10..=0x14) {
                                    1
                                } else {
                                    0
                                };
                                if prefix != 0 {
                                    if let Some((_, n)) = package(&bytes[prefix..]) {
                                        bytes = &bytes[prefix + n..];
                                        continue;
                                    }
                                }
                                bytes = &bytes[1..];
                            }
                            self.batteries += ids.battery as usize;
                            self.i2c_hid += ids.hid as usize;
                            self.ac_adapters += ids.ac as usize;
                        }
                        self.terms(fields, depth + 1);
                        terms = &terms[offset + len..];
                        continue;
                    }
                }
            }
            terms = &terms[1..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn id_forms_bounds_and_buffers() {
        let mut i = Inventory::default();
        let mut table = vec![0; 36];
        table.extend_from_slice(b"\x5b\x82\x0fBAT0\x08_HID\x0c\x41\xd0\x0c\x0a");
        table.extend_from_slice(b"\x5b\x82\x14TPD0\x08_CID\x0dACPI0C50\0");
        i.scan(&table);
        assert_eq!((i.batteries, i.i2c_hid), (1, 1));
        let mut hidden = vec![0; 36];
        hidden.extend_from_slice(&[0x11, (table.len() - 36 + 1) as u8]);
        hidden.extend_from_slice(&table[36..]);
        i.scan(&hidden);
        i.scan(&table[..table.len() - 1]);
        assert_eq!((i.batteries, i.i2c_hid), (2, 1));
        assert!(package(&[0xc0, 0xff]).is_none());
    }
}
