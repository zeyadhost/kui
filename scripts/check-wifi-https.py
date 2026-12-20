"""Boot the lab HTTPS client over a disposable virtio link and a local CA."""
import json
import os
import runpy
import secrets
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
# Replace the absent-device exit only in a temporary kernel. Emulate the
# resolver at the Ethernet boundary. ARP, TCP and TLS run in the guest.
fixture = """
use crate::drivers::virtio_net as nic;
use alloc::vec::Vec;
struct TestLink(Vec<u8>, bool);
impl https::Link for TestLink {
    fn send(&mut self, f:&[u8], _: timing::HttpsDeadline)->Result<()> {
        assert!(!crate::boot_argument(b"fixture-spent"), "refusal sent a frame");
        if f.len()>54 && f[12..14]==[8,0] && f[23]==17 && f[36..38]==[0,53] {
            let mut ans=f[42..].to_vec();
            ans[2..4].copy_from_slice(&[0x81,0x80]);
            if self.1 {
                ans[3]=0x83; // NXDOMAIN
            } else {
                ans[6..8].copy_from_slice(&[0,1]);
                ans.extend([192,12,0,1,0,1,0,0,0,30,0,4,10,0,2,2]);
            }
            let src=[10,0,2,2]; let dst=[10,0,2,15];
            let udp=ipv4::build_udp(src,dst,53,u16::from_be_bytes([f[34],f[35]]),&ans);
            self.0.extend(&f[6..12]);
            self.0.extend(&f[..6]);
            self.0.extend([8,0]);
            self.0.extend(ipv4::build_ipv4(src,dst,17,1,&udp));
            return Ok(())
        }
        if nic::send_frame(f) {Ok(())} else {Err("fixture TX")}
    }
    fn recv(&mut self,b:&mut [u8])->Result<usize>{
        if self.0.is_empty(){return Ok(nic::recv_frame(b).unwrap_or(0))}
        let n=self.0.len();b[..n].copy_from_slice(&self.0);self.0.clear();Ok(n)
    }
}
let mac=nic::init(devices).unwrap();
let lease=ipv4::DhcpMessage {xid:1,msg_type:5,lease_seconds:Some(3600),subnet_supplied:true,yiaddr:[10,0,2,15],subnet_mask:[255,255,255,0],
    server_id:[10,0,2,2],router:[10,0,2,2],dns:[10,0,2,2]};
let mut link = TestLink(Vec::new(),false);
if crate::monid::enabled() {
    if crate::boot_argument(b"fixture-nolease") {
        output("wifi: fixture no lease",None);
        crate::serial_println!("fixture-code {}",crate::monid::receipt().code());
        return Ok(());
    }
    let mut session = retry::Session::default();
    let mut log = |s:&str|output(s,None);
    session.read(Timer::new().unwrap(), &mut log).unwrap();
    if crate::boot_argument(b"fixture-spent") { assert!(crate::monid::reserve()); }
    monid::run(&mut link,mac,lease,session.monid.take(),&mut log);
    crate::serial_println!("fixture-code {}",crate::monid::receipt().code());
} else if crate::boot_argument(b"wifi-gateway=pair") {
    if crate::boot_argument(b"fixture-failures") {
        let mut missing=lease;
        missing.yiaddr=[0;4];
        let head=b"HEAD / HTTP/1.1\\r\\nHost: kernelui.pages.dev\\r\\n\\r\\n";
        output(https::request(&mut link,mac,missing,head,None).unwrap_err(),None);
        link.1=true;
        output(https::request(&mut link,mac,lease,head,None).unwrap_err(),None);
        link.1=false;
        output(https::request(&mut link,mac,lease,head,None).unwrap_err(),None);
    } else {
        let timer=Timer::new().unwrap();
        let mut lease=lease;
        if crate::boot_argument(b"fixture-short-lease") { lease.lease_seconds=Some(5); }
        if let Err(why)=gateway::run(&mut link,mac,lease,timer,timer.now(),output) {
            output(why,None);
        }
    }
} else if online {
    let mut log = |s:&str|output(s,None);
    let mut fail_first = crate::boot_argument(b"fixture-retry");
    let result = run_attempts(|input| {
        let session = input.unwrap();
        session.read(Timer::new()?, &mut log)?;
        if fail_first {
            fail_first = false;
            log("wifi: simulated M3 timeout");
            log("wifi: handshake stopped, DMA off");
            return Ok(Outcome::HandshakeFailed("M3 timeout"));
        }
        crate::drivers::lab_log::line("wifi: SSID=private-canary");
        log("wifi: CCMP RX DHCP ACK verified, address 10.0.2.15");
        https::upload(&mut link,mac,lease,session.vault.take(),&mut log);
        Ok(Outcome::Complete)
    });
    if let Err(StopError::Contained(e)) = result { log(e); }
} else if let Err(e) = https::check(&mut link,mac,lease,&mut |s|output(s,None)) {
    output(e,None);
}
"""


def certs(tmp):
    def openssl(*args):
        return subprocess.check_output(["openssl", *args], cwd=tmp, stderr=subprocess.PIPE)
    openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
            "-x509", "-nodes", "-days", "2", "-subj", "/CN=fixture CA",
            "-keyout", "ca.key", "-out", "ca.pem", "-addext", "basicConstraints=critical,CA:TRUE")
    for host in ("kernelui.pages.dev", "api.thesys.dev", "wrong.test", "api.monid.ai"):
        openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                "-nodes", "-subj", f"/CN={host}", "-keyout", host+".key", "-out", "site.csr")
        (tmp/"ext").write_text(f"subjectAltName=DNS:{host}\nbasicConstraints=CA:FALSE\n")
        openssl("x509", "-req", "-in", "site.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
                "-CAcreateserial", "-days", "2", "-out", host+".pem", "-extfile", "ext")
    ca = openssl("x509", "-in", "ca.pem", "-outform", "DER")
    return len(ca).to_bytes(2, "little") + ca


def image(tmp, port, build, record, monid=False):
    kernel = tmp/"kernel"
    shutil.copytree("kernel", kernel, ignore=shutil.ignore_patterns("target"))
    for name in ("assets", "openui-core", "userspace", "bridge"):
        (tmp/name).symlink_to(Path(name).resolve())
    tls = tmp/"build/lab-tls"
    tls.mkdir(parents=True)
    shutil.copyfile("build/lab-tls/liblabtls.a", tls/"liblabtls.a")
    (tls/"roots.der").write_bytes(certs(tmp))
    with (kernel/"Cargo.toml").open("a") as f:
        f.write("\n[workspace]\n")
    for name, marker, new in [
        ("mod.rs", 'output("wifi: 8086:24f3 absent, skipped", None);', fixture),
        ("mod.rs", 'output("lab-log: ERROR upload unavailable, 8260 absent", None);', ''),
        ("https.rs", "(addr, 443)", f"(addr, {port})"),
    ]:
        p = kernel/"src/drivers/iwl8260"/name
        s = p.read_text()
        assert s.count(marker) == 1
        p.write_text(s.replace(marker, new))
    if monid:
        # Inspect the actual userspace ledger after /tmp is populated.
        main = kernel/"src/main.rs"
        marker = "crate::home::init();"
        assert main.read_text().count(marker) == 1
        main.write_text(main.read_text().replace(marker, marker + """
    let reserved = crate::home::with(|fs| fs.stat("/tmp/.monid-call-0", 0)).is_ok();
    assert_eq!(reserved, crate::monid::reserved());
    crate::serial_println!("fixture-reserved {}", reserved);
"""))
        surface = kernel/"src/drivers/iwl8260/monid.rs"
        surface.write_text(surface.read_text().replace("fixture: false", "fixture: true"))
    subprocess.run(["cargo", "build", "--release", "--locked", "--features", "lab-https"],
                   cwd=kernel, check=True, env=dict(os.environ, KUI_BUILD_SHA=build))
    root = tmp/"root"
    shutil.copytree("build/wifi-root", root)
    shutil.copyfile(kernel/"target/x86_64-unknown-none/release/kui-kernel", root/"boot/kui-kernel")
    cfg = root/"boot/limine/limine.conf"
    cfg.write_text("timeout: 0\n\n/kui (8260 probe)" + cfg.read_text().split("/kui (8260 probe)")[1])
    if monid:
        base = cfg.read_text().replace("intel-wifi=probe", "intel-wifi=probe wifi-wpa2=prompt wifi-monid=prompt")
        cfg.write_text(base)
        pack(tmp, "nokey")
        cfg.write_text(base.replace("wifi-monid=prompt","wifi-monid=prompt fixture-nolease"))
        pack(tmp, "nolease")
        (root/"kui-monid.vault").write_bytes(record)
        cfg.write_text(base.rstrip()+"\n    module_path: boot():/kui-monid.vault\n")
        pack(tmp, "meter")
        cfg.write_text(cfg.read_text().replace("wifi-monid=prompt","wifi-monid=prompt fixture-spent"))
        pack(tmp, "spent")
        return
    pack(tmp, "lab")
    cfg.write_text(cfg.read_text().replace("intel-wifi=probe", "intel-wifi=probe wifi-wpa2=prompt wifi-log=online"))
    if "--gateway" in sys.argv:
        cfg.write_text(cfg.read_text().replace("wifi-log=online", "wifi-gateway=pair"))
        pack(tmp, "gateway")
        gateway = cfg.read_text()
        for name, flag in [("failures", "fixture-failures"), ("lease", "fixture-short-lease")]:
            cfg.write_text(gateway.replace("wifi-gateway=pair", "wifi-gateway=pair " + flag))
            pack(tmp, name)
        return
    pack(tmp, "missing")
    (root/"kui-log.vault").write_bytes(record)
    cfg.write_text(cfg.read_text().rstrip()+"\n    module_path: boot():/kui-log.vault\n")
    pack(tmp, "post")
    normal = cfg.read_text()
    cfg.write_text(normal.replace("wifi-log=online", "wifi-log=online fixture-retry"))
    pack(tmp, "retry")
    cfg.write_text(normal)
    (root/"kui-log.vault").write_bytes(bytes(len(record)))
    pack(tmp, "placeholder")
    (root/"kui-log.vault").write_bytes(b"!" * (2 * 1024 * 1024 + 1))
    pack(tmp, "oversized")
    (root/"kui-log.vault").write_bytes(b"!" + record[1:])
    pack(tmp, "damaged")


def pack(tmp, name):
    root = tmp/"root"
    subprocess.run(["xorriso","-as","mkisofs","-R","-r","-J","-b","boot/limine/limine-bios-cd.bin",
                    "-no-emul-boot","-boot-load-size","4","-boot-info-table",root,"-o",tmp/(name+".iso")],
                   check=True, stderr=subprocess.PIPE)


def type_hidden(tmp, phrase, retry=False, monid=False):
    # Drive the real pre-DMA keyboard code. No input is embedded in the ISO,
    # passed on a process command line, or echoed to a test log.
    with socket.socket(socket.AF_UNIX) as monitor:
        prompts = [
            (b"F2 confirms", ["f2"]),
            (b"type the SSID", list("fixture") + ["ret"]),
            (b"type passphrase (", list("testinput") + ["ret"]),
            (b"retype passphrase", list("testinput") + ["ret"]),
        ]
        if phrase and monid:
            prompts.extend([(b"Type /monid", ["slash", *"monid", "ret"]),
                            (b"unlock Monid vault", [*phrase, "ret"])])
        elif phrase:
            prompts.append((b"Unlock lab vault", list(phrase) + ["ret"]))
        if retry:
            prompts.extend([(b"F2 retries", ["f2"]), *prompts[2:4]])
        seen = {}
        for prompt, keys in prompts:
            seen[prompt] = seen.get(prompt, 0) + 1
            for _ in range(200):
                if (tmp/"tls.log").is_file() and (tmp/"tls.log").read_bytes().count(prompt) >= seen[prompt]:
                    break
                time.sleep(.04)
            else:
                raise RuntimeError("missing hidden input prompt")
            if prompt == b"F2 confirms":
                monitor.connect(str(tmp/"keys"))
            for key in keys:
                monitor.sendall(f"sendkey {key} 30\n".encode())
                time.sleep(.085)


def pages_status(directory, headers, body, secret):
    # Optional cross-repo contract check. Only ephemeral fixture data passes
    # through stdin. Keep bearer headers out of process arguments and errors.
    handler = """
    import { onRequest } from './functions/api/lab-logs.js';
    import { readFileSync } from 'node:fs';
    const {headers, body, secret} = JSON.parse(readFileSync(0, 'utf8'));
    const kv = new Map();
    const env = {KUI_LOG_TOKEN:secret, KUI_PAIR:{
      async put(k,v){ kv.set(k,v) },
      async list(){ return {list_complete:true,keys:[...kv.keys()].map(name=>({name}))} },
      async get(k){ return JSON.parse(kv.get(k)) }
    }};
    const url = 'https://kernelui.pages.dev/api/lab-logs';
    const request = new Request(url, {method:'POST',headers,body});
    const response = await onRequest({request,env});
    if (response.status === 201) {
      const get = new Request(url+'?limit=1',{headers:{Authorization:headers.Authorization}});
      const rows = await (await onRequest({request:get,env})).json();
      if (rows.length !== 1 || rows[0].log !== body || rows[0].build !== headers['X-Kui-Build'])
        throw Error('log retrieval failed');
    } else if (kv.size) throw Error('unauthorized write');
    console.log(JSON.stringify([response.status,await response.text()]));
    """
    data = {"headers": {k.decode(): v.decode() for k, v in headers.items()},
            "body": body.decode(), "secret": secret}
    return json.loads(subprocess.check_output(["node", "--experimental-default-type=module",
                "--input-type=module", "-e", handler], text=True, input=json.dumps(data),
                cwd=directory, timeout=5))


INVALID_VAULT = ("damaged", "oversized")
NO_CONNECTION = ("missing", "placeholder", *INVALID_VAULT)


def serve(server, tmp, host, received, status, credential, build, phrase):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(tmp/(host+".pem"), tmp/(host+".key"))
    if status in NO_CONNECTION:
        type_hidden(tmp, "")
        return
    if credential:
        type_hidden(tmp, phrase, retry=status == 201)
    response = ""
    conn, _ = server.accept()
    conn.settimeout(10)
    try:
        with conn, ctx.wrap_socket(conn, server_side=True) as tls:
            data = b""
            while b"\r\n\r\n" not in data:
                part = tls.recv(2048)
                assert part and len(data) < 4096
                data += part
            if credential:
                head, body = data.split(b"\r\n\r\n", 1)
                assert head.startswith(b"POST /api/lab-logs HTTP/1.1\r\n")
                headers = dict(line.split(b": ", 1) for line in head.split(b"\r\n")[1:])
                assert headers[b"Host"] == b"kernelui.pages.dev"
                assert headers[b"Content-Type"] == b"text/plain"
                assert headers[b"Authorization"] == b"Bearer " + credential.encode()
                assert headers[b"X-Kui-Build"] == build.encode()
                size = int(headers[b"Content-Length"])
                assert 0 < size <= 61440
                while len(body) < size:
                    chunk = tls.recv(2048)
                    assert chunk
                    body += chunk
                assert len(body) == size and b"CCMP RX DHCP ACK verified" in body
                assert b"wifi: lab boot uses RAM home only" in body
                assert b"[redacted]" in body
                assert all(x not in body for x in (b"simulated M3 timeout", b"handshake stopped",
                                                   b"F2 confirms", b"F2 retries", b"input hidden"))
                assert all(x not in body for x in [credential.encode(), b"testinput", b"private-canary"])
                if status in ("short-headers", "short-body"):
                    received.append(status)
                    if status == "short-headers":
                        tls.sendall(b"HTTP/1.1 201 Created\r\nX-Trace: cut\r\n")
                    else:
                        tls.sendall(b'HTTP/1.1 401 Unauthorized\r\nContent-Length: 20\r\n\r\n{"error":401}')
                    return
                if status == 502:
                    response = "Bearer " + credential
                elif directory := os.getenv("KUI_PAGES_DIR"):
                    secret = credential if status == 201 else secrets.token_hex(16)
                    status, response = pages_status(directory, headers, body, secret)
                elif status == 201:
                    response = '{"timestamp":"2026-12-15T00:00:00.000Z","build":"' + build + '"}'
                else:
                    response = '{"error":401}'
            else:
                assert data.startswith(b"HEAD / HTTP/1.1\r\nHost: kernelui.pages.dev\r\n")
            received.append(status)
            if status == 401:
                payload = response.encode()+b"\n"+credential.encode()
                raw = b"4\r\n" + payload[:4] + b"\r\n" + f"{len(payload)-4:x}\r\n".encode() + payload[4:] + b"\r\n0\r\n\r\n"
                framing = "Transfer-Encoding: chunked"
            else:
                raw = response.encode()
                framing = f"Content-Length: {len(raw)}"
            if status == 201:
                tls.sendall(b"HTTP/1.1 103 Early Hints\r\nLink: </file>\r\n\r\n")
            tls.sendall(f"HTTP/1.1 {status} Fixture\r\n{framing}\r\nConnection: close\r\n\r\n".encode()+raw)
    except (ssl.SSLError, ConnectionError):
        received.append(None)


def main():
    with tempfile.TemporaryDirectory() as folder, socket.socket() as server:
        pages(Path(folder), server)


def pages(tmp, server):
    (tmp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    server.bind(("127.0.0.1", 0))
    server.listen(1)
    server.settimeout(22)
    build = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    if "--gateway" in sys.argv:
        image(tmp, server.getsockname()[1], build, b"")
        runpy.run_path("scripts/wifi-gateway-fixture.py")["check"](tmp, server, boot)
        sys.exit(0)
    provision = runpy.run_path("scripts/setup-lab-log.py")
    provision["build"]()
    token = secrets.token_hex(16)
    phrase = secrets.token_hex(8)
    record = provision["seal"](token.encode(), phrase.encode())
    assert token.encode() not in record and phrase.encode() not in record
    image(tmp, server.getsockname()[1], build, record)
    for host, status, expected in [
        ("kernelui.pages.dev", 204, "HTTPS HEAD kernelui.pages.dev HTTP 204"),
        ("wrong.test", None, None),
        ("kernelui.pages.dev", 201, "online upload accepted (HTTP 201)"),
        ("kernelui.pages.dev", 401, 'ERROR upload authentication failed (HTTP 401) {"error":401}'),
        ("kernelui.pages.dev", 502, "ERROR upload failed (HTTP 502) [response unavailable or redacted]"),
        ("kernelui.pages.dev", "short-headers", "lab-log: ERROR upload failed:"),
        ("kernelui.pages.dev", "short-body", "HTTP 401) [response unavailable or redacted]"),
        ("kernelui.pages.dev", "damaged", "invalid lab vault format"),
        ("kernelui.pages.dev", "oversized", "invalid lab vault format"),
        ("kernelui.pages.dev", "placeholder", "lab-log: ERROR no stored token, upload skipped"),
        ("kernelui.pages.dev", "missing", "lab-log: ERROR no stored token, upload skipped"),
    ]:
        received = []
        credential = token if status in (201, 401, 502, "short-headers", "short-body") else ""
        (tmp/"tls.log").unlink(missing_ok=True)
        (tmp/"keys").unlink(missing_ok=True)
        thread = threading.Thread(target=serve, args=(server,tmp,host,received,status,credential,build,phrase),daemon=True)
        thread.start()
        iso = "retry.iso" if status == 201 else "post.iso" if credential else "lab.iso"
        if status in NO_CONNECTION:
            iso = f"{status}.iso"
        with boot(tmp, "tls", captures=tmp, boot_iso=tmp/iso,
                  devices=("-netdev","user,id=test","-device","virtio-net-pci,netdev=test,disable-legacy=on",
                           "-monitor",f"unix:{tmp/'keys'},server=on,wait=off")):
            log = (tmp/"tls.log").read_text()
            thread.join(2)
            assert token not in log and phrase not in log
            assert "testinput" not in log and "private-canary" not in log
            assert "[home] RAM only" in log and "lab-log: discovery" not in log
            if status in NO_CONNECTION:
                import select
                assert not select.select([server], [], [], 0)[0]
                assert log.count(expected) == 1 and "Unlock lab vault" not in log
                if status in INVALID_VAULT:
                    assert "no stored token" not in log and "DHCP ACK" not in log
            else:
                assert received == [status]
            if status == 201:
                assert "simulated M3 timeout" in log and "handshake stopped, DMA off" in log
                assert "F2 retries" in log and log.count("Unlock lab vault") == 1
                assert "lab-log: ERROR" not in log
                assert '(HTTP 201) {"timestamp":"' in log and '"build":"'+build+'"}' in log
            if status == "short-headers":
                assert "upload accepted" not in log and "HTTP 201" not in log
            if expected:
                assert expected in log
            else:
                assert "HTTP 204" not in log
            print(host, status, "passed", flush=True)


if __name__ == "__main__":
    main()
