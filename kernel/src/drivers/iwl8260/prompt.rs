// SPDX-License-Identifier: MIT
//! Lab-only local keyboard input, before radio bus mastering or USB init.
use super::{
    firmware::Result,
    wpa::{Credentials, LAB_LENGTH},
    Log, Timer,
};
use crate::drivers::ps2::{self, KeyEvent};
use alloc::vec::Vec;
use core::arch::x86_64::{__cpuid, _rdrand64_step};
use zeroize::{Zeroize, Zeroizing};

fn hidden(timer: Timer, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::<u8>::with_capacity(limit));
    let mut overflow = 0usize;
    let result = timer.poll(120_000_000, "input timed out", || {
        ps2::poll();
        match ps2::pop_key() {
            Some(KeyEvent::Escape | KeyEvent::Interrupt) => return Err("input cancelled"),
            Some(KeyEvent::Enter) if overflow != 0 => return Err("input too long"),
            Some(KeyEvent::Enter) => return Ok(true),
            Some(KeyEvent::Backspace) if overflow != 0 => overflow -= 1,
            Some(KeyEvent::Backspace) => {
                if let Some(byte) = bytes.last_mut() {
                    byte.zeroize();
                    bytes.pop();
                }
            }
            Some(KeyEvent::Char(' '..='~')) if bytes.len() == limit => overflow += 1,
            Some(KeyEvent::Char(c @ ' '..='~')) => bytes.push(c as u8),
            Some(_) => return Err("expected printable US ASCII"),
            None => {}
        }
        Ok(false)
    });
    ps2::clear_boot_keys();
    result?;
    Ok(bytes)
}

pub fn read(timer: Timer, log: &mut Log) -> Result<Credentials> {
    if __cpuid(1).ecx & (1 << 30) == 0 {
        return Err("no hardware random source");
    }
    ps2::with_boot_keys(|| read_fields(timer, log))
}

fn read_fields(timer: Timer, log: &mut Log) -> Result<Credentials> {
    log("wifi: M2 is sent before AP verification. Use only your isolated test AP.");
    log("wifi: F2 confirms a fresh random passphrase for this boot only. Esc cancels.");
    timer.poll(120_000_000, "lab confirmation timed out", || {
        ps2::poll();
        match ps2::pop_key() {
            Some(KeyEvent::F2) => Ok(true),
            Some(KeyEvent::Escape | KeyEvent::Interrupt) => Err("input cancelled"),
            _ => Ok(false),
        }
    })?;
    ps2::clear_boot_keys();
    log("wifi: WPA2 lab, US keyboard, input hidden. Enter accepts, Esc cancels (120s).");
    log("wifi: type the SSID of your access point");
    let ssid = hidden(timer, 32)?;
    if ssid.is_empty() {
        return Err("empty SSID");
    }
    log("wifi: type passphrase (32 random lowercase hex characters). Remove it from the AP after testing.");
    let mut password = hidden(timer, LAB_LENGTH)?;
    let mut keys = Credentials::for_lab(ssid, &mut password)?;
    for chunk in keys.snonce.chunks_exact_mut(8) {
        let mut word = Zeroizing::new(0u64);
        if !(0..10).any(|_| unsafe { _rdrand64_step(&mut word) == 1 }) {
            return Err("RDRAND failed");
        }
        chunk.copy_from_slice(&word.to_ne_bytes());
    }
    Ok(keys)
}
