// SPDX-License-Identifier: MIT
//! Private pipe from scripts/setup-lab-log.py. Only wrapped output on stdout.
extern crate alloc;
#[path = "../../kernel/src/drivers/iwl8260/log_record.rs"]
#[allow(dead_code)]
mod record;
use std::io::{Read, Write};
use zeroize::Zeroizing;

fn main() -> Result<(), &'static str> {
    let mut input = Zeroizing::new([0u8; 16 + 512 + 1 + 63]);
    let mut pipe = std::io::stdin().lock();
    let mut len = 0;
    while len < input.len() {
        let count = pipe.read(&mut input[len..]).map_err(|_| "input failed")?;
        if count == 0 {
            break;
        }
        len += count;
    }
    if len < 16 || pipe.read(&mut [0]).unwrap_or(1) != 0 {
        return Err("invalid input");
    }
    let mut fields = input[16..len].splitn(2, |&b| b == b'\n');
    let token = fields.next().unwrap();
    let phrase = fields.next().ok_or("missing phrase")?;
    let salt = input[..16].try_into().unwrap();
    let data = match std::env::args().nth(1).as_deref() {
        None => record::provision(token, phrase, salt).map(|a| a.to_vec()),
        Some("--monid") => record::provision_monid(token, phrase, salt).map(|a| a.to_vec()),
        _ => None,
    }
    .ok_or("invalid lab credential or unlock phrase")?;
    std::io::stdout()
        .write_all(&data)
        .map_err(|_| "write failed")
}
