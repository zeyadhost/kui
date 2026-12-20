// SPDX-License-Identifier: MIT
//! Bound scan memory independently of the panel viewport and join selection.
use super::{
    association::{advertisement, Advertisement, Band, Beacon},
    firmware::Result,
    regulatory::ChannelPlan,
};
use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;
use zeroize::Zeroizing;

const ROWS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Security {
    Open,
    Locked,
    ListenOnly,
    Wpa2,
    Hidden,
    Sae,
    PmfRequired,
    Enterprise,
    Cipher,
    Mode,
    InvalidRsn,
}

// Informational only. Association always runs the driver's own eligibility,
// channel authorization and WPA2 checks, including after a panel selection.
#[derive(Default, Clone, Copy)]
struct Profile {
    sae: bool,
    psk: bool,
    enterprise: bool,
    ccmp: bool,
    mfpc: bool,
    mfpr: bool,
}

impl Profile {
    fn parse(ie: &[u8]) -> Option<Self> {
        fn suites(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
            let count = u16::from_le_bytes(bytes.get(..2)?.try_into().ok()?) as usize;
            if count == 0 {
                return None;
            }
            bytes[2..].split_at_checked(count * 4)
        }
        if ie.get(..2)? != [1, 0] {
            return None;
        }
        let (pairwise, rest) = suites(ie.get(6..)?)?;
        let (akms, tail) = suites(rest)?;
        let has = |suites: &[u8], id| suites.chunks_exact(4).any(|s| s == [0, 15, 172, id]);
        let caps = match tail {
            [] => 0,
            [caps, _, ..] => *caps,
            _ => return None,
        };
        Some(Self {
            sae: has(akms, 8) || has(akms, 9),
            psk: has(akms, 2),
            enterprise: has(akms, 1) || has(akms, 3) || has(akms, 5),
            ccmp: ie[2..6] == [0, 15, 172, 4] && has(pairwise, 4),
            mfpc: caps & 0x80 != 0,
            mfpr: caps & 0x40 != 0,
        })
    }

    fn inspect(ad: Advertisement<'_>) -> core::result::Result<Self, Security> {
        // advertisement() has validated every IE boundary. Read RSN directly
        // so an unsupported mandatory rate cannot conceal an SAE network.
        let mut ies = &ad.frame[36..];
        let mut profile = None;
        while !ies.is_empty() {
            let (ie, rest) = ies.split_at(2 + usize::from(ies[1]));
            if ie[0] == 48 {
                if profile.is_some() {
                    return Err(Security::InvalidRsn);
                }
                profile = Some(Self::parse(&ie[2..]).ok_or(Security::InvalidRsn)?);
            }
            ies = rest;
        }
        profile.ok_or(Security::Locked)
    }

    fn blocked(self) -> Security {
        if self.sae && !self.psk {
            Security::Sae
        } else if self.mfpr {
            Security::PmfRequired
        } else if self.enterprise && !self.psk {
            Security::Enterprise
        } else if !self.ccmp {
            Security::Cipher
        } else if !self.psk {
            Security::Locked
        } else {
            Security::InvalidRsn
        }
    }
}

// Never format the station identity for serial or the exported log.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub band: Band,
    pub channel: u16,
    pub bssid: [u8; 6],
}

#[derive(Clone)]
pub struct Row {
    pub name: Zeroizing<Vec<u8>>,
    pub identity: Identity,
    pub dbm: i16,
    pub security: Security,
    requested: bool,
    profile: Profile,
}

impl Row {
    pub fn high(&self) -> bool {
        self.identity.band == Band::High
    }

    pub fn transition(&self) -> bool {
        self.profile.sae && self.profile.psk
    }

    pub fn authentication(&self) -> Option<&'static str> {
        if self.transition() {
            Some("WPA2-PSK / WPA3-SAE transition")
        } else if self.profile.sae {
            Some("WPA3-SAE")
        } else if self.profile.psk && self.profile.ccmp {
            Some("WPA2-PSK / CCMP")
        } else if self.profile.enterprise {
            Some("Enterprise (802.1X)")
        } else {
            None
        }
    }

    pub fn protection(&self) -> &'static str {
        if self.profile.mfpr {
            "Required (MFPR)"
        } else if self.profile.mfpc {
            "Optional (MFPC)"
        } else {
            "Not advertised"
        }
    }

    pub fn associated(ap: &Beacon) -> Self {
        Self {
            name: Zeroizing::new(ap.name().to_vec()),
            identity: Identity {
                band: ap.band,
                channel: ap.channel,
                bssid: ap.bssid,
            },
            dbm: ap.dbm,
            security: Security::Wpa2,
            requested: true,
            profile: ap
                .rsne
                .get(2..)
                .and_then(Profile::parse)
                .unwrap_or_default(),
        }
    }
}

#[derive(Default)]
pub struct Survey {
    target: Option<Zeroizing<Vec<u8>>>,
    selected: Option<Identity>,
    rows: Vec<Row>,
    truncated: bool,
    beacons: u32,
    rejected: u32,
    nearest: Option<i16>,
    pub result: Option<Beacon>,
}

impl Survey {
    pub fn for_network(target: &[u8]) -> Self {
        Self {
            target: Some(Zeroizing::new(target.to_vec())),
            ..Self::default()
        }
    }

    pub fn select(mut self, selected: Option<Identity>) -> Self {
        self.selected = selected;
        self
    }

    pub fn snapshot(&self) -> Vec<Row> {
        let mut rows = self.rows.clone();
        rows.sort_unstable_by_key(|r| core::cmp::Reverse(r.dbm));
        rows
    }

    fn report_bands(&self, output: &mut dyn FnMut(&str, Option<&str>)) {
        if self.target.is_none() {
            return;
        }
        let low = self.rows.iter().any(|r| r.requested && !r.high());
        let high = self.rows.iter().any(|r| r.requested && r.high());
        output(
            match (low, high) {
                (true, true) => "wifi: requested network heard on both 2.4 GHz and 5 GHz",
                (true, false) => "wifi: requested network heard on 2.4 GHz only",
                (false, true) => "wifi: requested network heard on 5 GHz only",
                (false, false) => "wifi: requested network absent from both scanned bands",
            },
            None,
        );
    }

    pub fn observe(&mut self, data: &[u8], channel: u16, dbm: i16, gp2: u32, plan: &ChannelPlan) {
        // Count beacon-shaped MPDUs, including failures of the CRC, IE and
        // channel checks. No fields from rejected frames enter a row.
        if data.get(4) != Some(&0x80) {
            return;
        }
        self.beacons = self.beacons.saturating_add(1);
        let Some(rule) = plan.get(channel).filter(|c| c.may_listen) else {
            self.rejected = self.rejected.saturating_add(1);
            return;
        };
        let Some(ad) = advertisement(data, channel) else {
            self.rejected = self.rejected.saturating_add(1);
            return;
        };
        let requested = !ad.hidden()
            && self.target.as_ref().is_some_and(|target| {
                let delta = ad.ssid.len() as i16 - target.len() as i16;
                if self.nearest.is_none_or(|old| delta.abs() < old.abs()) {
                    self.nearest = Some(delta);
                }
                target.as_slice() == ad.ssid
            });
        let identity = Identity {
            band: rule.band,
            channel,
            bssid: ad.bssid,
        };
        self.record(ad, identity, dbm, requested, plan);
        // A typed lab name can select any eligible candidate. A panel join
        // requires the exact row again, even across firmware restarts.
        if ad.hidden()
            || !rule.may_join
            || (self.target.is_some() && !requested)
            || self.selected.is_some_and(|selected| selected != identity)
            || self.result.as_ref().is_some_and(|old| old.dbm >= dbm)
        {
            return;
        }
        let Some(mut ap) = ad.eligible(dbm) else {
            return;
        };
        if ap.authorize(plan).is_err() {
            return;
        }
        if let Some(target) = &self.target {
            if ap.enable_wpa(target).is_err() {
                return;
            }
        }
        ap.gp2 = gp2;
        self.result = Some(ap);
    }

    // A hidden beacon must not erase a revealed name or lend that name
    // its signal/security. A later visible beacon replaces the placeholder.
    fn record(
        &mut self,
        ad: Advertisement<'_>,
        identity: Identity,
        dbm: i16,
        requested: bool,
        plan: &ChannelPlan,
    ) {
        let parsed = Profile::inspect(ad);
        let security = if ad.hidden() {
            Security::Hidden
        } else if !plan.get(identity.channel).is_some_and(|c| c.may_join) {
            Security::ListenOnly
        } else if !ad.private() {
            Security::Open
        } else if let Some(mut ap) = ad.eligible(dbm) {
            if ap.authorize(plan).is_err() {
                Security::ListenOnly
            } else if ap.enable_wpa(ad.ssid).is_ok() {
                Security::Wpa2
            } else {
                parsed.map_or_else(|reason| reason, Profile::blocked)
            }
        } else {
            match parsed {
                Ok(p) if p.sae && !p.psk => Security::Sae,
                Ok(p) if p.mfpr => Security::PmfRequired,
                _ => Security::Mode,
            }
        };
        let name = if ad.hidden() { &[][..] } else { ad.ssid };
        let profile = parsed.unwrap_or_default();
        if let Some(row) = self.rows.iter_mut().find(|r| r.identity == identity) {
            if ad.hidden() && !row.name.is_empty() {
                return;
            }
            if row.name.as_slice() == name && row.security == security {
                row.dbm = row.dbm.max(dbm);
            } else {
                row.name = Zeroizing::new(name.to_vec());
                row.requested = requested;
                row.security = security;
                row.dbm = dbm;
            }
            row.profile = profile;
            return;
        }
        if self.rows.len() == ROWS {
            self.truncated = true;
            let Some((idx, weakest)) = self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| Some(r.identity) != self.selected)
                .min_by_key(|(_, r)| (r.requested, r.dbm))
            else {
                return;
            };
            if Some(identity) != self.selected
                && (requested, dbm) <= (weakest.requested, weakest.dbm)
            {
                return;
            }
            self.rows.swap_remove(idx);
        }
        self.rows.push(Row {
            name: Zeroizing::new(name.to_vec()),
            security,
            identity,
            dbm,
            requested,
            profile,
        });
    }

    pub fn report(&self, output: &mut dyn FnMut(&str, Option<&str>)) {
        let count = |security| self.rows.iter().filter(|r| r.security == security).count();
        output(
            &format!(
                "wifi: beacons={} invalid/off-channel={} unique BSS={}{} saturated={}",
                self.beacons,
                self.rejected,
                self.rows.len(),
                if self.truncated { "+" } else { "" },
                if self.truncated { "yes" } else { "no" },
            ),
            None,
        );
        output(
            &format!(
                "wifi: joinable={} hidden={} listen-only={} open={} locked={} mode={}",
                count(Security::Wpa2),
                count(Security::Hidden),
                count(Security::ListenOnly),
                count(Security::Open),
                count(Security::Locked),
                count(Security::Mode),
            ),
            None,
        );
        output(
            &format!(
                "wifi: SAE={} transition={} MFPR={} MFPC={} enterprise={} cipher={} bad-RSN={}",
                self.rows.iter().filter(|r| r.profile.sae).count(),
                self.rows.iter().filter(|r| r.transition()).count(),
                self.rows.iter().filter(|r| r.profile.mfpr).count(),
                self.rows.iter().filter(|r| r.profile.mfpc).count(),
                count(Security::Enterprise),
                count(Security::Cipher),
                count(Security::InvalidRsn),
            ),
            None,
        );
    }

    fn print_rows(&mut self, output: &mut dyn FnMut(&str, Option<&str>)) {
        self.rows
            .sort_unstable_by_key(|r| core::cmp::Reverse(r.dbm));
        output(
            &format!(
                "wifi: scan list, visible names shown={}{}",
                self.rows.iter().filter(|r| !r.name.is_empty()).count(),
                if self.truncated { " (saturated)" } else { "" }
            ),
            None,
        );
        self.report_bands(output);
        for (i, row) in self.rows.iter().filter(|r| !r.name.is_empty()).enumerate() {
            // Quoting makes leading and trailing spaces visible. Hex for
            // binary names bounds the label to 66 cells on the lab display.
            let mut name = Zeroizing::new(String::with_capacity(66));
            if row.name.iter().all(|b| (b' '..=b'~').contains(b)) {
                name.push('"');
                name.extend(
                    row.name
                        .iter()
                        .flat_map(|b| b.escape_ascii())
                        .map(char::from),
                );
                name.push('"');
            } else {
                name.push_str("0x");
                for b in row.name.iter() {
                    let _ = write!(name, "{b:02x}");
                }
            }
            output(
                &format!(
                    "wifi: #{} channel={} RSSI={} dBm requested={}",
                    i + 1,
                    row.identity.channel,
                    row.dbm,
                    if self.target.is_none() {
                        "n/a"
                    } else if row.requested {
                        "yes"
                    } else {
                        "no"
                    }
                ),
                Some(&name),
            );
        }
        if let Some(target) = &self.target {
            if !target.is_empty() && !self.rows.iter().any(|r| r.requested) {
                let mut hint = Zeroizing::new(String::with_capacity(96));
                let _ = write!(
                    hint,
                    "length={} first='{}' last='{}' ",
                    target.len(),
                    target[0].escape_ascii(),
                    target[target.len() - 1].escape_ascii()
                );
                if let Some(delta) = self.nearest {
                    let _ = write!(hint, "closest length minus requested={delta:+}");
                } else {
                    hint.push_str("no visible candidate");
                }
                // Empty public text marks a wholly local line. No identifying
                // character or length is ever passed to boot_log.
                output("", Some(&hint));
            }
        }
    }

    // The first argument is safe for serial and log export. The second
    // is a local framebuffer suffix only. Escape control and non-ASCII bytes.
    pub fn finish(mut self, output: &mut dyn FnMut(&str, Option<&str>)) -> Result<Beacon> {
        self.print_rows(output);
        self.report(output);
        if self.target.is_none() {
            return self.result.ok_or("no eligible infrastructure beacon");
        }
        self.result.ok_or(if self.selected.is_some() {
            "Selected AP unavailable or restricted. Scan again."
        } else if self.rows.iter().any(|r| r.requested) {
            "requested network heard but no compatible WPA2 AP"
        } else {
            "requested network not found on scanned 2.4 or 5 GHz channels"
        })
    }
}

#[cfg(test)]
#[path = "survey_tests.rs"]
mod tests;
