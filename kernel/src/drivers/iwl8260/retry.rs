// SPDX-License-Identifier: MIT
//! Bound local corrections independently of the single radio retry.
use super::{firmware::Result, shutdown::StopError, wpa::PASSPHRASE_ERROR};
use alloc::{format, vec::Vec};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const ATTEMPTS: u8 = 3;
type Hidden = Zeroizing<Vec<u8>>;

#[derive(Default)]
pub struct Session {
    // The WPA2 passphrase is never retained across attempts. The two
    // service credentials are independent and consumed only after DHCP.
    #[cfg(feature = "lab-https")]
    pub monid: Option<super::log_record::MonidKey>,
    pub vault: Option<super::vault::Vault>,
    pub ssid: Option<Hidden>,
    attempts: u8,
}

impl Session {
    pub fn passphrase(
        &mut self,
        log: &mut dyn FnMut(&str),
        mut read: impl FnMut() -> Result<Hidden>,
    ) -> Result<Hidden> {
        while self.attempts < ATTEMPTS {
            self.attempts += 1;
            log(&format!(
                "wifi: Passphrase attempt {} of {ATTEMPTS}.",
                self.attempts
            ));
            log("wifi: type passphrase (8-63 printable US ASCII characters, spaces count)");
            let first = match read() {
                Ok(bytes) if bytes.len() >= 8 => bytes,
                Ok(_) | Err(PASSPHRASE_ERROR) => {
                    log("wifi: Use 8-63 printable US ASCII characters.");
                    continue;
                }
                Err(why) => return Err(why),
            };
            log("wifi: retype passphrase to confirm");
            match read() {
                Ok(second) if bool::from(first.as_slice().ct_eq(second.as_slice())) => {
                    return Ok(first)
                }
                Ok(_) | Err(PASSPHRASE_ERROR) => log("wifi: Passphrases do not match."),
                Err(why) => return Err(why),
            }
        }
        Err("passphrase attempts exhausted")
    }
}

pub enum Outcome {
    Complete,
    HandshakeFailed(&'static str),
    NetworkFailed(&'static str),
}

// Only a verified teardown can return an Outcome. Setup, cancellation and
// containment errors propagate immediately, including on the second attempt.
pub fn run(
    enabled: bool,
    mut attempt: impl FnMut(Option<&mut Session>) -> core::result::Result<Outcome, StopError>,
) -> core::result::Result<(), StopError> {
    let mut input = enabled.then(Session::default);
    let mut outcome = attempt(input.as_mut())?;
    if let (Outcome::HandshakeFailed(_) | Outcome::NetworkFailed(_), Some(session)) =
        (&outcome, input.as_mut())
    {
        if session.attempts < ATTEMPTS {
            outcome = attempt(Some(session))?;
        }
    }
    match outcome {
        Outcome::Complete => Ok(()),
        Outcome::HandshakeFailed(why) | Outcome::NetworkFailed(why) => Err(why.into()),
    }
}
