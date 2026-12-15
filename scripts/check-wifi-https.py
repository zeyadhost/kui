"""Boot the lab HTTPS client over a disposable virtio link and a local CA."""
from pathlib import Path
import runpy
import shutil
import socket
import ssl
import subprocess
import tempfile
import threading

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
# Replace the absent-device exit only in a temporary kernel. Emulate the
# resolver at the Ethernet boundary. ARP, TCP and TLS run in the guest.
fixture = """
use crate::drivers::virtio_net as nic;
use alloc::vec::Vec;
struct TestLink(Vec<u8>);
impl https::Link for TestLink {
    fn send(&mut self, f:&[u8])->Result<()> {
        if f.len()>54 && f[12..14]==[8,0] && f[23]==17 && f[36..38]==[0,53] {
            let mut ans=f[42..].to_vec();
            ans[2..4].copy_from_slice(&[0x81,0x80]);
            ans[6..8].copy_from_slice(&[0,1]);
            ans.extend([192,12,0,1,0,1,0,0,0,30,0,4,10,0,2,2]);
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
let lease=ipv4::DhcpMessage {xid:1,msg_type:5,yiaddr:[10,0,2,15],subnet_mask:[255,255,255,0],
    server_id:[10,0,2,2],router:[10,0,2,2],dns:[10,0,2,2]};
let result=https::check(&mut TestLink(Vec::new()),mac,lease,&mut |s|output(s,None));
if let Err(e)=result {output(e,None);}
"""


def certs(tmp):
    def openssl(*args):
        return subprocess.check_output(["openssl", *args], cwd=tmp, stderr=subprocess.PIPE)
    openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
            "-x509", "-nodes", "-days", "2", "-subj", "/CN=fixture CA",
            "-keyout", "ca.key", "-out", "ca.pem", "-addext", "basicConstraints=critical,CA:TRUE")
    for host in ("kernelui.pages.dev", "wrong.test"):
        openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                "-nodes", "-subj", f"/CN={host}", "-keyout", host+".key", "-out", "site.csr")
        (tmp/"ext").write_text(f"subjectAltName=DNS:{host}\nbasicConstraints=CA:FALSE\n")
        openssl("x509", "-req", "-in", "site.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
                "-CAcreateserial", "-days", "2", "-out", host+".pem", "-extfile", "ext")
    ca = openssl("x509", "-in", "ca.pem", "-outform", "DER")
    return len(ca).to_bytes(2, "little") + ca


def image(tmp, port):
    kernel = tmp/"kernel"
    shutil.copytree("kernel", kernel, ignore=shutil.ignore_patterns("target"))
    for name in ("assets", "openui-core", "userspace"):
        (tmp/name).symlink_to(Path(name).resolve())
    tls = tmp/"build/lab-tls"
    tls.mkdir(parents=True)
    shutil.copyfile("build/lab-tls/liblabtls.a", tls/"liblabtls.a")
    (tls/"roots.der").write_bytes(certs(tmp))
    with (kernel/"Cargo.toml").open("a") as f:
        f.write("\n[workspace]\n")
    for name, marker, new in [
        ("mod.rs", 'output("wifi: 8086:24f3 absent, skipped", None);', fixture),
        ("https.rs", "(addr, 443)", f"(addr, {port})"),
    ]:
        p = kernel/"src/drivers/iwl8260"/name
        s = p.read_text()
        assert s.count(marker) == 1
        p.write_text(s.replace(marker, new))
    subprocess.run(["cargo", "build", "--release", "--locked", "--features", "lab-https"],
                   cwd=kernel, check=True)
    root = tmp/"root"
    shutil.copytree("build/wifi-root", root)
    shutil.copyfile(kernel/"target/x86_64-unknown-none/release/kui-kernel", root/"boot/kui-kernel")
    cfg = root/"boot/limine/limine.conf"
    cfg.write_text("timeout: 0\n\n/kui (8260 probe)" + cfg.read_text().split("/kui (8260 probe)")[1])
    subprocess.run(["xorriso","-as","mkisofs","-R","-r","-J","-b","boot/limine/limine-bios-cd.bin",
                    "-no-emul-boot","-boot-load-size","4","-boot-info-table",root,"-o",tmp/"lab.iso"],
                   check=True, stderr=subprocess.PIPE)


def serve(server, tmp, host, received):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(tmp/(host+".pem"), tmp/(host+".key"))
    conn, _ = server.accept()
    conn.settimeout(10)
    try:
        with conn, ctx.wrap_socket(conn, server_side=True) as tls:
            data = b""
            while b"\r\n\r\n" not in data:
                part = tls.recv(2048)
                assert part and len(data) < 4096
                data += part
            received.append(data)
            tls.sendall(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
    except (ssl.SSLError, ConnectionError):
        received.append(None)


with tempfile.TemporaryDirectory() as folder, socket.socket() as server:
    tmp = Path(folder)
    (tmp/"state").write_bytes(b"kui-widget-state-v1\n".ljust(262144,b"\0"))
    server.bind(("127.0.0.1", 0))
    server.listen(1)
    server.settimeout(22)
    image(tmp, server.getsockname()[1])
    for host in ("kernelui.pages.dev", "wrong.test"):
        received = []
        thread = threading.Thread(target=serve, args=(server,tmp,host,received),daemon=True)
        thread.start()
        with boot(tmp, "tls", captures=tmp, boot_iso=tmp/"lab.iso",
                  devices=("-netdev","user,id=test","-device","virtio-net-pci,netdev=test,disable-legacy=on")):
            log = (tmp/"tls.log").read_text()
            thread.join(2)
            if host == "wrong.test":
                assert received == [None] and "HTTP 204" not in log, log[-1400:]
            else:
                assert "HTTPS HEAD kernelui.pages.dev HTTP 204" in log, log[-1400:]
                assert received[0].startswith(b"HEAD / HTTP/1.1\r\nHost: kernelui.pages.dev\r\n")
            print(host, "passed")
