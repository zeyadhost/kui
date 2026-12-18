// SPDX-License-Identifier: MIT
//! Keep selection independent of the eight-row display budget.
use super::{
    association::{advertisement, Band, Beacon},
    firmware::Result,
    regulatory::ChannelPlan,
};
use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;
use zeroize::Zeroizing;

const ROWS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Security {
    Open,
    Locked,
    ListenOnly,
    Wpa2,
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
}

impl Row {
    pub fn high(&self) -> bool {
        self.identity.band == Band::High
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
        }
    }
}

#[derive(Default)]
pub struct Survey {
    target: Option<Zeroizing<Vec<u8>>>,
    selected: Option<Identity>,
    rows: Vec<Row>,
    truncated: bool,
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
        let Some(rule) = plan.get(channel).filter(|c| c.may_listen) else {
            return;
        };
        let Some(ad) = advertisement(data, channel) else {
            return;
        };
        let requested = self.target.as_ref().is_some_and(|target| {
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
        if !rule.may_join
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

    // Prefer a joinable AP within each name and band. Pin the requested name
    // even if eight other networks are louder. Never bound selection by rows.
    fn record(
        &mut self,
        ad: super::association::Advertisement<'_>,
        identity: Identity,
        dbm: i16,
        requested: bool,
        plan: &ChannelPlan,
    ) {
        let name = ad.ssid;
        let security = if !plan.get(identity.channel).is_some_and(|c| c.may_join) {
            Security::ListenOnly
        } else if !ad.private() {
            Security::Open
        } else if ad
            .eligible(dbm)
            .is_some_and(|mut ap| ap.authorize(plan).is_ok() && ap.enable_wpa(name).is_ok())
        {
            Security::Wpa2
        } else {
            Security::Locked
        };
        if let Some(row) = self
            .rows
            .iter_mut()
            .find(|r| r.name.as_slice() == name && r.identity.band == identity.band)
        {
            if (security == Security::Wpa2, dbm) > (row.security == Security::Wpa2, row.dbm) {
                row.identity = identity;
                row.dbm = dbm;
                row.security = security;
            }
            return;
        }
        if self.rows.len() == ROWS {
            self.truncated = true;
            let Some((idx, weakest)) = self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.requested)
                .min_by_key(|(_, r)| r.dbm)
            else {
                return;
            };
            if !requested && dbm <= weakest.dbm {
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
        });
    }

    fn print_rows(&mut self, output: &mut dyn FnMut(&str, Option<&str>)) {
        self.rows
            .sort_unstable_by_key(|r| core::cmp::Reverse(r.dbm));
        output(
            &format!(
                "wifi: scan list, visible names shown={}{}",
                self.rows.len(),
                if self.truncated { " (limit 8)" } else { "" }
            ),
            None,
        );
        self.report_bands(output);
        for (i, row) in self.rows.iter().enumerate() {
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
