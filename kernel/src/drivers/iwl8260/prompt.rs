// SPDX-License-Identifier: MIT
//! Local WPA2 entry before radio bus mastering. The panel reuses credential derivation.
use super::{
    firmware::Result,
    retry::Session,
    wpa::{Credentials, MAX_PASSPHRASE, PASSPHRASE_ERROR},
    Log, Timer,
};
use crate::drivers::ps2;
use crate::input::KeyEvent;
use alloc::vec::Vec;
use core::arch::x86_64::{__cpuid, _rdrand64_step};
use zeroize::{Zeroize, Zeroizing};

fn hidden(timer: Timer, limit: usize, invalid: &'static str) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::<u8>::with_capacity(limit));
    let mut overflow = 0usize;
    let result = timer.poll(120_000_000, "input timed out", || {
        ps2::poll();
        match ps2::pop_key() {
            Some(KeyEvent::Escape | KeyEvent::Interrupt) => return Err("input cancelled"),
            Some(KeyEvent::Enter) if overflow != 0 => return Err(invalid),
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
            Some(_) => return Err(invalid),
            None => {}
        }
        Ok(false)
    });
    ps2::clear_boot_keys();
    result?;
    Ok(bytes)
}

impl Session {
    pub fn read(&mut self, timer: Timer, log: &mut Log) -> Result<Credentials> {
        if __cpuid(1).ecx & (1 << 30) == 0 {
            return Err("no hardware random source");
        }
        // Keep prompt and retry diagnostics local even on a successful attempt.
        let mark = crate::drivers::lab_log::online_checkpoint();
        let result = ps2::with_boot_keys(|| self.read_fields(timer, log));
        crate::drivers::lab_log::rewind_online(mark);
        result
    }

    fn read_fields(&mut self, timer: Timer, log: &mut Log) -> Result<Credentials> {
        if self.ssid.is_none() {
            log("wifi: M2 is sent before AP verification.");
            log("wifi: We recommend an isolated test AP and a disposable passphrase.");
            log("wifi: Check Caps Lock and US layout. Only Shift makes capitals here.");
            log("wifi: In plain kui, press F3 to test sample characters. Never type a secret there.");
            if !crate::wifi_lab() {
                log("wifi: F2 keeps Intel 8260 DMA active with persistent /home mounted.");
            } else if crate::boot_argument(b"wifi-monid=prompt") {
                log("Monid: optional single paid GitHub releases lookup after DHCP.");
            } else if crate::boot_argument(b"wifi-gateway=pair") {
                log("gateway: pair on your phone, then send one fixed model prompt (may use credit).");
                log("gateway: RAM only. No log upload. Do not photograph the pairing code.");
            } else if crate::boot_argument(b"wifi-log=online") {
                log("wifi: After DHCP send a redacted boot log to kernelui.pages.dev, then stop.");
            } else if crate::boot_argument(b"wifi-https=check") {
                log("wifi: After DHCP test HTTPS to kernelui.pages.dev, then stop.");
            } else {
                log("wifi: After M4 the radio will request a DHCP lease over CCMP, then stop.");
            }
            if crate::wifi_lab() {
                log("wifi: F2 confirms the WPA2 lab test. Esc cancels.");
            } else {
                log("wifi: F2 connects for this desktop session. Esc cancels.");
            }
        } else {
            if crate::boot_argument(b"wifi-gateway=pair") {
                log("gateway: F2 retries once with the same SSID. Esc cancels.");
            } else if crate::wifi_lab() {
                log("wifi: Handshake failed. F2 retries once with the same SSID. Esc cancels.");
            } else {
                log("wifi: Connection failed. F2 retries once with the same SSID. Esc cancels.");
            }
        }
        timer.poll(120_000_000, "lab confirmation timed out", || {
            ps2::poll();
            match ps2::pop_key() {
                Some(KeyEvent::F2) => Ok(true),
                Some(KeyEvent::Escape | KeyEvent::Interrupt) => Err("input cancelled"),
                _ => Ok(false),
            }
        })?;
        ps2::clear_boot_keys();
        if crate::wifi_lab() {
            log("wifi: WPA2 lab, US keyboard, input hidden. Enter accepts, Esc cancels (120s).");
        } else {
            log(
                "wifi: WPA2 desktop, US keyboard, input hidden. Enter accepts, Esc cancels (120s).",
            );
        }
        if self.ssid.is_none() {
            log("wifi: type the SSID of your access point");
            let ssid = hidden(timer, 32, "SSID must be 1-32 printable US ASCII characters")?;
            if ssid.is_empty() {
                return Err("empty SSID");
            }
            self.ssid = Some(ssid);
        }
        let mut password =
            self.passphrase(log, || hidden(timer, MAX_PASSPHRASE, PASSPHRASE_ERROR))?;
        #[cfg(feature = "lab-https")]
        if crate::boot_argument(b"wifi-log=online") && self.vault.is_none() {
            use super::log_record;
            let data = crate::checked_boot_asset(b"kui-log.vault")
                .map_err(|_| log_record::INVALID)?
                .unwrap_or_default();
            if log_record::present(data)? {
                log("lab-log: Unlock lab vault (hidden). Esc cancels.");
                let phrase = hidden(timer, 63, "invalid unlock phrase")?;
                let token = log_record::unlock(data, &phrase).ok_or("lab vault unlock failed")?;
                let mut key = Zeroizing::new([0u8; 32]);
                random(&mut key[..])?;
                self.vault = Some(super::vault::Vault::seal(&token, key)?);
            }
        }
        #[cfg(feature = "lab-https")]
        if crate::boot_argument(b"wifi-monid=prompt") && self.monid.is_none() {
            use super::log_record::{MonidKey, MONID_SIZE};
            match crate::boot_asset(b"kui-monid.vault") {
                Some(data) if data.len() == MONID_SIZE && data.starts_with(b"KUIMON01") => {
                    log("Monid: litescrape /github/releases, quoted $0.000150 maximum.");
                    log("Type /monid and Enter to authorize one run. Enter alone skips.");
                    if hidden(timer, 6, "invalid lab command")?.as_slice() == b"/monid" {
                        log("Monid: unlock Monid vault (hidden). Esc cancels.");
                        let phrase = hidden(timer, 63, "invalid unlock phrase")?;
                        self.monid = MonidKey::derive(data, &phrase);
                    }
                }
                _ => log("Monid: no usable Monid vault, using saved capture."),
            }
        }
        let ssid = self.ssid.as_ref().ok_or("empty SSID")?;
        credentials(ssid.clone(), &mut password)
    }
}

pub(super) fn credentials(ssid: Zeroizing<Vec<u8>>, password: &mut [u8]) -> Result<Credentials> {
    if __cpuid(1).ecx & (1 << 30) == 0 {
        password.zeroize();
        return Err("no hardware random source");
    }
    let mut keys = Credentials::new(ssid, password)?;
    random(&mut keys.snonce)?;
    Ok(keys)
}

pub(super) fn random(bytes: &mut [u8]) -> Result<()> {
    for chunk in bytes.chunks_exact_mut(8) {
        let mut word = Zeroizing::new(0u64);
        if !(0..10).any(|_| unsafe { _rdrand64_step(&mut word) == 1 }) {
            return Err("RDRAND failed");
        }
        chunk.copy_from_slice(&word.to_ne_bytes());
    }
    Ok(())
}
