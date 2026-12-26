//! Non-blocking Wi-Fi network manager for Marvell 88W8786U (MIT, clean-room).
//!
//! Combines Marvell firmware commands/events, association, WPA2 four-way
//! handshake and ordered key installation, IPv4 stack polling (ARP/DHCP/ICMP/
//! UDP/DNS/TCP) and a non-blocking HTTP OpenUI fetch job over `wifi::RadioBus`.
//! Never blocks a desktop frame on firmware response deadlines: all command
//! completions are polled against caller-supplied `now_ms`.
use super::http::{self, HttpResponse, HttpUrl};
use super::net::{ipv4_str, NetworkStack, NetEvent, ETHER_EAPOL};
use super::wifi::{self, AccessPoint, RadioBus, WifiSecurityMode};
use super::wpa2::{WpaEvent, Wpa2Keys, Wpa2Supplicant};
use alloc::{collections::VecDeque, format, string::String, vec, vec::Vec};

const TYPE_CMD_MASK: u16 = 0x7fff;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingKind {
    ScanBatch,
    DeauthOld,
    MacCtl,
    Assoc,
    KeyPtk,
    KeyGtk,
}

struct PendingCmd {
    kind: PendingKind,
    cmd_code: u16,
    sent_ms: u64,
    timeout_ms: u64,
}

struct ScanJob {
    batches: Vec<Vec<u8>>,
    idx: usize,
    found: Vec<AccessPoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnStep {
    Start,
    WaitOldDeauth,
    EnsureMac,
    SubmitAssoc,
    WaitAssoc,
    Handshake,
    InstallingPtk,
    InstallingGtk,
}

struct ConnJob {
    ap: AccessPoint,
    wpa: Option<Wpa2Supplicant>,
    step: ConnStep,
    keys: Option<Wpa2Keys>,
    keys_due_ms: u64,
    started_ms: u64,
}

enum FetchStage {
    ResolvingDns,
    Running { id: usize, resp: HttpResponse },
}

struct FetchJob {
    url: HttpUrl,
    stage: FetchStage,
    dns_token: u32,
    deadline_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetStatus {
    pub phase: String,
    pub detail: String,
    pub l2_connected: bool,
    pub authorized: bool,
    pub ip_bound: bool,
    pub ssid: String,
    pub ip_text: String,
    pub mask_text: String,
    pub gateway_text: String,
    pub dns_text: String,
    pub gateway_ping_ms: Option<u64>,
    pub ping_note: String,
    pub fetch_note: String,
    pub busy: bool,
}

pub struct WifiNetManager {
    pub mac: [u8; 6],
    pub cmd_out: u8,
    pub cmd_in: u8,
    pub data_out: u8,
    pub data_in: u8,
    pub key_api_major: u8,
    seq: u16,
    pending: Option<PendingCmd>,
    aps: Vec<AccessPoint>,
    scan_job: Option<ScanJob>,
    conn_job: Option<ConnJob>,
    fetch_job: Option<FetchJob>,
    l2_up: bool,
    authorized: bool,
    link_bssid: [u8; 6],
    ssid_display: String,
    detail_note: String,
    ping_note: String,
    gateway_ping_ms: Option<u64>,
    gateway_ping_auto_tried: bool,
    fetch_note: String,
    last_fetch: Option<(String, String)>,
    pub log_lines: VecDeque<String>,
    net: NetworkStack,
    last_pipe_poll_ms: u64,
    eapol_log_budget: u8,
    data_log_budget: u8,
    data_err_budget: u8,
    m1_first_ms: Option<u64>,
    m2_usb_ms: Option<u64>,
}

fn link_timing_note(now_ms: u64, m1_ms: Option<u64>, m2_ms: Option<u64>) -> String {
    match (m1_ms, m2_ms) {
        (Some(a), Some(b)) => format!(" [m1+{}ms, m2tx+{}ms]", now_ms.saturating_sub(a), now_ms.saturating_sub(b)),
        (Some(a), None) => format!(" [m1+{}ms]", now_ms.saturating_sub(a)),
        _ => String::new(),
    }
}

fn push_log(list: &mut VecDeque<String>, line: String) {
    if list.len() >= 80 {
        list.pop_front();
    }
    list.push_back(line);
}

impl WifiNetManager {
    pub fn new(
        mac: [u8; 6],
        cmd_out: u8,
        cmd_in: u8,
        data_out: u8,
        data_in: u8,
        key_api_major: u8,
        boot_aps: Vec<AccessPoint>,
        now_ms: u64,
    ) -> Self {
        let net = NetworkStack::new(mac, now_ms as u32 ^ 0x5a5a_a5a5);
        let mut log = VecDeque::new();
        push_log(&mut log, format!("Wi-Fi ready ({} scanned networks, key api v{})", boot_aps.len(), key_api_major));
        Self {
            mac,
            cmd_out,
            cmd_in,
            data_out,
            data_in,
            key_api_major,
            seq: 0,
            pending: None,
            aps: boot_aps,
            scan_job: None,
            conn_job: None,
            fetch_job: None,
            l2_up: false,
            authorized: false,
            link_bssid: [0; 6],
            ssid_display: String::new(),
            detail_note: String::from("Select a network to connect"),
            ping_note: String::new(),
            gateway_ping_ms: None,
            gateway_ping_auto_tried: false,
            fetch_note: String::new(),
            last_fetch: None,
            log_lines: log,
            net,
            last_pipe_poll_ms: 0,
            eapol_log_budget: 6,
            data_log_budget: 4,
            data_err_budget: 3,
            m1_first_ms: None,
            m2_usb_ms: None,
        }
    }

    fn next_seq(&mut self) -> u16 {
        self.seq = self.seq.wrapping_add(1);
        let s = self.seq & 0x00ff;
        if s == 0 {
            self.seq = self.seq.wrapping_add(1);
            1
        } else {
            s
        }
    }

    fn submit_cmd(
        &mut self,
        bus: &mut impl RadioBus,
        cmd_code: u16,
        kind: PendingKind,
        frame: &[u8],
        timeout_ms: u64,
        now_ms: u64,
    ) -> bool {
        if self.pending.is_some() {
            return false;
        }
        if !wifi::send_bulk(bus, self.cmd_out, frame, 512, 25) {
            return false;
        }
        self.pending = Some(PendingCmd {
            kind,
            cmd_code,
            sent_ms: now_ms,
            timeout_ms,
        });
        true
    }

    fn send_eth_frame(&self, bus: &mut impl RadioBus, eth: &[u8], priority: u8) -> bool {
        let mut buf = [0u8; 2048];
        let Some(n) = wifi::build_data_tx(eth, &mut buf, priority) else {
            return false;
        };
        bus.bulk(self.data_out, &mut buf[..n], 10).is_some()
    }

    fn send_eth_burst(&self, bus: &mut impl RadioBus, frames: &mut Vec<Vec<u8>>, priority: u8) {
        for f in frames.drain(..) {
            self.send_eth_frame(bus, &f, priority);
        }
    }

    pub fn start_scan(&mut self, now_ms: u64) -> Result<(), &'static str> {
        if self.conn_job.is_some() {
            return Err("cannot rescan while connecting");
        }
        if self.scan_job.is_some() {
            return Ok(());
        }
        self.scan_job = Some(ScanJob {
            batches: vec![vec![1, 2, 3, 4], vec![5, 6, 7, 8], vec![9, 10, 11]],
            idx: 0,
            found: Vec::new(),
        });
        self.detail_note = format!("Scanning Wi-Fi (started {} ms)", now_ms);
        Ok(())
    }

    /// Begin connecting to `aps[index]` with an optional SSID override (for hidden networks)
    /// and passphrase. Passphrase is only borrowed during PMK derivation.
    pub fn connect(
        &mut self,
        index: usize,
        ssid_override: &str,
        passphrase: &str,
        now_ms: u64,
        seed: u64,
    ) -> Result<(), &'static str> {
        let Some(orig) = self.aps.get(index).cloned() else {
            return Err("network index out of range");
        };
        let mut ap = orig;
        if !ssid_override.trim().is_empty() && (ap.ssid_raw.is_empty() || ssid_override.as_bytes() != ap.ssid_raw.as_slice()) {
            let b = ssid_override.as_bytes();
            if b.len() > 32 {
                return Err("SSID must be 1..32 bytes");
            }
            ap.ssid_raw = b.to_vec();
            ap.ssid = String::from(ssid_override.trim());
        }
        let mode = wifi::security_mode(&ap);
        if mode == WifiSecurityMode::Unsupported {
            return Err("unsupported Wi-Fi security (WPA2-CCMP-PSK or Open supported)");
        }

        let mut wpa = None;
        if mode == WifiSecurityMode::Wpa2Psk {
            if passphrase.len() < 8 || passphrase.len() > 63 {
                return Err("WPA2 password must be 8..63 characters");
            }
            let ssid_bytes: &[u8] = if !ap.ssid_raw.is_empty() {
                &ap.ssid_raw
            } else {
                ap.ssid.as_bytes()
            };
            wpa = Some(Wpa2Supplicant::new(
                passphrase.as_bytes(),
                ssid_bytes,
                self.mac,
                ap.bssid,
                &wifi::wpa2_rsn_ie_full(),
                now_ms,
                seed,
            )?);
        }

        // Cancel any in-flight scan first (remaining batches stop cleanly).
        self.scan_job = None;
        self.fetch_job = None;
        self.fetch_note.clear();
        self.conn_job = Some(ConnJob {
            ap,
            wpa,
            step: ConnStep::Start,
            keys: None,
            keys_due_ms: 0,
            started_ms: now_ms,
        });
        self.detail_note = String::from("Starting Wi-Fi connection");
        self.eapol_log_budget = 6;
        self.data_log_budget = 4;
        self.data_err_budget = 3;
        self.m1_first_ms = None;
        self.m2_usb_ms = None;
        Ok(())
    }

    pub fn disconnect(&mut self, bus: &mut impl RadioBus, now_ms: u64) {
        self.conn_job = None;
        self.scan_job = None;
        self.fetch_job = None;
        self.l2_up = false;
        self.authorized = false;
        self.gateway_ping_ms = None;
        self.ping_note.clear();
        self.gateway_ping_auto_tried = false;
        self.net = NetworkStack::new(self.mac, now_ms as u32 ^ 0x1234_5678);
        let bssid = self.link_bssid;
        self.link_bssid = [0; 6];
        if let Some(p) = self.pending.take() {
            let _ = p;
        }
        // Queue best-effort deauth when pipe free; executed immediately here via bulk write.
        let seq = self.next_seq();
        let mut buf = [0u8; 64];
        if let Some(n) = wifi::build_deauth_command(&mut buf, seq, &bssid, 3) {
            let _ = wifi::send_bulk(bus, self.cmd_out, &buf[..n], 512, 20);
        }
        self.detail_note = String::from("Disconnected");
        push_log(&mut self.log_lines, String::from("Disconnected by user"));
    }

    pub fn ping_gateway(&mut self, now_ms: u64, bus: &mut impl RadioBus) -> Result<(), &'static str> {
        if !self.net.lease_bound() {
            return Err("no IP lease yet");
        }
        let gw = self.net.gateway;
        let mut tx = Vec::new();
        if !self.net.start_ping(gw, now_ms, &mut tx) {
            return Err("failed to start ping");
        }
        self.send_eth_burst(bus, &mut tx, 0);
        self.ping_note = format!("Pinging gateway {}...", ipv4_str(gw));
        Ok(())
    }

    pub fn start_fetch(&mut self, url_text: &str, now_ms: u64, bus: &mut impl RadioBus) -> Result<(), &'static str> {
        if !self.net.lease_bound() {
            return Err("connect to Wi-Fi and get an IP first");
        }
        let url = http::parse_http_url(url_text)?;
        self.fetch_job = None;
        let mut tx = Vec::new();
        let stage = if let Some(ip) = url.ip_literal {
            let Some(id) = self.net.tcp_connect(ip, url.port, now_ms, &mut tx) else {
                return Err("could not allocate TCP connection");
            };
            let req = http::build_http_get(&url);
            self.net.tcp_send(id, &req, now_ms, &mut tx);
            FetchStage::Running {
                id,
                resp: HttpResponse::new(256 * 1024),
            }
        } else {
            let token = self.net.dns_query(&url.host, now_ms, &mut tx);
            self.fetch_job = Some(FetchJob {
                url: url.clone(),
                stage: FetchStage::ResolvingDns,
                dns_token: token,
                    deadline_ms: now_ms + 20_000,
                });
            self.send_eth_burst(bus, &mut tx, 0);
            self.fetch_note = format!("Resolving {}...", url.host);
            return Ok(());
        };
        self.fetch_job = Some(FetchJob {
            url,
            stage,
            dns_token: 0,
            deadline_ms: now_ms + 20_000,
        });
        self.send_eth_burst(bus, &mut tx, 0);
        self.fetch_note = String::from("Connecting to HTTP server...");
        Ok(())
    }

    pub fn take_fetched_oui(&mut self) -> Option<(String, String)> {
        self.last_fetch.take()
    }

    pub fn networks(&self) -> &[AccessPoint] {
        &self.aps
    }

    pub fn status(&self) -> WifiNetStatus {
        let ip_bound = self.net.lease_bound();
        let phase = if self.conn_job.is_some() {
            String::from(match self.conn_job.as_ref().map(|c| c.step) {
                Some(ConnStep::Start | ConnStep::WaitOldDeauth | ConnStep::EnsureMac | ConnStep::SubmitAssoc | ConnStep::WaitAssoc) => "Associating",
                Some(ConnStep::Handshake) => "WPA2 handshake",
                Some(ConnStep::InstallingPtk | ConnStep::InstallingGtk) => "Installing keys",
                None => "Connecting",
            })
        } else if self.scan_job.is_some() {
            String::from("Scanning")
        } else if self.l2_up && ip_bound {
            String::from("Connected")
        } else if self.l2_up && self.authorized {
            String::from("Getting IP (DHCP)")
        } else if self.l2_up {
            String::from("Link up")
        } else {
            String::from("Idle")
        };
        let detail = if self.l2_up && !self.ssid_display.is_empty() && phase != "Idle" && self.conn_job.is_none() {
            if ip_bound {
                format!("{} ({})", self.ssid_display, self.detail_note)
            } else {
                self.detail_note.clone()
            }
        } else {
            self.detail_note.clone()
        };
        WifiNetStatus {
            phase,
            detail,
            l2_connected: self.l2_up,
            authorized: self.authorized,
            ip_bound,
            ssid: self.ssid_display.clone(),
            ip_text: if self.net.ip != [0; 4] { ipv4_str(self.net.ip) } else { String::from("—") },
            mask_text: if self.net.netmask != [0; 4] { ipv4_str(self.net.netmask) } else { String::from("—") },
            gateway_text: if self.net.gateway != [0; 4] { ipv4_str(self.net.gateway) } else { String::from("—") },
            dns_text: if self.net.dns != [0; 4] { ipv4_str(self.net.dns) } else { String::from("—") },
            gateway_ping_ms: self.gateway_ping_ms,
            ping_note: self.ping_note.clone(),
            fetch_note: self.fetch_note.clone(),
            busy: self.conn_job.is_some() || self.scan_job.is_some(),
        }
    }

    fn reset_link(&mut self, now_ms: u64, reason: &str) {
        self.l2_up = false;
        self.authorized = false;
        self.gateway_ping_ms = None;
        self.gateway_ping_auto_tried = false;
        self.fetch_job = None;
        self.net = NetworkStack::new(self.mac, now_ms as u32 ^ 0x2468_ace0);
        self.detail_note = reason.into();
        push_log(&mut self.log_lines, format!("Wi-Fi link down: {reason}"));
    }

    fn drain_cmd_pipe(&mut self, bus: &mut impl RadioBus, now_ms: u64) {
        let mut rx = [0u8; 2048];
        for _ in 0..8 {
            let Some(n) = bus.bulk(self.cmd_in, &mut rx, 1) else { break };
            if n == 0 || n > rx.len() {
                break;
            }
            let pkt = &rx[..n];
            if let Some((cause, body)) = wifi::command_event_cause(pkt) {
                let reason = if body.len() >= 2 { u16::from_le_bytes([body[0], body[1]]) } else { 0 };
                // Event_Link_Lost { reason_code: u16, bssid: [u8; 6] } — body[2..8] carries BSSID.
                let bstate: &str = if body.len() < 8 {
                    "short"
                } else {
                    let b = &body[2..8];
                    if b.iter().all(|&x| x == 0) {
                        "zero"
                    } else if b.iter().all(|&x| x == 0xff) {
                        "bcast"
                    } else {
                        let expected = self.conn_job.as_ref().map(|c| c.ap.bssid).unwrap_or(self.link_bssid);
                        if b == expected { "match" } else { "other" }
                    }
                };
                match cause {
                    wifi::EVENT_LINK_SENSED => {
                        // Carrier sensed by firmware; auth handled separately for WPA2.
                        push_log(&mut self.log_lines, String::from("Radio event: LINK_SENSED"));
                    }
                    wifi::EVENT_LINK_LOST => {
                        // NXP mwifiex/MLAN skips Event_Link_Lost when embedded BSSID != attempted/current BSSID
                        // (including zero or wildcard BSSID). Acting on those aborts live WPA2 unnecessarily.
                        if bstate != "match" && bstate != "short" {
                            push_log(&mut self.log_lines, format!("Wi-Fi skipped link-lost (bssid {bstate}, r={reason})"));
                            continue;
                        }
                        if self.l2_up || self.conn_job.is_some() {
                            let timing = link_timing_note(now_ms, self.m1_first_ms, self.m2_usb_ms);
                            let rmsg = format!("AP disconnected during connect (event {cause}, reason {reason}, bssid {bstate}{timing})");
                            let msg = if self.conn_job.is_none() {
                                format!("AP disconnected (link event {cause}, reason {reason}, bssid {bstate}{timing})")
                            } else {
                                push_log(&mut self.log_lines, rmsg.clone());
                                rmsg
                            };
                            self.conn_job = None;
                            self.reset_link(now_ms, &msg);
                        }
                    }
                    wifi::EVENT_DEAUTHENTICATED | wifi::EVENT_DISASSOCIATED => {
                        if self.l2_up || self.conn_job.is_some() {
                            let timing = link_timing_note(now_ms, self.m1_first_ms, self.m2_usb_ms);
                            if self.conn_job.is_none() {
                                self.conn_job = None;
                                let rmsg = format!("AP disconnected (link event {cause}, reason {reason}{timing})");
                                self.reset_link(now_ms, &rmsg);
                            } else {
                                let rmsg = format!("AP disconnected during connect (event {cause}, reason {reason}{timing})");
                                push_log(&mut self.log_lines, rmsg.clone());
                                self.conn_job = None;
                                self.reset_link(now_ms, &rmsg);
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            // Command response.
            if pkt.len() >= 12 && pkt[0] == 0xce && pkt[1] == 0xfa && pkt[2] == 0x0d && pkt[3] == 0xf0 {
                let code = u16::from_le_bytes([pkt[4], pkt[5]]) & TYPE_CMD_MASK;
                if let Some(p) = &self.pending {
                    if p.cmd_code == code {
                        let taken = self.pending.take().unwrap();
                        let data = pkt.to_vec();
                        self.handle_cmd_reply(taken.kind, Some(data), now_ms, bus);
                    }
                }
            }
        }

        // Expire pending command deadlines without blocking.
        if let Some(p) = self.pending.as_ref() {
            if now_ms.saturating_sub(p.sent_ms) >= p.timeout_ms {
                let taken = self.pending.take().unwrap();
                self.handle_cmd_reply(taken.kind, None, now_ms, bus);
            }
        }
    }

    fn handle_cmd_reply(&mut self, kind: PendingKind, resp: Option<Vec<u8>>, now_ms: u64, bus: &mut impl RadioBus) {
        match kind {
            PendingKind::ScanBatch => {
                if let Some(job) = self.scan_job.as_mut() {
                    if let Some(r) = resp.as_ref() {
                        if wifi::cmd_result(r) == 0 {
                            wifi::parse_scan_response(r, &mut job.found);
                        } else {
                            push_log(
                                &mut self.log_lines,
                                format!("scan batch status {:#x}", wifi::cmd_result(r)),
                            );
                        }
                    } else {
                        push_log(&mut self.log_lines, String::from("scan batch timed out"));
                    }
                    job.idx += 1;
                    if job.idx >= job.batches.len() {
                        let mut job_done = self.scan_job.take().unwrap();
                        job_done.found.sort_by(|a, b| b.rssi_dbm.cmp(&a.rssi_dbm));
                        self.aps = job_done.found;
                        self.detail_note = format!("Scan found {} networks", self.aps.len());
                        push_log(&mut self.log_lines, self.detail_note.clone());
                    }
                }
            }
            PendingKind::DeauthOld => {
                if let Some(cj) = self.conn_job.as_mut() {
                    cj.step = ConnStep::EnsureMac;
                }
            }
            PendingKind::MacCtl => {
                match resp.as_ref() {
                    Some(r) if wifi::cmd_result(r) == 0 => {
                        push_log(&mut self.log_lines, String::from("Wi-Fi MAC RX/TX enabled"));
                    }
                    other => {
                        let st = other.as_ref().map(|b| wifi::cmd_result(b)).unwrap_or(0xffff);
                        push_log(&mut self.log_lines, format!("Wi-Fi MAC control status {st:#x}, continuing"));
                    }
                }
                if let Some(cj) = self.conn_job.as_mut() {
                    if matches!(cj.step, ConnStep::EnsureMac) {
                        cj.step = ConnStep::SubmitAssoc;
                    }
                }
            }
            PendingKind::Assoc => {
                match resp.as_ref() {
                    Some(r) => {
                        if wifi::cmd_result(r) != 0 {
                            let err = wifi::cmd_result(r);
                            self.fail_connect(format!("ASSOCIATE command failed result={:#x}", err));
                            return;
                        }
                        if let Err((status, res)) = wifi::check_assoc_response(r) {
                            self.fail_connect(format!("association rejected status={status} result={res:#x}"));
                            return;
                        }
                    }
                    None => {
                        self.fail_connect("association command timed out");
                        return;
                    }
                }
                let Some(cj) = self.conn_job.as_mut() else { return };
                self.link_bssid = cj.ap.bssid;
                self.l2_up = true;
                self.ssid_display = if cj.ap.ssid.is_empty() {
                    String::from("<ssid>")
                } else {
                    cj.ap.ssid.clone()
                };
                if cj.wpa.is_some() {
                    if matches!(cj.step, ConnStep::Start | ConnStep::SubmitAssoc | ConnStep::WaitAssoc | ConnStep::WaitOldDeauth | ConnStep::EnsureMac) {
                        cj.step = ConnStep::Handshake;
                    }
                    self.detail_note = String::from("Associated; running WPA2 handshake");
                    push_log(&mut self.log_lines, String::from("Wi-Fi associated, starting WPA2"));
                } else {
                    self.authorized = true;
                    self.conn_job = None;
                    self.detail_note = String::from("Connected (open network); requesting DHCP");
                    push_log(&mut self.log_lines, String::from("Wi-Fi connected (open), starting DHCP"));
                    let mut tx = Vec::new();
                    self.net.dhcp_start(now_ms, &mut tx);
                    self.send_eth_burst(bus, &mut tx, 0);
                }
            }
            PendingKind::KeyPtk => {
                let ok = resp.as_ref().map(|r| wifi::cmd_result(r) == 0).unwrap_or(false);
                if !ok {
                    self.fail_connect("firmware rejected pairwise key install");
                    return;
                }
                push_log(&mut self.log_lines, String::from("WPA2 PTK installed"));
                let Some(cj) = self.conn_job.as_mut() else { return };
                let keys = cj.keys.unwrap();
                cj.step = ConnStep::InstallingGtk;
                let bssid = cj.ap.bssid;
                let seq = self.next_seq();
                let mut buf = [0u8; 128];
                let v2 = self.key_api_major == 2;
                let Some(n) = wifi::build_key_material(&mut buf, seq, v2, false, &bssid, keys.gtk_idx, &keys.gtk[..keys.gtk_len as usize]) else {
                    self.fail_connect("failed to build GTK key command");
                    return;
                };
                if !self.submit_cmd(bus, wifi::CMD_KEY_MATERIAL, PendingKind::KeyGtk, &buf[..n], 2000, now_ms) {
                    self.fail_connect("GTK key command write failed");
                }
            }
            PendingKind::KeyGtk => {
                let ok = resp.as_ref().map(|r| wifi::cmd_result(r) == 0).unwrap_or(false);
                if !ok {
                    self.fail_connect("firmware rejected group key install");
                    return;
                }
                self.authorized = true;
                if let Some(keys) = self.conn_job.as_ref().and_then(|c| c.keys.as_ref()) {
                    // Wipe sensitive TK copy once keys are in hardware.
                    let mut k = *keys;
                    k.tk.fill(0);
                    k.gtk.fill(0);
                    if let Some(cj) = self.conn_job.as_mut() {
                        cj.keys = Some(k);
                    }
                }
                self.conn_job = None;
                self.detail_note = String::from("WPA2 authenticated; requesting DHCP");
                push_log(&mut self.log_lines, String::from("WPA2 keys installed, starting DHCP"));
                let mut tx = Vec::new();
                self.net.dhcp_start(now_ms, &mut tx);
                self.send_eth_burst(bus, &mut tx, 0);
            }
        }
    }

    fn fail_connect(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        push_log(&mut self.log_lines, format!("Wi-Fi connect failed: {msg}"));
        self.detail_note = msg;
        self.conn_job = None;
        self.pending = None;
        self.reset_link_keep_note();
    }

    fn reset_link_keep_note(&mut self) {
        let note = self.detail_note.clone();
        self.l2_up = false;
        self.authorized = false;
        self.fetch_job = None;
        self.net = NetworkStack::new(self.mac, note.len() as u32 ^ 0x77);
        self.detail_note = note;
    }

    fn drain_data_pipe(&mut self, bus: &mut impl RadioBus, now_ms: u64) {
        let mut rx = [0u8; 2048];
        let mut eth = Vec::with_capacity(1600);
        for _ in 0..8 {
            let Some(n) = bus.bulk(self.data_in, &mut rx, 1) else {
                // Distinguish pure NAK timeouts (token still ACTIVE 0x80, no error status) from real USB/qTD errors.
                let tok = bus.last_token();
                if tok & 0x7c != 0 && self.data_err_budget > 0 {
                    self.data_err_budget -= 1;
                    push_log(&mut self.log_lines, format!("Wi-Fi data RX err tok={tok:x} sts={:x}", bus.last_sts()));
                }
                break;
            };
            if n == 0 || n > rx.len() {
                break;
            }
            if !wifi::parse_data_rx(&rx[..n], &mut eth) {
                continue;
            }
            if eth.len() >= 14 && u16::from_be_bytes([eth[12], eth[13]]) == ETHER_EAPOL {
                if self.m1_first_ms.is_none() {
                    self.m1_first_ms = Some(now_ms);
                }
                let ki = if eth.len() >= 21 { u16::from_be_bytes([eth[19], eth[20]]) } else { 0 };
                if self.eapol_log_budget > 0 {
                    self.eapol_log_budget -= 1;
                    push_log(&mut self.log_lines, format!("Wi-Fi EAPOL RX {}B ki={ki:04x}", eth.len() - 14));
                }
                if let Some(cj) = self.conn_job.as_mut() {
                    if let Some(wpa) = cj.wpa.as_mut() {
                        let mut out_eapol = Vec::new();
                        let ev = wpa.on_eapol(&eth[14..], now_ms, &mut out_eapol);
                        let bssid = cj.ap.bssid;
                        let mut usb_ok = true;
                        let mut usb_payload_bytes = 0usize;
                        // Suppress late M4 retransmissions once PTK installation has begun (M4 must go unencrypted).
                        let allow_tx = !(matches!(ev, WpaEvent::Retransmitted)
                            && matches!(cj.step, ConnStep::InstallingPtk | ConnStep::InstallingGtk));
                        if allow_tx {
                            for pdu in out_eapol {
                                usb_payload_bytes += pdu.len();
                                let mut frame = Vec::with_capacity(14 + pdu.len());
                                frame.extend_from_slice(&bssid);
                                frame.extend_from_slice(&self.mac);
                                frame.extend_from_slice(&ETHER_EAPOL.to_be_bytes());
                                frame.extend_from_slice(&pdu);
                                // EAPOL priority 0 (proven bare-metal 88W8786U data path).
                                if !self.send_eth_frame(bus, &frame, 0) {
                                    usb_ok = false;
                                }
                            }
                        }
                        match ev {
                            WpaEvent::Complete(keys) => {
                                if !usb_ok {
                                    self.fail_connect("M4 USB write failed");
                                    return;
                                }
                                push_log(&mut self.log_lines, String::from("Wi-Fi WPA2 M4 USB ok, keys in 30ms"));
                                if let Some(cj2) = self.conn_job.as_mut() {
                                    cj2.keys = Some(keys);
                                    // Let M4 finish air transmission unencrypted before firmware installs PTK.
                                    cj2.keys_due_ms = now_ms + 30;
                                    cj2.step = ConnStep::InstallingPtk;
                                }
                            }
                            WpaEvent::Failed(e) => {
                                self.fail_connect(e);
                            }
                            WpaEvent::M2Sent => {
                                self.m2_usb_ms = Some(now_ms);
                                if usb_ok {
                                    push_log(&mut self.log_lines, format!("Wi-Fi WPA2 M2 USB ok ({usb_payload_bytes}B EAPOL)"));
                                } else {
                                    push_log(&mut self.log_lines, format!("Wi-Fi M2 USB FAIL tok={:x} sts={:x}", bus.last_token(), bus.last_sts()));
                                }
                            }
                            WpaEvent::Retransmitted => {
                                if usb_ok {
                                    push_log(&mut self.log_lines, String::from("Wi-Fi WPA2 handshake frame re-sent"));
                                } else {
                                    push_log(&mut self.log_lines, format!("Wi-Fi handshake re-send USB FAIL tok={:x}", bus.last_token()));
                                }
                            }
                            WpaEvent::Ignored => {}
                        }
                    }
                }
            } else if self.l2_up {
                if self.data_log_budget > 0 {
                    self.data_log_budget -= 1;
                    push_log(&mut self.log_lines, format!("Wi-Fi data RX {} bytes", eth.len()));
                }
                let mut tx = Vec::new();
                self.net.on_ethernet(&eth, now_ms, &mut tx);
                self.send_eth_burst(bus, &mut tx, 0);
            }
        }
    }

    fn install_ptk_now(&mut self, bus: &mut impl RadioBus, now_ms: u64) {
        if self.pending.is_some() {
            return;
        }
        let Some((tk, bssid)) = self.conn_job.as_ref().and_then(|cj| cj.keys.map(|k| (k.tk, cj.ap.bssid))) else {
            return;
        };
        let seq = self.next_seq();
        let v2 = self.key_api_major == 2;
        let mut buf = [0u8; 128];
        let Some(n) = wifi::build_key_material(&mut buf, seq, v2, true, &bssid, 0, &tk) else {
            self.fail_connect("failed to build PTK command");
            return;
        };
        if !self.submit_cmd(bus, wifi::CMD_KEY_MATERIAL, PendingKind::KeyPtk, &buf[..n], 2000, now_ms) {
            self.fail_connect("PTK command write failed");
        }
    }

    fn step_jobs(&mut self, bus: &mut impl RadioBus, now_ms: u64) {
        // Scan batch submission (one firmware command at a time).
        if self.scan_job.is_some() && self.pending.is_none() && self.conn_job.is_none() {
            let mut submit = None;
            if let Some(job) = self.scan_job.as_ref() {
                if job.idx < job.batches.len() {
                    submit = Some(job.batches[job.idx].clone());
                }
            }
            if let Some(channels) = submit {
                let seq = self.next_seq();
                let mut buf = [0u8; 256];
                if let Some(n) = wifi::build_scan_command(&mut buf, seq, &channels) {
                    self.submit_cmd(bus, 0x0006, PendingKind::ScanBatch, &buf[..n], 3500, now_ms);
                }
            }
        }

        // Connection state machine steps (at most one command in flight).
        if let Some(step_now) = self.conn_job.as_ref().map(|cj| cj.step) {
            match step_now {
                ConnStep::Start => {
                    if self.pending.is_none() {
                        if self.l2_up {
                            let seq = self.next_seq();
                            let bssid = self.conn_job.as_ref().map(|c| c.ap.bssid).unwrap_or([0xff; 6]);
                            let mut buf = [0u8; 64];
                            let mut next_step = ConnStep::EnsureMac;
                            if let Some(n) = wifi::build_deauth_command(&mut buf, seq, &bssid, 3) {
                                if self.submit_cmd(bus, wifi::CMD_80211_DEAUTHENTICATE, PendingKind::DeauthOld, &buf[..n], 600, now_ms) {
                                    next_step = ConnStep::WaitOldDeauth;
                                }
                            }
                            if let Some(cj) = self.conn_job.as_mut() {
                                cj.step = next_step;
                            }
                        } else if let Some(cj) = self.conn_job.as_mut() {
                            cj.step = ConnStep::EnsureMac;
                        }
                    }
                }
                ConnStep::EnsureMac if self.pending.is_none() => {
                    let seq = self.next_seq();
                    let mut buf = [0u8; 64];
                    if let Some(n) = wifi::build_mac_control(&mut buf, seq, wifi::DEFAULT_MAC_FILTER) {
                        self.submit_cmd(bus, wifi::CMD_MAC_CONTROL, PendingKind::MacCtl, &buf[..n], 1500, now_ms);
                    }
                }
                ConnStep::SubmitAssoc if self.pending.is_none() => {
                    let ap = self.conn_job.as_ref().map(|c| c.ap.clone());
                    if let Some(ap) = ap {
                        let seq = self.next_seq();
                        let mut buf = [0u8; 384];
                        if let Some(n) = wifi::build_assoc_command(&mut buf, seq, &ap) {
                            if self.submit_cmd(bus, wifi::CMD_80211_ASSOCIATE, PendingKind::Assoc, &buf[..n], 4500, now_ms) {
                                if let Some(cj) = self.conn_job.as_mut() {
                                    cj.step = ConnStep::WaitAssoc;
                                }
                            } else {
                                self.fail_connect("association write failed");
                            }
                        } else {
                            self.fail_connect("unsupported network for association");
                        }
                    }
                }
                _ => {}
            }
        }

        // WPA2 timers & retransmission.
        let mut eapol_out = Vec::new();
        let mut tick_ev = None;
        if let Some(cj) = self.conn_job.as_mut() {
            if cj.step == ConnStep::Handshake {
                if let Some(wpa) = cj.wpa.as_mut() {
                    tick_ev = wpa.tick(now_ms, &mut eapol_out);
                }
            }
        }
        if !eapol_out.is_empty() {
            let bssid = self.link_bssid;
            for pdu in eapol_out {
                let mut frame = Vec::with_capacity(14 + pdu.len());
                frame.extend_from_slice(&bssid);
                frame.extend_from_slice(&self.mac);
                frame.extend_from_slice(&ETHER_EAPOL.to_be_bytes());
                frame.extend_from_slice(&pdu);
                self.send_eth_frame(bus, &frame, 7);
            }
        }
        if let Some(ev) = tick_ev {
            match ev {
                WpaEvent::Failed(e) => self.fail_connect(e),
                WpaEvent::M2Sent => push_log(&mut self.log_lines, String::from("Wi-Fi WPA2 M2 retry (waiting for M3)")),
                _ => {}
            }
        }

        // Submit PTK 30 ms after M4 was handed to USB (non-blocking timer; USB pipes keep pumping).
        if let Some(cj) = self.conn_job.as_ref() {
            if cj.step == ConnStep::InstallingPtk && self.pending.is_none() && now_ms >= cj.keys_due_ms {
                self.install_ptk_now(bus, now_ms);
            }
        }

        // Overall connect deadline.
        if self.conn_job.as_ref().map(|c| now_ms.saturating_sub(c.started_ms) > 45_000).unwrap_or(false) {
            self.fail_connect("Wi-Fi connect timed out");
        }

        // HTTP fetch job progression.
        self.step_fetch(bus, now_ms);
    }

    fn step_fetch(&mut self, bus: &mut impl RadioBus, now_ms: u64) {
        if self.fetch_job.is_none() {
            return;
        }
        if now_ms > self.fetch_job.as_ref().unwrap().deadline_ms {
            let mut tx = Vec::new();
            if let FetchStage::Running { id, .. } = self.fetch_job.as_ref().unwrap().stage {
                self.net.tcp_close(id, now_ms, &mut tx);
            }
            self.send_eth_burst(bus, &mut tx, 0);
            self.fetch_note = String::from("HTTP fetch timed out");
            self.fetch_job = None;
            return;
        }

        let mut tx = Vec::new();
        let mut complete_job = false;

        if let Some(job) = self.fetch_job.as_mut() {
            if let FetchStage::Running { id, resp } = &mut job.stage {
                let extra = self.net.tcp_read(*id);
                if !extra.is_empty() {
                    resp.feed(&extra);
                }
                if resp.is_complete() || resp.error().is_some() {
                    self.net.tcp_close(*id, now_ms, &mut tx);
                    complete_job = true;
                }
            }
        }

        self.send_eth_burst(bus, &mut tx, 0);

        if complete_job {
            let job = self.fetch_job.take().unwrap();
            if let FetchStage::Running { resp, .. } = job.stage {
                if resp.is_ok() {
                    let body = resp.into_body();
                    match String::from_utf8(body) {
                        Ok(text) if !text.trim().is_empty() => {
                            self.fetch_note = format!("Loaded {} bytes of OpenUI over Wi-Fi", text.len());
                            push_log(&mut self.log_lines, format!("HTTP OpenUI fetch OK ({} bytes)", text.len()));
                            self.last_fetch = Some((format!("Wi-Fi OpenUI ({})", job.url.host_header), text));
                        }
                        _ => {
                            self.fetch_note = String::from("Server reply was not non-empty UTF-8 OpenUI text");
                        }
                    }
                } else {
                    self.fetch_note = if let Some(e) = resp.error() {
                        format!("HTTP error: {e}")
                    } else {
                        format!("HTTP status {} (expected 200)", resp.status())
                    };
                }
            }
        }
    }

    fn on_net_events(&mut self, evs: Vec<NetEvent>, now_ms: u64, bus: &mut impl RadioBus) {
        for ev in evs {
            match ev {
                NetEvent::DhcpBound => {
                    let gw = self.net.gateway;
                    self.detail_note = format!(
                        "IP {} gw {}",
                        ipv4_str(self.net.ip),
                        ipv4_str(gw)
                    );
                    push_log(
                        &mut self.log_lines,
                        format!("DHCP bound IP {} mask {} gw {} dns {}", ipv4_str(self.net.ip), ipv4_str(self.net.netmask), ipv4_str(gw), ipv4_str(self.net.dns)),
                    );
                    if !self.gateway_ping_auto_tried {
                        self.gateway_ping_auto_tried = true;
                        let mut tx = Vec::new();
                        self.net.start_ping(gw, now_ms, &mut tx);
                        self.send_eth_burst(bus, &mut tx, 0);
                        self.ping_note = format!("Auto-pinging gateway {}...", ipv4_str(gw));
                    }
                }
                NetEvent::DhcpFailed(e) => {
                    self.detail_note = format!("DHCP failed: {e}");
                    push_log(&mut self.log_lines, format!("DHCP failed: {e}"));
                }
                NetEvent::PingReply { from, rtt_ms } => {
                    self.ping_note = format!("Ping {} replied in {} ms", ipv4_str(from), rtt_ms);
                    if from == self.net.gateway {
                        self.gateway_ping_ms = Some(rtt_ms);
                    }
                    push_log(&mut self.log_lines, self.ping_note.clone());
                }
                NetEvent::PingFailed => {
                    self.ping_note = String::from("Ping timed out (no reply within 3 s)");
                    push_log(&mut self.log_lines, self.ping_note.clone());
                }
                NetEvent::DnsResolved { token, result } => {
                    let mut start_tcp = false;
                    let mut resolved_ip = [0u8; 4];
                    if let Some(job) = self.fetch_job.as_mut() {
                        if matches!(job.stage, FetchStage::ResolvingDns) && job.dns_token == token {
                            match result {
                                Ok(ip) => {
                                    start_tcp = true;
                                    resolved_ip = ip;
                                }
                                Err(e) => {
                                    self.fetch_note = format!("DNS failed: {e}");
                                    self.fetch_job = None;
                                }
                            }
                        }
                    }
                    if start_tcp {
                        let mut tx = Vec::new();
                        let url: HttpUrl = self.fetch_job.as_ref().unwrap().url.clone();
                        if let Some(id) = self.net.tcp_connect(resolved_ip, url.port, now_ms, &mut tx) {
                            let req = http::build_http_get(&url);
                            self.net.tcp_send(id, &req, now_ms, &mut tx);
                            if let Some(job) = self.fetch_job.as_mut() {
                                job.stage = FetchStage::Running {
                                    id,
                                    resp: HttpResponse::new(256 * 1024),
                                };
                            }
                            self.fetch_note = String::from("DNS resolved; connecting over TCP...");
                        } else {
                            self.fetch_note = String::from("TCP socket allocation failed");
                            self.fetch_job = None;
                        }
                        self.send_eth_burst(bus, &mut tx, 0);
                    }
                }
                NetEvent::TcpConnected(id) => {
                    if let Some(job) = self.fetch_job.as_ref() {
                        if matches!(job.stage, FetchStage::Running { id: jid, .. } if jid == id) {
                            self.fetch_note = String::from("TCP connected; receiving HTTP...");
                        }
                    }
                }
                NetEvent::TcpEof(id) => {
                    let mut tx = Vec::new();
                    let mut done_now = false;
                    if let Some(job) = self.fetch_job.as_mut() {
                        if let FetchStage::Running { id: jid, resp } = &mut job.stage {
                            if *jid == id {
                                resp.finish_eof();
                                done_now = resp.is_complete() || resp.error().is_some();
                            }
                        }
                    }
                    self.net.tcp_close(id, now_ms, &mut tx);
                    self.send_eth_burst(bus, &mut tx, 0);
                    if done_now {
                        self.finish_fetch_immediately();
                    }
                }
                NetEvent::TcpClosed(id) => {
                    let mut done_now = false;
                    if let Some(job) = self.fetch_job.as_mut() {
                        if let FetchStage::Running { id: jid, resp } = &mut job.stage {
                            if *jid == id {
                                resp.finish_eof();
                                done_now = true;
                            }
                        }
                    }
                    if done_now {
                        self.finish_fetch_immediately();
                    }
                }
                NetEvent::TcpFailed(id, reason) => {
                    if let Some(job) = self.fetch_job.as_ref() {
                        if matches!(job.stage, FetchStage::Running { id: jid, .. } if jid == id) {
                            self.fetch_note = format!("TCP connection failed: {reason}");
                            self.fetch_job = None;
                        }
                    }
                }
            }
        }
    }

    fn finish_fetch_immediately(&mut self) {
        let Some(job) = self.fetch_job.take() else { return };
        if let FetchStage::Running { resp, .. } = job.stage {
            if resp.is_ok() {
                if let Ok(text) = String::from_utf8(resp.into_body()) {
                    self.fetch_note = format!("Loaded {} bytes of OpenUI", text.len());
                    self.last_fetch = Some((format!("Wi-Fi OpenUI ({})", job.url.host_header), text));
                }
            }
        }
    }

    /// Main non-blocking tick. Call once per desktop loop (~4-16 ms).
    pub fn poll(&mut self, bus: &mut impl RadioBus, now_ms: u64) {
        // When active transfers/jobs are running poll USB pipes every frame; when
        // completely idle poll less often so desktop cursor/input never waits on NAKs.
        let active_work = self.pending.is_some()
            || self.conn_job.is_some()
            || self.scan_job.is_some()
            || self.fetch_job.is_some()
            || self.ping_note.starts_with("Pinging")
            || self.ping_note.starts_with("Auto-pinging")
            || self.net.has_outstanding_net_work();
        if active_work || now_ms.saturating_sub(self.last_pipe_poll_ms) >= 15 || self.last_pipe_poll_ms == 0 {
            self.last_pipe_poll_ms = now_ms;
            self.drain_cmd_pipe(bus, now_ms);
            self.drain_data_pipe(bus, now_ms);
        }
        self.step_jobs(bus, now_ms);
        let mut tx = Vec::new();
        self.net.tick(now_ms, &mut tx);
        self.send_eth_burst(bus, &mut tx, 0);
        let evs = self.net.drain_events();
        if !evs.is_empty() {
            self.on_net_events(evs, now_ms, bus);
        }
        // One more network flush in case DHCP/pings were triggered by events.
        let mut tx2 = Vec::new();
        self.net.tick(now_ms, &mut tx2);
        self.send_eth_burst(bus, &mut tx2, 0);
        // If HTTP Content-Length/chunked completed during data arrival, finish promptly.
        if let Some(job) = self.fetch_job.as_ref() {
            if let FetchStage::Running { resp, .. } = &job.stage {
                if resp.is_complete() {
                    self.finish_fetch_immediately();
                }
            }
        }
    }
}
