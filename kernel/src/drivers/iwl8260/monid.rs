// SPDX-License-Identifier: MIT
//! Fixed destination, fixed public input. Exactly one inspection and at most
//! one paid request while this station still owns its lease and DMA rings.
use super::{
    firmware::Result,
    https::{self, Target},
    ipv4::DhcpMessage,
    log_record::MonidKey,
    Log, Timer,
};
use crate::monid::{
    self,
    receipt::{Receipt, QUOTE},
};
use alloc::{format, vec, vec::Vec};
use zeroize::Zeroizing;
extern "C" {
    fn monid_decode(inspect: i32, status: i32, data: *const u8, len: usize, out: *mut u32) -> i32;
}

fn post(
    link: &mut dyn https::Link,
    mac: [u8; 6],
    lease: DhcpMessage,
    key: &[u8],
    inspect: bool,
) -> Result<[u32; 3]> {
    let (path, body) = if inspect {
        (
            "inspect",
            r#"{"provider":"litescrape","endpoint":"/github/releases"}"#,
        )
    } else {
        (
            "run",
            r#"{"provider":"litescrape","endpoint":"/github/releases","input":{"queryParams":{"owner":"zeyadhost","repo":"kui","limit":1}},"maxCost":0.000150}"#,
        )
    };
    let head = format!(
        "POST /v1/{path} HTTP/1.1\r\nHost: api.monid.ai\r\n\
         Content-Type: application/json\r\nAccept: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\nAuthorization: Bearer ",
        body.len()
    );
    let mut req = Zeroizing::new(Vec::with_capacity(head.len() + key.len() + 4 + body.len()));
    req.extend_from_slice(head.as_bytes());
    req.extend_from_slice(key);
    req.extend_from_slice(b"\r\n\r\n");
    req.extend_from_slice(body.as_bytes());
    let mut buf = Zeroizing::new(vec![0u8; 65536]);
    let mut used = 0;
    let status = https::exchange(
        link,
        mac,
        lease,
        "api.monid.ai",
        &req,
        Target::Monid(&mut buf, &mut used),
        15_000_000,
    )?;
    let mut fields = [0; 3];
    // Single boot CPU. The shared decoder copies and wipes the bounded
    // response and returns only micro-USD, billing presence and version bits.
    if unsafe {
        monid_decode(
            inspect as i32,
            status.into(),
            buf.as_ptr(),
            used,
            fields.as_mut_ptr(),
        )
    } != 1
    {
        return Err("Monid rejected or invalid reply");
    }
    Ok(fields)
}

pub(super) fn run(
    link: &mut dyn https::Link,
    mac: [u8; 6],
    lease: DhcpMessage,
    vault: Option<MonidKey>,
    log: &mut Log,
) {
    let execute = || -> Result<Receipt> {
        let key = vault
            .and_then(|v| v.open(crate::boot_asset(b"kui-monid.vault")?))
            .ok_or("no unlocked Monid key")?;
        // A spent slot blocks even the free inspection. Only claim the slot
        // once the quote matches and we are ready to attempt the paid POST.
        if monid::reserved() {
            return Err("boot reservation already used");
        }
        if post(link, mac, lease, &key, true)?[0] != QUOTE {
            return Err("price changed, run refused");
        }
        let timer = Timer::new()?;
        if !monid::reserve() {
            return Err("boot reservation already used");
        }
        log(monid::PENDING);
        let start = timer.now();
        let [cost, billed, release] = post(link, mac, lease, &key, false)?;
        let ms = timer.now().wrapping_sub(start) / timer.0 / 1000;
        if ms > 16383 {
            return Err("run exceeded receipt time range");
        }
        Ok(Receipt::Completed {
            fixture: false,
            charge: (billed == 1).then_some(cost),
            ms: ms as u32,
            release: release as u8,
        })
    };
    match execute() {
        Ok(r) => {
            monid::publish(r);
            log("Monid: COMPLETED, receipt ready");
        }
        Err(e) => log(&format!(
            "Monid: {e}. Saved capture. Check runs before retrying."
        )),
    }
}
