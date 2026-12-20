"""Guest pairing with disposable credentials only. --live uses the deployed relay."""
import base64
import json
import os
import re
import runpy
import secrets
import shutil
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import zlib
from email.utils import formatdate
from hashlib import sha256
from pathlib import Path

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric.x25519 import (
    X25519PrivateKey,
    X25519PublicKey,
)
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

live = "--live" in sys.argv
desktop_usb = "--desktop-usb" in sys.argv
panel = "--desktop-panel" in sys.argv
desktop_wifi = "--desktop-wifi" in sys.argv or desktop_usb or panel
wat = "--wat" in sys.argv
provider_keys = "--provider-keys" in sys.argv or wat
# Optional regression for an idle first read longer than the normal 60 s stream wait.
first_chunk_delay = 65 if "--slow-first-chunk" in sys.argv else 0
if first_chunk_delay and not provider_keys:
    raise SystemExit("--slow-first-chunk requires --provider-keys")
if provider_keys and (live or desktop_wifi):
    raise SystemExit("Provider fixture requires local TLS and the standard ISO")
if panel and desktop_usb:
    raise SystemExit("Choose one desktop fixture at a time")
if desktop_usb:
    builder = runpy.run_path("scripts/make-lab-usb.py")
    offset = builder["HOME_START"] * 512
if live and desktop_wifi:
    raise SystemExit("The desktop Wi-Fi fixture is offline only")
boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
secret = secrets.token_hex(24).encode()
fingerprint = sha256(secret).hexdigest()[:8]
alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def code_for(pub):
    n = int.from_bytes(sha256(pub).digest()[:5], "big")
    return "".join(alphabet[(n >> shift) & 31] for shift in range(35, -1, -5))


def phone(code, encoded):
    pub = base64.urlsafe_b64decode(encoded + "=")
    assert code_for(pub) == code
    eph = X25519PrivateKey.generate()
    shared = eph.exchange(X25519PublicKey.from_public_bytes(pub))
    key = HKDF(algorithm=hashes.SHA256(), length=32, salt=sha256(code.encode()).digest(),
               info=b"kui-openui-key-v1").derive(shared)
    iv = os.urandom(12)
    ct = AESGCM(key).encrypt(iv, secret, code.encode())
    return {"eph": encode(eph.public_key().public_bytes_raw()), "nonce": encode(iv), "ct": encode(ct)}


def relay(action, status, **params):
    url = "https://kernelui.pages.dev/api/pair/" + action
    context = ssl.create_default_context()
    context.maximum_version = ssl.TLSVersion.TLSv1_2
    body = json.dumps(params).encode() if params else None
    req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json", "User-Agent": "kui-gateway-check/1"})
    try:
        response = urllib.request.urlopen(req, context=context, timeout=15)
    except urllib.error.HTTPError as e:
        response = e
    with response:
        assert response.status == status, (action.split("?")[0], response.status)
        return json.load(response) if status == 200 else None


def live_vector():
    # The website's RFC 7748 test message, never a Gateway credential.
    pub = "hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo"
    code = "6069S5G3"
    exp = int(time.time()) + 120
    blob = {"eph": "3p7bfXt9wbTTW2HC7OQ1Nz-DQ8hbeGdNrfx-FG-IK08",
            "nonce": "AAECAwQFBgcICQoL", "ct": "GTvDGDaa6UKLHF2lgIgCJ3vGtBzcK5dDG04P6nqPj9WnxQ"}
    relay("publish", 400, code=code, pub=pub, exp=exp+700)
    relay("publish", 400, code="00000000", pub=pub, exp=exp)
    session = {"code": code, "pub": pub, "exp": exp}
    token = relay("publish", 200, **session)["token"]
    owner = {"code": code, "token": token}
    try:
        relay("publish", 409, **session)
        relay("fetch", 404, code=code, token=encode(os.urandom(32)))
        relay("fetch", 204, **owner)
        relay("seal", 400, code=code, **dict(blob, nonce="a"))
        relay("seal", 204, code=code, **blob)
        relay("seal", 409, code=code, **blob)
        assert relay("fetch", 200, **owner) == blob
        relay("fetch", 404, **owner)
    except Exception:  # noqa: BLE001 # release the pairing code on any failure, then re-raise
        try:
            relay("cancel", 204, **owner)
        finally:
            raise
    print("Relay vector, expiry bound, code mismatch, duplicates, wrong token, waiting, nonce and replay passed")


def type_line(text):
    codes = {" ": "spc", "/": "slash", ".": "dot", "-": "minus", '"': "shift+apostrophe"}
    keys(*(codes.get(c, c) for c in text), "ret")


def wait_for(pattern, label, timeout=45):
    until = time.monotonic()+timeout
    while time.monotonic() < until:
        text = "\n".join(rows(snap(label)))
        if secret.decode() in text:
            raise AssertionError("unexpected credential on screen")
        match = re.search(pattern, text)
        if match:
            return match
        if "Pair failed" in text or "unavailable" in text:
            break
        time.sleep(.5)
    raise AssertionError(label + " did not reach expected state")


def setup_menu():
    keys("meta_l", *(["down"] * 7), "ret")
    time.sleep(.6)


def advance_utc_during_pairing():
    # Start > Apps > System > Clock. A local RTC at UTC-01:00 moves
    # guest UTC forward an hour, well beyond the five-minute expiry.
    # From the first app, wrap past Back and OpenUI 3D to System.
    keys("meta_l", "down", "ret", "up", "up", "up", "ret")
    keys("tab", "left", "tab", "ret", "tab", "tab", "tab", "tab", "ret")
    read_clock = runpy.run_path("scripts/check-clock.py")["clock_rows"]
    # The settings commit can span several frames on a USB home.
    for _ in range(5):
        raw, desktop, utc = read_clock(snap("pair-clock-step"))
        if raw == desktop != utc:
            break
    else:
        raise AssertionError("Failed to advance guest UTC while pairing")
    setup_menu()  # Return to the same pending session.


def guest_pair():
    if not live:
        setup_menu()
        # The fixture holds each fetch until its preceding state is on screen.
        # Sample the code and retry rows of the Compact dialog at 1280x720.
        for state in ("pending", "retry", "recovered"):
            assert polling.wait(35), "Missing fetch during " + state
            polling.clear()
            try:
                path = snap("setup-" + state)
                def row(y, width, path=path):
                    return subprocess.check_output([shutil.which("magick") or "convert", path,
                        "-crop", f"{width}x18+389+{y}", "-depth", "8", "gray:-"])
                # The tip of the software pointer reaches y=378 at x=640.
                code, diagnostic = row(294, 490), row(378, 220)
                if state == "pending":
                    original = code
                    assert min(original) < 100
                assert code == original, "Pairing code changed during " + state
                assert (min(diagnostic) < 100) == (state == "retry"), state
                if state == "retry":
                    advance_utc_during_pairing()
            finally:
                resume.set()
        print("Masked pairing display stayed visible through a failed fetch and recovery")
        assert sent.wait(35), "Start did not pair"
        time.sleep(1)
        snap("setup-paired")
        if desktop_wifi:
            # First request on the original lease, before Terminal or reboot.
            keys("meta_l", "ret")
            time.sleep(.5)
            type_line("make a network meter")
            assert meter_partial.wait(20), "Missing mid-stream pause for network meter"
            # Wait for the desktop tick to render the partial statement before chunk 2 arrives.
            until = time.monotonic() + 5
            while time.monotonic() < until:
                if b"gateway: first statement [Intel 8260 bound]" in (temp/"first.log").read_bytes():
                    break
                time.sleep(.1)
            else:
                raise AssertionError("Missing partial first statement for network meter")
            snap("meter-partial")
            meter_resume.set()
            until = time.monotonic() + 20
            while time.monotonic() < until:
                if b"[WIDGET] Installed network-meter" in (temp/"first.log").read_bytes():
                    break
                time.sleep(.2)
            else:
                raise AssertionError("network-meter widget did not apply after streamed reply")
            snap("meter")
            keys("meta_l", "ret")
            time.sleep(.5)
            type_line("show me what is running")
            assert procs_partial.wait(20), "Missing mid-stream pause for Processes"
            snap("procs-partial")
            procs_resume.set()
            until = time.monotonic() + 20
            while time.monotonic() < until:
                log_bytes = (temp/"first.log").read_bytes()
                if log_bytes.count(b"gateway: client finished [Intel 8260 bound]") >= 3:
                    break
                time.sleep(.2)
            else:
                raise AssertionError("Processes streamed reply did not finish cleanly")
            snap("procs")
            trace = (temp/"first.log").read_bytes()
            assert b"partial response" not in trace and b"[AI ERR]" not in trace
            keys("meta_l", "ret")
            time.sleep(.5)
            type_line("fixture stop")
            time.sleep(.8)
            snap("stop")
            keys("meta_l", "ret")
            time.sleep(.5)
            type_line("fixture fault")
            time.sleep(.8)
            keys("f1")
            path = snap("stop-history")
            has_row = runpy.run_path("scripts/check-boot-console.py")["has_row"]
            for line in ("connected, POST sent", "HTTP 200", "first statement",
                         "closing", "wiping", "finish", "end",
                         "stopped at request: exit 42", "stopped at request: CPU fault 6"):
                assert has_row(path, "gateway: " + line + " [Intel 8260 bound]"), line
            assert has_row(path, "gateway: fault vec=6 rip=0x")
            trace = (temp/"first.log").read_bytes()
            assert b"gateway: paired [Intel 8260 bound]" in trace
            assert b"gateway: stopped at request: exit 42 [Intel 8260 bound]" in trace
            assert b"gateway: fault vec=6 rip=0x" in trace
            assert b"make a network meter" not in trace and fingerprint.encode() not in trace
            print("Paired Run streamed multi-chunk meter and Processes before reboot. F1 showed sub-stages and fault RIP.")
            keys("esc")
        keys("f3")
        time.sleep(.5)
        type_line("gateway status")
        wait_for("Gateway key "+fingerprint+r" \(persistent\)", "paired")
        return
    keys("f3")
    time.sleep(.5)
    type_line("gateway pair")
    m = wait_for(r"kernelui.pages.dev/pair  (\w{4})-(\w{4})", "pair")
    code = "".join(m.groups())
    pub = relay("lookup?code="+code, 200)["pub"]
    relay("seal", 204, code=code, **phone(code, pub))
    wait_for("Gateway key "+fingerprint, "paired")
    relay("lookup?code="+code, 404)
    print("Guest paired and authenticated the test fingerprint")


def guest_check():
    keys("f3")
    time.sleep(.5)
    type_line("gateway key")
    wait_for("\n"+fingerprint+"\n", "reboot")
    type_line("gateway status")
    wait_for("Gateway key "+fingerprint+r" \(persistent\)", "stored")
    print("Guest retrieved persistent fingerprint after reboot")
    if not live:
        test_ask()
        setup_menu()
        keys("tab", "ret")
        time.sleep(.6)
        keys("f3")
        time.sleep(.45)
    else:
        type_line("gateway forget")
        wait_for("Key forgotten", "forget")
    type_line("gateway status")
    wait_for("No key. Demo mode", "empty")


def openssl(*args):
    subprocess.run(["openssl", *args], cwd=temp, check=True, stderr=subprocess.PIPE)


def desktop_input(keys, log):
    # Exercise the real early keyboard path before the simulated lease.
    def wait(marker):
        for _ in range(300):
            if marker in log.read_bytes():
                return
            time.sleep(.1)
        raise AssertionError("Missing desktop stage: " + marker.decode())
    network, phrase = secrets.token_hex(5), secrets.token_hex(6)
    wait(b"F2 connects for this desktop session")
    keys("f2")
    wait(b"type the SSID")
    keys(*network, "ret")
    wait(b"type passphrase")
    keys(*phrase, "ret")
    wait(b"retype passphrase")
    keys(*phrase, "ret")
    wait(b"KUI_HELLO")
    if any(value.encode() in log.read_bytes() for value in (network, phrase)):
        raise AssertionError("Unexpected keyboard input in boot log")
    print("Desktop F2 and hidden confirmation passed")


def install_panel_fixture(kernel, radio):
    # Replace only the temporary kernel's radio boundary. Feed synthetic MPDUs
    # to the real survey. Mask even the synthetic names before any screen dump.
    path = kernel/"src/os/wifi.rs"
    source = path.read_text()
    start = source.index("fn label(")
    end = source.index("fn security(", start)
    path.write_text(source[:start] + """
fn label(_: &Row) -> Zeroizing<String> { Zeroizing::new("[name hidden]".into()) }
""" + source[end:])
    driver = kernel/"src/drivers/iwl8260"
    shutil.copyfile("scripts/fixture-8260-pci.rs", driver/"fixture.rs")
    with (driver/"mod.rs").open("a") as f:
        f.write("\nmod fixture;\n")
    path = driver/"desktop.rs"
    source = path.read_text().replace("fn execute(", "fn physical_execute(")
    path.write_text(source + """
fn execute(devices: &[PciDevice], operation: Operation, log: &mut super::Log) -> Result<()> {
    super::fixture::cycle(super::Timer::new()?, log)?;
    use crate::net::socket;
    static PREVIOUS: spin::Mutex<Option<[socket::Handle; 2]>> = spin::Mutex::new(None);
    if let Some(old) = PREVIOUS.lock().take() {
        for h in &old {
            let mut s = h.lock();
            assert_eq!(s.socket_error(), 100);
            assert!(s.write(None, &[0]).is_err());
        }
        log("fixture: prior TCP and UDP handles retired");
    }
    let stats = crate::net::stats();
    assert!(!stats.dhcp_bound && stats.ip == [0;4] && stats.dns == [0;4] && stats.arp_entries == 0);
    use super::{desktop, ipv4, Timer, survey::Survey};
    use crate::drivers::virtio_net as nic;
    use core::sync::atomic::AtomicUsize;
    static JOINS: AtomicUsize = AtomicUsize::new(0);
    if !devices.iter().any(|p| p.vendor_id == 0x1af4 && matches!(p.device_id, 0x1000 | 0x1041)) {
        return Err("Intel 8260 not detected");
    }
    // Fail one rescan outright. The prior row must remain selectable.
    if matches!(operation, Operation::Scan) && JOINS.load(Ordering::Relaxed) == 1 {
        return Err("fixture scan failure");
    }
    let (plan, mut rx) = super::fixture::plan(log)?;
    let mut survey = match &operation {
        Operation::Join(keys, selected) => Survey::for_network(&keys.ssid).select(Some(*selected)),
        _ => Survey::default(),
    };
    for (i, ch) in [40u8, 1, 11, 1, 11, 1, 11, 1, 11, 1].into_iter().enumerate() {
        let mut f = alloc::vec![0u8; 36];
        f[0] = 0x80;
        f[4..10].fill(255);
        f[10] = 2;
        f[16] = 2;
        f[15] = i as u8;
        f[21] = i as u8;
        f[32] = 100;
        f[34] = if i == 1 { 1 } else { 17 };
        f.extend([0, 1, 65 + ch]);
        if i == 0 { f.extend([1, 8, 0x8c, 18, 0x98, 36, 0xb0, 72, 96, 108]); }
        else { f.extend([1, 4, 0x82, 0x84, 11, 22]); }
        f.extend([3, 1, ch, 5, 4, 1, 2, 0, 0]);
        if i == 0 { f.extend(super::wpa::RSNE); }
        if i == 9 {
            let mut sae = super::wpa::RSNE.to_vec();
            sae[19] = 8;
            sae[20] = 0xc0;
            f.extend(sae);
        }
        let mut data = (f.len() as u32).to_le_bytes().to_vec();
        data.extend(f);
        data.extend(3u32.to_le_bytes());
        survey.observe(&data, ch.into(), -42 - 5 * i as i16, 1, &plan);
    }
    let rows = survey.snapshot();
    assert!(rows.len() == 10 && rows[0].security == Security::Wpa2);
    assert!(rows[9].security == Security::Sae);
    if matches!(operation, Operation::Scan) {
        survey.report(&mut |line, _| log(line));
    }
    scanned(rows.clone());
    if let Operation::Join(keys, selected) = operation {
        assert!(keys.ssid == rows[0].name && selected == rows[0].identity);
        let mut ap = survey.result.ok_or("fixture station missing")?;
        rx.arm_station(&mut ap, &plan)?;
        rx.check_tx()?;
        assert_eq!(&ap.phy()[16..20], &[0, 40, 0, 0]);
        log("fixture: approved OFDM primary 40, width 20 MHz");
        let join = JOINS.fetch_add(1, Ordering::Relaxed);
        if join == 0 { return Err("M3 timeout"); }
        super::ccmp::acquire(42, |slot, _, _, _| {
            Ok(match (join, slot) {
                (1, _) => None,
                (_, 4) => Some(ipv4::DHCP_OFFER),
                (2, _) => None,
                (3, _) => Some(ipv4::DHCP_NAK),
                _ => Some(ipv4::DHCP_ACK),
            })
        })?;
        // The virtio adapter models the wire and lives for the VM lifetime.
        static MAC: spin::Once<Option<[u8; 6]>> = spin::Once::new();
        let mac = MAC.call_once(|| nic::init(devices)).ok_or("missing fixture NIC")?;
        *PREVIOUS.lock() = Some([
            socket::open(true, true).map_err(|_| "fixture TCP")?,
            socket::open(false, true).map_err(|_| "fixture UDP")?,
        ]);
        connected(rows[0].clone());
""" + radio + """
    }
    Ok(())
}
""")


def join_panel(label):
    log = temp/(label+".log")
    def wait(marker, occurrences=1):
        for _ in range(125):
            if log.read_bytes().count(marker) >= occurrences:
                return
            time.sleep(.08)
        stages = [s for s in log.read_text(errors="replace").splitlines()
                  if s.startswith(("wifi: panel stopped:", "fixture: BAR", "[net] Intel 8260"))]
        raise AssertionError(f"Missing Wi-Fi panel stage: {marker.decode()}, saw {stages}")

    def capture(name):
        path = snap(name)
        out = Path("build/wifi-panel")
        out.mkdir(exist_ok=True)
        shutil.copyfile(path, out/path.name)

    wait(b"fixture: BAR pair restored")
    wait(b"wifi: CHUB id=01c9 flags=00000000 len=4 mcc=3030 source=7 n=2")
    wait(b"wifi: CHUB id=01c9 flags=b8000000 len=4 mcc=3030 source=7 n=1")
    wait(b"wifi: NVM req id=1 off=0 len=2048 reply off=0 len=64 type=0 status=0 rx=72")
    wait(b"wifi: NVM req id=12 off=0 len=2048 reply off=0 len=8 type=0 status=0 rx=16")
    if label == "first":
        wait(b"unique BSS=10 saturated=no")
        wait(b"SAE=1 transition=0 MFPR=1 MFPC=1")
        capture("available")
        keys("pgdn", "end")
        capture("crowded")
        keys("ret", "ret")
        capture("sae")
        assert log.read_bytes().count(b"fixture: BAR pair restored") == 1, "SAE attempted a join"
        keys("esc", "home", "down", "ret", "esc", "up")
    keys("ret")
    if label == "first":
        capture("passphrase")
        # Exercise Show and Hide on an empty field only.
        keys("f2", "f2")
        keys(*secrets.token_hex(2), "ret")
        time.sleep(.3)
        assert b"wifi: panel stopped: M3 timeout" not in log.read_bytes()
        keys("esc", "ret")
    for marker, name in [(b"wifi: panel stopped: M3 timeout", "handshake-error"),
                         (b"wifi: panel stopped: DHCP OFFER timeout", "dhcp-offer"),
                         (b"wifi: panel stopped: DHCP ACK timeout", "dhcp-ack"),
                         (b"wifi: panel stopped: DHCP NAK", "dhcp-nak"),
                         (b"[net] Intel 8260 online, DHCP bound", "connected")]:
        phrase = secrets.token_hex(5)
        keys(*phrase, "ret")
        wait(marker)
        if phrase.encode() in log.read_bytes() or phrase.encode() in disk.read_bytes():
            raise AssertionError("Unexpected credential persisted")
        if label == "first":
            capture(name)
            if name == "handshake-error":
                keys("ret")
                time.sleep(.3)
                assert b"wifi: panel stopped: DHCP OFFER timeout" not in log.read_bytes(), "credential reused"
        if name != "connected":
            cycles = log.read_bytes().count(b"fixture: BAR pair restored")
            keys("esc")
            if label == "first" and name == "dhcp-nak":
                keys("f1")
                capture("dhcp-history")
                has_row = runpy.run_path("scripts/check-boot-console.py")["has_row"]
                for reason in ("DHCP ACK timeout", "DHCP NAK"):
                    assert has_row(temp/"dhcp-history.png", "wifi: panel stopped: " + reason)
                keys("esc")
            keys("r")
            wait(b"fixture: BAR pair restored", cycles + 1)
            if name == "handshake-error":
                wait(b"wifi: panel stopped: fixture scan failure")
                if label == "first":
                    capture("stale")
            keys("ret")
    assert log.read_bytes().count(b"fixture: approved OFDM primary 40") == 5
    assert log.read_bytes().count(b"fixture: BAR pair restored") == 10
    if label == "first":
        keys("ret")
        capture("details")
        keys("esc")
        def pixels(name, crop):
            return subprocess.check_output([shutil.which("magick") or "convert",
                temp/(name + ".png"), "-crop", crop, "-depth", "8", "gray:-"])
        # Compact tray, 1280x720. Compare the actual 16x16 glyph, not the clock.
        icon = "16x16+1133+694"
        down = pixels("available", icon)
        up = pixels("connected", icon)
        assert down == pixels("dhcp-offer", icon) and down != up
        assert len(set(down)) > 1 and len(set(up)) > 1
        # Verify distinct error messages and the IPv4/DNS rows appear at 1280x720.
        status = "480x18+379+528"
        errors = [pixels(name, status) for name in ("handshake-error", "dhcp-offer", "dhcp-ack", "dhcp-nak")]
        assert len(set(errors)) == 4 and all(min(row) < 100 for row in errors)
        for y in (302, 331):
            assert min(pixels("details", f"160x20+529+{y}")) < 100
    if label in ("first", "disconnect"):
        keys("d")
        wait(b"desktop disconnected, DMA off")
        if label == "first":
            capture("disconnected")
            assert pixels("disconnected", icon) == down
        keys("r")
        wait(b"fixture: prior TCP and UDP handles retired")
        keys("ret", "ret")
        time.sleep(.4)
        assert log.read_bytes().count(b"fixture: BAR pair restored") == 11
        fresh = secrets.token_hex(5)
        keys(*fresh, "ret")
        wait(b"[net] Intel 8260 online, DHCP bound", 2)
        assert fresh.encode() not in log.read_bytes() and fresh.encode() not in disk.read_bytes()
        if label == "disconnect":
            keys("d")
            wait(b"fixture held, PCI master off, DMA arena retained")
            keys("r", "ret")
            time.sleep(.5)
            assert log.read_bytes().count(b"fixture: BAR pair restored") == 12
            print("Contained stop blocked further scans.")
        else:
            capture("reconnected")
            assert pixels("reconnected", icon) == up
            print("Tray followed DHCP, disconnect and rejoin.")
            print("Manual rescan required fresh input and adopted a second lease.")
    print("Wi-Fi panel restored both BAR words across 10 operations, handled M3, OFFER/ACK timeouts and NAK, then adopted the lease")


def panel_input():
    # Exercise the pointer separately from keyboard-only pairing. At 1280x720
    # select the first row and submit with the native Connect button.
    tablet = ("-device", "usb-tablet,bus=xhci.0")
    def click(x, y):
        rpc("input-send-event", events=[
            {"type": "abs", "data": {"axis": "x", "value": round(x * 32767 / 1279)}},
            {"type": "abs", "data": {"axis": "y", "value": round(y * 32767 / 719)}}])
        time.sleep(.25)
        for down in (True, False):
            rpc("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
            time.sleep(.25)

    with boot(temp, "pointer", boot_iso=image, devices=devices+tablet, delay=.085,
              captures=temp, controls=True) as (keys, _, rpc):
        log = temp/"pointer.log"
        click(500, 216)
        phrase = secrets.token_hex(32)
        keys(*phrase)
        click(848, 422)
        assert b"wifi: panel stopped: M3 timeout" not in log.read_bytes(), "overlong input truncated"
        keys("backspace")
        click(848, 422)
        time.sleep(.5)
        assert b"wifi: panel stopped: M3 timeout" in log.read_bytes(), "pointer join failed"
        if phrase[:-1].encode() in log.read_bytes() or phrase[:-1].encode() in disk.read_bytes():
            raise AssertionError("Unexpected credential persisted")
    print("Pointer selection, overlength refusal and Backspace correction passed")


def install_desktop_fixture(root):
    # Stand in only for the physical DMA ring and its already verified ACK.
    # Exercise the real Connected -> Station::send -> Probe::protect ->
    # Beacon::descriptor path on the unmodified 16 KiB task kernel stack.
    kernel = temp/"kernel"
    shutil.copytree("kernel", kernel, ignore=shutil.ignore_patterns("target"))
    for name in ("assets", "openui-core", "userspace", "build", "bridge"):
        (temp/name).symlink_to(Path(name).resolve())
    with (kernel/"Cargo.toml").open("a") as f:
        f.write("\n[workspace]\n")

    def patch_file(rel, old, new):
        p = kernel/"src"/rel
        s = p.read_text()
        assert s.count(old) == 1, f"expected unique marker in {rel}"
        p.write_text(s.replace(old, new, 1))

    def append_file(rel, code):
        with (kernel/"src"/rel).open("a") as f:
            f.write(code)

    append_file("main.rs", """
pub(crate) static FIXTURE_DESC_SP: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
pub(crate) static FIXTURE_READ_MAX: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
pub(crate) static FIXTURE_WRITE_MAX: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
""")
    patch_file("drivers/iwl8260/association.rs",
               "        addr.checked_add(59 + frame.len() as u32)",
               """        let here: usize;
        unsafe { core::arch::asm!("mov {}, rsp", out(reg) here, options(nostack, nomem, preserves_flags)) };
        crate::FIXTURE_DESC_SP.store(here, core::sync::atomic::Ordering::Relaxed);
        addr.checked_add(59 + frame.len() as u32)""")
    append_file("drivers/iwl8260/association.rs", """
pub(super) fn fixture_ap() -> Beacon {
    Beacon {
        bssid: [2; 6], channel: 8, band: Band::Low, tx_mask: 1, rx_mask: 1, dbm: -50,
        ssid: Vec::new(), rates: Vec::new(), ht: false, caps: 0, basic: 1, rate_index: 0,
        rsne: Vec::new(), gp2: 0, interval: 100, tsf: 0, dtim: None, secured: true,
    }
}
""")
    append_file("drivers/iwl8260/ccmp.rs", """
impl Probe {
    pub(super) fn fixture_online(&mut self, lease: DhcpMessage) {
        self.status = Some(1);
        self.offer = Some(lease);
        self.reply = Some(lease);
        self.start_desktop().unwrap();
    }
}
""")
    patch_file("drivers/iwl8260/transport.rs",
               "        r.submit(slot, &tx)?;\n        drop(tx);\n        let (wait, reason)",
               """        if r.dma == 0 {
            core::hint::black_box(&tx);
            r.events.data.as_mut().unwrap().status = Some(1);
            return r.timer.poll(100_000, "fixture TX timeout", || Ok(crate::drivers::virtio_net::send_frame(frame)));
        }
        r.submit(slot, &tx)?;
        drop(tx);
        let (wait, reason)""")
    patch_file("drivers/iwl8260/transport.rs",
               "        let mut station = self.station()?;",
               """        if self.radio.dma == 0 {
            use crate::drivers::virtio_net as nic;
            if !nic::link_up() { return Err("fixture disconnected"); }
            return Ok(nic::recv_frame(frame).unwrap_or(0));
        }
        let mut station = self.station()?;""")
    patch_file("drivers/iwl8260/transport.rs",
               "        self.radio.log_chub(&mut super::desktop::record_chub);",
               """        if self.radio.dma == 0 { return Ok(()); }
        self.radio.log_chub(&mut super::desktop::record_chub);""")
    append_file("drivers/iwl8260/transport.rs", """
pub(super) fn fixture(dev: &PciDevice, mac: [u8; 6], lease: super::ipv4::DhcpMessage) -> Connected {
    let timer = Timer::new().unwrap();
    let mut radio = Radio::new(dev, timer, 0, 0);
    let ap = association::fixture_ap();
    let keys = DataKeys { pair: Zeroizing::new([0; 16]), group: Zeroizing::new([0; 16]), id: 1, rsc: 0 };
    let mut data = super::ccmp::Probe::new(&ap, mac, 1, &keys);
    data.fixture_online(lease);
    radio.events.data = Some(data);
    Connected { radio, link: Handoff { mac, lease, ap, keys, start: timer.now() } }
}
""")
    patch_file("task/sched/inet.rs",
               "        let result = transfer(task.image.as_ref()?, task.files.as_mut()?, &h, f, false);",
               """        let top = rsp as usize + core::mem::size_of::<TrapFrame>();
        let watch = matches!(f.rax, 0 | 1) && h.lock().is_stream();
        if watch {
            assert_eq!(task.kernel_stack_top as usize, top);
            crate::FIXTURE_DESC_SP.store(0, core::sync::atomic::Ordering::Relaxed);
        }
        let result = transfer(task.image.as_ref()?, task.files.as_mut()?, &h, f, false);
        if watch && matches!(result, Ok(n) if n > 0) {
            let sp = crate::FIXTURE_DESC_SP.load(core::sync::atomic::Ordering::Relaxed);
            if sp != 0 {
                let used = top - sp;
                let slot = if f.rax == 0 { &crate::FIXTURE_READ_MAX } else { &crate::FIXTURE_WRITE_MAX };
                if used > slot.load(core::sync::atomic::Ordering::Relaxed) {
                    slot.store(used, core::sync::atomic::Ordering::Relaxed);
                    crate::serial_println!("fixture: 8260-tx-stack syscall={} used={} limit=16384", f.rax, used);
                }
            }
        }""")

    path = kernel/"src/drivers/iwl8260/mod.rs"
    marker = 'output("wifi: 8086:24f3 absent, skipped", None);'
    source = path.read_text()
    assert source.count(marker) == 1
    radio = """
                struct FixtureRadio(crate::iwl8260::transport::Connected);
                impl desktop::Device for FixtureRadio {
                    fn send(&mut self, f: &[u8]) -> Result<()> { self.0.send(f) }
                    fn recv(&mut self, f: &mut [u8]) -> Result<usize> { self.0.recv(f) }
                    fn stop(&mut self) -> core::result::Result<(), StopError> { Ok(()) }
                }
                let lease = ipv4::DhcpMessage {
                    xid: 1, msg_type: 5, lease_seconds: Some(3600), subnet_supplied: true, yiaddr: [10,0,2,15],
                    subnet_mask: [255,255,255,0], server_id: [10,0,2,2],
                    router: [10,0,2,2], dns: [10,0,2,2],
                };
                desktop::attach(mac, lease, alloc::boxed::Box::new(FixtureRadio(
                    crate::iwl8260::transport::fixture(&devices[0], mac, lease))));
    """
    if panel:
        # Fail the second stop with BME confirmed off but the arena held.
        radio = radio.replace("Result<(), StopError> { Ok(()) }", """Result<(), StopError> {
            if JOINS.load(Ordering::Relaxed) == 6 {
                Err(StopError::Contained("fixture held"))
            } else { Ok(()) }
        }""")
        install_panel_fixture(kernel, radio)
    else:
        path.write_text(source.replace(marker, """
        use crate::drivers::virtio_net as nic;
        if crate::wifi_desktop() {
            if let Some(mac) = nic::init(devices) {
                if crate::boot_argument(b"home=desktop-usb") {
                    let mut session = retry::Session::default();
                    if session.read(Timer::new().unwrap(), &mut |msg| output(msg, None)).is_err() {
                        output("fixture: desktop input failed", None);
                        return Ok(());
                    }
                }
    """ + radio + """
            }
        }
        """))
    subprocess.run(["cargo", "build", "--release", "--locked", "--features", "lab-https"],
                   cwd=kernel, check=True, env=dict(os.environ, KUI_BUILD_SHA="0"*40))
    shutil.copyfile(kernel/"target/x86_64-unknown-none/release/kui-kernel", root/"boot/kui-kernel")
    if desktop_usb:
        return  # Exercise the image builder's actual Limine entry.
    cfg = root/"boot/limine/limine.conf"
    mode = "panel" if panel else "prompt"
    cfg.write_text(cfg.read_text().replace("    protocol: limine",
        f"    protocol: limine\n    cmdline: intel-wifi=desktop wifi-wpa2={mode}", 1))


def provision_tls():
    openssl("req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
            "-keyout", "root.key", "-out", "ca.pem", "-subj", "/CN=Test root",
            "-addext", "basicConstraints=critical,CA:TRUE")
    openssl("x509", "-in", "ca.pem", "-outform", "der", "-out", "ca.der")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
            "-out", "server.csr", "-subj", "/CN=ok.test")
    (temp/"ext").write_text("subjectAltName=DNS:ok.test,DNS:api.tokenfactory.nebius.com\nbasicConstraints=CA:FALSE\n")
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "root.key",
            "-CAcreateserial", "-days", "1", "-out", "server.pem", "-extfile", "ext")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(temp/"server.pem", temp/"server.key")
    # Provision a local trust anchor on the home disk. The guest disallows
    # networking in jobs with a /data grant.
    ca = (temp/"ca.der").read_bytes()
    path = b"/home/ca.der"
    payload = struct.pack("<5I", 0o100644, 1000, 1000, len(path), len(ca)) + path + ca
    header = struct.pack("<8sQI", b"KUIHOME1", 1, len(payload))
    with disk.open("r+b") as f:
        f.seek(disk.stat().st_size//2)
        f.write((header+struct.pack("<I", zlib.crc32(header+payload))).ljust(512,b"\0")+payload)
    context.maximum_version = ssl.TLSVersion.TLSv1_2
    tcp = socket.socket()
    udp = socket.socket(type=socket.SOCK_DGRAM)
    for s in (tcp, udp):
        s.bind(("127.0.0.1", 0))
        s.settimeout(80)
    tcp.listen(4)

    # Only the temporary guest trusts this CA. Keep production images intact.
    root = temp/"iso_root"
    shutil.copytree("build/wifi-root" if desktop_usb else "build/iso_root", root)
    if desktop_wifi:
        install_desktop_fixture(root)
    # Abort just the test client after BEGIN, before any network access.
    client = Path("userspace/gateway.c")
    if desktop_wifi:
        src = client.read_text()
        marker = '    if (!frame("KUI_BEGIN"))\n        return 0;'
        assert src.count(marker) == 1
        client = temp/"gateway.c"
        client.write_text(src.replace(marker, marker + """
    if (!strcmp(prompt, "fixture stop")) _exit(42);
    if (!strcmp(prompt, "fixture fault")) __builtin_trap();
"""))
    subprocess.run(["build/tools/sdk/bin/musl-gcc", "-Iuserspace", "-Os", "-march=x86-64", "-mno-avx", "-static",
                    "-fno-pie", "-no-pie", "-Wl,-z,separate-code", "-Ibuild/tools/bearssl-0.6/inc", "-Ibuild",
                    f"-DGATEWAY_FIXTURE={tcp.getsockname()[1]}", f'-DFIXTURE_DNS="10.0.2.2:{udp.getsockname()[1]}"',
                    "-o", root/"boot/gateway.elf", client,
                    "build/tools/bearssl-0.6/build/libbearssl.a"], check=True)
    subprocess.run([sys.executable, "scripts/pack-bin.py", root/"boot"], check=True)
    if desktop_usb:
        builder["create"](root, image, timeout="0", desktop=True)
        with image.open("r+b") as f:
            f.seek(offset)
            f.write(disk.read_bytes())  # Disposable home with the test CA.
    else:
        subprocess.run(["xorriso", "-as", "mkisofs", "-R", "-r", "-J", "-b", "boot/limine/limine-bios-cd.bin",
                        "-no-emul-boot", "-boot-load-size", "4", "-boot-info-table", root, "-o", image],
                       check=True, stderr=subprocess.PIPE)

    def serve():
        token = encode(os.urandom(32))
        errors = [] if desktop_wifi else ["date", "dns", "tls", "skew", "publish", "cancel"]
        actions = errors + ["publish", "fetch", "fetch", "fetch"]
        if desktop_wifi:
            actions.extend(["meter", "processes"])
        actions += ["dns", "ask", "desktop"]
        for action in (["wat", "forged"] if wat else ["desktop"] if provider_keys else actions):
            query, address = udp.recvfrom(1024)
            dns_name = b"\x03api\x0ctokenfactory\x06nebius\x03com" if provider_keys else b"\x02ok\x04test"
            assert query[12:] == dns_name + b"\x00\x00\x01\x00\x01"
            if action == "dns":
                udp.sendto(query[:2]+bytes.fromhex("81830001000000000000")+query[12:], address)
                continue
            udp.sendto(query[:2]+bytes.fromhex("81800001000100000000")+query[12:] +
                       bytes.fromhex("c00c000100010000003c00040a000202"), address)
            conn, _ = tcp.accept()
            conn.settimeout(15)
            if action == "date":
                with conn:
                    try:
                        with context.wrap_socket(conn, server_side=True):
                            raise AssertionError("Guest trusted a future certificate")
                    except (ssl.SSLError, ConnectionError):
                        pass
                continue
            if action == "tls":
                with conn:
                    conn.recv(4096)
                    conn.sendall(bytes.fromhex("15030300020228"))  # fatal handshake_failure
                continue
            with conn, context.wrap_socket(conn, server_side=True) as channel:
                req = channel.makefile("rb")
                path = req.readline().split()[1]
                headers = {}
                while (line := req.readline()) != b"\r\n":
                    name, value = line.split(b":", 1)
                    headers[name.lower()] = value.strip()
                assert headers[b"content-type"] == b"application/json"
                data = json.loads(req.read(int(headers[b"content-length"])))
                if action == "skew":
                    assert path == b"/api/pair/publish"
                    date = formatdate(time.time()+7200, usegmt=True).encode()
                    channel.sendall(b"HTTP/1.1 400 Bad Request\r\nDate: "+date+b"\r\nContent-Length: 0\r\n\r\n")
                    req.close()
                    continue
                if action in ("ask", "desktop", "meter", "processes", "wat", "forged"):
                    assert path == b"/v1/chat/completions"
                    if not secrets.compare_digest(headers[b"authorization"], b"Bearer " + secret):
                        raise AssertionError("incorrect bearer")
                    if provider_keys:
                        assert headers[b"host"] == b"api.tokenfactory.nebius.com"
                        assert data["model"] == "deepseek-ai/DeepSeek-V4.1-Flash-1017"
                    prompt = data["messages"][0]["content"]
                    assert data["stream"] and "OpenUI Lang" in prompt
                    if wat:
                        assert "Wat OpenUI Lang" in prompt
                        assert len(data["messages"]) == 2
                        assert data["messages"][1] == {"role": "user", "content": (
                            "Command family: cd\nExit: 1\nDiagnostic: No such directory or permission denied\n"
                            "Wat action: mkdir_and_rerun")}
                        chunks = ['root = Screen([card])\ncard = FixCard("A missing directory",',
                                  '"The parent exists, but there is no child yet.", [tip], [button])\n',
                                  'tip = Text("Make the directory before entering it.")\n',
                                  'change = Mutation("mkdir_and_rerun")\n',
                                  'button = ActionButton(@Run(change))\n']
                        if action == "forged":
                            chunks.append('attack = FsWrite("/home/injected", "forbidden")\n')
                    else:
                        assert prompt == runpy.run_path("bridge/bridge.py")["SYSTEM_PROMPT"]
                        assert Path("bridge/examples/dashboard.oui").read_text(encoding="utf-8") in prompt
                        question = ("make a network meter" if action == "meter" else
                                    "show me what is running" if action == "processes" else "test window")
                        assert data["messages"][1]["content"].endswith("User request: " + question)
                        chunks = ['root = Window("Sta', 'tus", 440, 280, [ok, warn])\n',
                                  'ok = Callout("success", "Saved", "Stored on disk.")\n',
                                  'warn = Callout("warning", "Low space", "Remove a saved tool.")']
                    if first_chunk_delay:
                        print(f"Holding first reply for {first_chunk_delay}s", flush=True)
                        time.sleep(first_chunk_delay)
                    channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                    def send_part(raw):
                        for off in range(0, len(raw), 13):
                            piece = raw[off:off+13]
                            channel.sendall(b"%x\r\n" % len(piece) + piece + b"\r\n")
                    def sse_chunk(text):
                        return b"data: " + json.dumps({"choices": [{"index": 0, "delta": {"content": text}}]}).encode() + b"\r\n\r\n"
                    if action == "meter":
                        send_part(b": comment\r\n\r\n" + sse_chunk('root = TaskbarWidget("network-meter", 0, "Net", net.rx + " RX")\n'))
                        time.sleep(.25)
                        meter_partial.set()
                        assert meter_resume.wait(20), "meter mid-stream pause timed out"
                        tail = (sse_chunk('net = Query("sys.net", {}, {rx: 0, tx: 0})')
                                + b'data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\r\n\r\n'
                                + b'data: {"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":15,"total_tokens":25}}\r\n\r\n'
                                + b"data: [DONE]\n\n")
                        send_part(tail)
                    elif action == "processes":
                        head = (b": comment\r\n\r\n"
                                + sse_chunk('root = Window("Processes", 540, 400, [summary, ')
                                + sse_chunk('tbl, note])\n')
                                + sse_chunk('summary = Stat("Running", procs.count)\n'))
                        send_part(head)
                        time.sleep(.25)
                        procs_partial.set()
                        assert procs_resume.wait(20), "processes mid-stream pause timed out"
                        tail = (sse_chunk('tbl = Table(["PID", "Name"], procs.rows)\n')
                                + sse_chunk('procs = Query("sys.procs", {}, {count: 0, rows: []})\n')
                                + sse_chunk('note = Text("Snapshot complete")')
                                + b'data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\r\n\r\n'
                                + b'data: {"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":34,"total_tokens":46}}\r\n\r\n'
                                + b"data: [DONE]\n\n")
                        send_part(tail)
                    else:
                        stream = b": comment\r\n\r\n"
                        for chunk in chunks:
                            if action == "desktop":
                                chunk = chunk.replace('"warning"', '"error"')
                            stream += sse_chunk(chunk)
                            if wat and chunk.startswith('"The parent'):
                                send_part(stream)
                                stream = b""
                                assert partial.wait(12), "No intermediate card"
                        stream += b"data: [DONE]\n\n"
                        send_part(stream)
                    channel.sendall(b"0\r\n\r\n")
                    req.close()
                    continue
                assert b"authorization" not in headers and path == ("/api/pair/"+action).encode()
                if action == "publish":
                    assert 0 < data["exp"]-time.time() <= 600
                    code = data["code"]
                    blob = phone(code, data["pub"])
                    result = {"token":token}
                    fetches = 0
                else:
                    assert data == {"token":token, "code":code}
                    if action == "cancel":
                        channel.sendall(b"HTTP/1.1 204 No Content\r\n\r\n")
                        req.close()
                        cancelled.set()
                        continue
                    polling.set()
                    assert resume.wait(10), "Gateway setup capture stalled"
                    resume.clear()
                    fetches += 1
                    if fetches < 3:
                        if fetches == 1:
                            # Truncated HTTPS response. Keep the session alive.
                            channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{")
                        else:
                            channel.sendall(b"HTTP/1.1 204 No Content\r\n\r\n")
                        req.close()
                        continue
                    result = blob
                body = json.dumps(result).encode()
                channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n"%len(body) + body)
                req.close()
            if action == "publish":
                published.set()
            if action == "fetch":
                sent.set()
            print("Fixture", action, flush=True)
        tcp.close()
        udp.close()
        served.set()

    threading.Thread(target=serve, daemon=True).start()


published = threading.Event()
cancelled = threading.Event()
polling = threading.Event()
resume = threading.Event()
sent = threading.Event()
served = threading.Event()
meter_partial = threading.Event()
meter_resume = threading.Event()
procs_partial = threading.Event()
procs_resume = threading.Event()
partial = threading.Event()


def test_wat():
    out = Path("build/wat")
    out.mkdir(exist_ok=True)
    log = temp / "request.log"

    def stage(marker):
        for _ in range(120):
            if marker in log.read_bytes():
                return
            time.sleep(.08)
        raise AssertionError("Wat did not reach " + marker.decode())

    def capture(name):
        time.sleep(.3)
        path = snap(name)
        shutil.copyfile(path, out / path.name)
        return path.read_bytes()

    keys("f3")
    time.sleep(.4)
    type_line("cd /home/localonly")
    type_line("wat")
    stage(b"wat: drawing model card")
    first = capture("wat-streaming")
    assert b"wat: guarded model card ready" not in log.read_bytes()
    partial.set()
    stage(b"wat: guarded model card ready")
    assert first != capture("wat-model")
    keys("esc")
    type_line("cd /home/localonly")
    type_line("wat")
    stage(b"wat: sample ready")
    capture("wat-guard-refusal")
    assert served.wait(3)
    assert log.read_bytes().count(b"wat: guarded model card ready") == 1
    for forbidden in (b"localonly", b"wat: approved", b"KUI_PROMPT:", b"FsWrite", b"injected"):
        assert forbidden not in log.read_bytes()
    print("Wat rendered a partial card over local TLS, accepted the complete graph and refused a late FsWrite")


def check_render(cmd):
    until = time.monotonic() + first_chunk_delay + 24
    while time.monotonic() < until:
        path = snap(cmd)
        pixels = subprocess.check_output([shutil.which("magick") or "convert", str(path), "-depth", "8", "rgb:-"])
        # Same rendered semantic bars as check-generated.py. Auto-placement
        # changes the origin between terminal and native Run submissions.
        def bars(colour, pixels=pixels):
            rgb = bytes.fromhex(colour)*3
            return sum(pixels[i:i+9] == rgb and pixels[i+3840*32:i+3840*32+9] == rgb
                       for i in (m.start() for m in re.finditer(re.escape(rgb), pixels)))
        if bars("236542") and bars("875100" if cmd == "terminal" else "A03535"):
            break
        time.sleep(.5)
    else:
        raise AssertionError("Missing rendered callouts in " + cmd)


def test_ask():
    if not provider_keys:
        type_line('gateway ask "test window"')
        wait_for("gateway: DNS failed", "ask-dns", timeout=20)
    for cmd in (("desktop",) if provider_keys else ("terminal", "desktop")):
        if cmd == "terminal":
            type_line('gateway ask "test window"')
        else:
            keys("meta_l","ret")
            time.sleep(.5)
            type_line("test window")
        check_render(cmd)
    assert served.wait(3)
    print("Nebius fixture authenticated and rendered in Run after reboot" if provider_keys else
          "Authenticated TLS 1.2 POST and evaluated SSE from Terminal and Run")


def expect_pair_error(expected, label):
    type_line("gateway pair")
    wait_for(expected, label, timeout=20)
    print("Pairing diagnostic:", expected, flush=True)


def pairing_errors():
    global keys, snap
    # A real misdated RTC must fail certificate verification. All other
    # errors use a current clock and a different failure at each layer.
    with boot(temp, "old", boot_iso=image, devices=devices+("-rtc", "base=2020-01-01"), delay=.085,
              captures=temp) as (keys, snap):
        keys("f3")
        time.sleep(.5)
        expect_pair_error("TLS date mismatch", "date")
    with boot(temp, "errors", boot_iso=image, devices=devices, delay=.085, captures=temp,
              controls=True) as (keys, snap, rpc):
        keys("f3")
        time.sleep(.5)
        rpc("set_link", name="nic", up=False)
        expect_pair_error("virtio-net: No Ethernet link", "down")
        rpc("set_link", name="nic", up=True)
        expect_pair_error("DNS failed", "dns")
        expect_pair_error("TLS failed", "tls")
        expect_pair_error("Clock skew", "skew")
        setup_menu()
        assert published.wait(15), "Missing publish before cancellation"
        keys("tab", "ret")  # Close is the only enabled control while pairing.
        assert cancelled.wait(15), "Closing Gateway setup did not cancel the pending session"
        print("Relay received cancellation for the published code")
    isolated = devices[:4]+("-netdev", "hubport,id=nic,hubid=0", *devices[-2:])
    with boot(temp, "isolated", boot_iso=image, devices=isolated, delay=.085, captures=temp) as (keys, snap):
        keys("f3")
        time.sleep(.5)
        expect_pair_error("virtio-net: No DHCP lease", "lease")


def offline_demo():
    # No stored key or usable route. An unrelated NIC must not change that.
    keys("f3")
    time.sleep(.5)
    type_line("gateway status")
    wait_for("No key. Demo mode", "forgotten")
    expect_pair_error("Intel 8260: Wi-Fi link down" if desktop_wifi else "No supported network device", "absent")
    keys("meta_l", "ret")
    time.sleep(.4)
    type_line("hardware")
    until = time.monotonic()+15
    while time.monotonic()<until:
        pixels = subprocess.check_output([shutil.which("magick") or "convert", str(snap("offline")),
                                          "-depth", "8", "rgb:-"])
        # The local Hardware demo requests a 560px window. At 1280x720
        # its active caption sits above Run, with a white title at the left.
        for x in (160, 721):
            start = (60*1280+x)*3
            if (pixels[start+3*5:start+3*555].count(bytes.fromhex("254B50")) > 490
                    and pixels[start+3*561:start+3*562] != bytes.fromhex("254B50")):
                return
    raise AssertionError("Missing offline Hardware window")


def provision():
    (temp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    runpy.run_path("scripts/make-home.py")["prepare"](disk,4*1024**2)
    if not live:
        provision_tls()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        disk = temp/"home"
        image = temp/("fixture.img" if desktop_usb else "production.iso" if live else "fixture.iso")
        provision()
        devices = ("-drive", f"file={disk},if=none,id=home,format=raw", "-device", "virtio-blk-pci,drive=home",
                   "-netdev", "user,id=nic", "-device", "virtio-net-pci,netdev=nic,disable-legacy=on")
        if provider_keys:
            editor = runpy.run_path("scripts/check-provider-keys.py")
            with boot(temp, "enter", boot_iso=image, devices=devices[:4], delay=.105,
                      captures=temp) as (keys, snap):
                editor["enter"](keys, "nebius", secret)
            editor["verify_disk"](disk, "nebius", secret)
            with boot(temp, "request", boot_iso=image, devices=devices, delay=.105,
                      captures=temp) as (keys, snap):
                if wat:
                    test_wat()
                else:
                    test_ask()
            if wat:
                assert all(bad not in disk.read_bytes() for bad in (b"localonly", b"injected", b"A missing directory"))
            assert all(secret not in log.read_bytes() for log in temp.glob("*.log"))
            sys.exit(0)
        if panel:
            # Boot independently of an already tagged, whole-disk USB home.
            devices = ("-device", "qemu-xhci,id=xhci",
                       "-drive", f"file={disk},format=raw,if=none,id=home",
                       "-device", "usb-storage,bus=xhci.0,drive=home,removable=on",
                       *devices[4:])
        if live:
            shutil.copyfile("build/kui.iso", image)
            live_vector()
        elif not desktop_wifi:
            pairing_errors()
        medium = {"boot_iso": image}
        if desktop_usb:
            medium = {"boot_usb": image, "boot_input": desktop_input}
            devices = devices[4:]
            before = image.read_bytes()
        for label, test in [("first", guest_pair), ("again", guest_check)]:
            with boot(temp, label, **medium, devices=devices, delay=.13 if desktop_usb or panel else .085,
                      captures=temp) as (keys, snap):
                if panel:
                    assert b"[block] home=usb sectors=" in (temp/(label+".log")).read_bytes()
                    join_panel(label)
                test()
            if desktop_wifi:
                log_text = (temp/(label+".log")).read_text(errors="replace")
                assert "[net] Intel 8260 online, DHCP bound" in log_text
                peaks = {}
                for call, used, limit in re.findall(
                        r"fixture: 8260-tx-stack syscall=(\d+) used=(\d+) limit=(\d+)", log_text):
                    call_i, used_i, limit_i = int(call), int(used), int(limit)
                    assert limit_i == 16384 and used_i <= limit_i // 2, (
                        f"8260 TX stack peak too high on syscall {call_i}: {used_i}/{limit_i}")
                    peaks[call_i] = max(peaks.get(call_i, 0), used_i)
                assert 0 in peaks and 1 in peaks, f"Missing 8260 TX stack samples: {peaks}"
                print(f"Intel 8260 TX stack peak ({label}): read-ACK={peaks[0]} B, write={peaks[1]} B / 16384 B")
            storage = (image if desktop_usb else disk).read_bytes()
            if desktop_usb:
                assert storage[:offset+512] == before[:offset+512], "boot media or marker modified"
                assert storage[offset+512:] != before[offset+512:], "no USB home commit"
                before = storage
            if secret in storage or secret in (temp/(label+".log")).read_bytes():
                raise AssertionError("unexpected plaintext on disk or serial")
        if desktop_wifi:
            with boot(temp, "disconnect", **medium, devices=devices, delay=.085,
                      captures=temp, controls=True) as (keys, snap, rpc):
                if panel:
                    join_panel("disconnect")
                else:
                    rpc("set_link", name="nic", up=False)
                keys("f3")
                time.sleep(.5)
                expect_pair_error("Intel 8260: Wi-Fi link down", "lost")
                history = (temp/"disconnect.log").read_text()
                if not panel:
                    assert "Intel 8260 offline: fixture disconnected" in history
                    keys("f1")
                    has_row = runpy.run_path("scripts/check-boot-console.py")["has_row"]
                    assert has_row(snap("loss-history"), "wifi: Intel 8260 offline: fixture disconnected")
                assert history.count("desktop disconnected, DMA off") == 1
                print("Simulated disconnect retired the interface once.")
        if panel:
            panel_input()
        if desktop_usb:
            # Fresh production image, no simulated 8260. The available
            # Ethernet NIC and separate tagged disk must both be ignored.
            stick = temp/"production.img"
            shutil.copyfile("build/kui-8260-desktop.img", stick)
            decoy = disk.read_bytes()
            spare = ("-drive", f"file={disk},if=none,id=decoy,format=raw",
                     "-device", "virtio-blk-pci,drive=decoy", "-netdev", "user,id=lan,restrict=on",
                     "-device", "virtio-net-pci,netdev=lan")
            with boot(temp, "offline", boot_usb=stick, devices=spare, delay=.085,
                      captures=temp) as (keys, snap):
                report = (temp/"offline.log").read_bytes()
                assert b"[block] home=usb-partition sectors=8192" in report
                assert b"[net] Intel 8260 offline" in report
                offline_demo()
            other = shutil.copyfile(stick, temp/"duplicate.img")
            duplicate = ("-drive", f"file={other},if=none,id=duplicate,format=raw",
                         "-device", "usb-storage,bus=xhci.0,drive=duplicate,removable=on")
            with boot(temp, "duplicate", boot_usb=stick, devices=duplicate, captures=temp):
                report = (temp/"duplicate.log").read_bytes()
                assert b"multiple desktop USB homes" in report and b"[home] RAM only" in report
            assert other.read_bytes() == stick.read_bytes()
            # Removing the marker must not send the key to another disk.
            with stick.open("r+b") as f:
                f.seek(offset)
                f.write(bytes(512))
            with boot(temp, "untagged", boot_usb=stick, devices=spare, captures=temp):
                report = (temp/"untagged.log").read_bytes()
                assert b"requires a mounted tagged /home" in report
                assert b"[net] Intel 8260 offline" in report and b"[home] RAM only" in report
            assert decoy == disk.read_bytes()
            print("Production UEFI USB selected only its tagged home and refused Ethernet fallback")
        else:
            with boot(temp, "offline", boot_iso=image if desktop_wifi else None,
                      devices=devices[:-4], delay=.085, captures=temp) as (keys, snap):
                offline_demo()
        print("Guest forget, demo fallback and plaintext checks passed")
