#!/usr/bin/env python3
"""Boot the production ISO, start Dropbear, and drive it with the host's
real OpenSSH client through QEMU user-mode hostfwd. Hermetic: no network
beyond loopback. Verifies public-key login, command execution, sequential
sessions, interactive PTY (including Ctrl-C and Ctrl-D), scp file transfer,
host-key persistence across reboot, and rejection of an unauthorized key."""
import os
from pathlib import Path
import pty
import runpy
import select
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
out = Path("build/ssh").resolve()
out.mkdir(exist_ok=True)

QCODE = {
    " ": "spc", "-": "minus", "_": "shift+minus", "/": "slash", ".": "dot",
    "=": "equal", ":": "shift+semicolon", ";": "semicolon", ",": "comma",
    "'": "apostrophe", '"': "shift+apostrophe", "$": "shift+4", "(": "shift+9",
    ")": "shift+0", "|": "shift+backslash", ">": "shift+dot", "<": "shift+comma",
    "*": "shift+8", "?": "shift+slash", "+": "shift+equal", "!": "shift+1",
    "&": "shift+7",
}

def text_keys(text):
    codes = []
    for ch in text:
        if ch.isalpha() and ch.isupper():
            codes.append("shift+" + ch.lower())
        elif ch.isalnum():
            codes.append(ch)
        elif ch == "@":
            codes.append("shift+2")
        elif ch in QCODE:
            codes.append(QCODE[ch])
        else:
            raise ValueError(f"no qcode for {ch!r}")
    return codes

def type_line(keys, text):
    keys(*text_keys(text), "ret")

def ssh_cmd(port, key, *args, timeout=20, strict=False):
    cmd = ["ssh", "-i", str(key), "-p", str(port),
           "-o", f"StrictHostKeyChecking={'yes' if strict else 'accept-new'}",
           "-o", "UserKnownHostsFile=known_hosts",
           "-o", "BatchMode=yes",
           "-o", "ConnectTimeout=8",
           "-o", "PreferredAuthentications=publickey",
           f"kui@127.0.0.1", *args]
    return subprocess.run(cmd, capture_output=True, timeout=timeout)

def scp(port, key, src, dst, timeout=30):
    cmd = ["scp", "-O", "-i", str(key), "-P", str(port),
           "-o", "StrictHostKeyChecking=accept-new",
           "-o", "UserKnownHostsFile=known_hosts",
           "-o", "BatchMode=yes", str(src), str(dst)]
    return subprocess.run(cmd, capture_output=True, timeout=timeout)

def wait_banner(port, seconds):
    deadline = time.time() + seconds
    while time.time() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), 3) as s:
                s.settimeout(3)
                data = s.recv(64)
                if data.startswith(b"SSH-2.0-dropbear"):
                    return data.strip()
        except OSError:
            pass
        time.sleep(.4)
    return None

def inject(disk, records):
    payload = b""
    for path, mode, data in records:
        p = path.encode()
        payload += struct.pack("<5I", mode, 1000, 1000, len(p), len(data)) + p + data
    header = struct.pack("<8sQI", b"KUIHOME1", 1, len(payload))
    with disk.open("r+b") as f:
        f.seek(disk.stat().st_size // 2)
        f.write((header + struct.pack("<I", zlib.crc32(header + payload))).ljust(512, b"\0") + payload)

class Interactive:
    """Drive the real ssh client attached to a host pty."""
    def __init__(self, port, key):
        self.master, slave = pty.openpty()
        self.proc = subprocess.Popen(
            ["ssh", "-tt", "-i", str(key), "-p", str(port),
             "-o", "StrictHostKeyChecking=accept-new",
             "-o", "UserKnownHostsFile=known_hosts",
             "-o", "BatchMode=yes",
             "-o", "PreferredAuthentications=publickey",
             "kui@127.0.0.1"],
            stdin=slave, stdout=slave, stderr=slave, close_fds=True)
        os.close(slave)
        self.transcript = b""

    def pump(self, timeout):
        end = time.time() + timeout
        while time.time() < end:
            r, _, _ = select.select([self.master], [], [], 0.4)
            if not r:
                continue
            try:
                data = os.read(self.master, 4096)
            except OSError:
                return False
            if not data:
                return False
            self.transcript += data
        return True

    def expect(self, token, timeout):
        end = time.time() + timeout
        while time.time() < end:
            if token in self.transcript:
                return True
            if not self.pump(0.5):
                break
        return token in self.transcript

    def send(self, data):
        os.write(self.master, data)

    def close(self):
        try:
            os.close(self.master)
        except OSError:
            pass
        self.proc.terminate()
        try:
            self.proc.wait(3)
        except subprocess.TimeoutExpired:
            self.proc.kill()

def fingerprint():
    for line in Path("known_hosts").read_text().splitlines():
        if line.strip() and not line.startswith("|"):
            parts = line.split()
            if len(parts) >= 3 and parts[1].startswith("ssh-ed25519"):
                key = subprocess.run(["ssh-keygen", "-lf", "known_hosts"],
                                     capture_output=True, text=True)
                for entry in key.stdout.splitlines():
                    if "ED25519" in entry:
                        return entry.split()[1] if len(entry.split()) > 1 else entry
    return None

def boot_devices(disk, port):
    return ("-netdev", f"user,id=nic,hostfwd=tcp:127.0.0.1:{port}-:22",
            "-device", "virtio-net-pci,netdev=nic,disable-legacy=on",
            "-drive", f"file={disk},if=none,id=home,format=raw",
            "-device", "virtio-blk-pci,drive=home")

def fresh_port():
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        return reserve.getsockname()[1]

def main():
    repo = Path.cwd()
    with tempfile.TemporaryDirectory() as tmp:
        temp = Path(tmp)
        os.chdir(temp)
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "client_key"], check=True)
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "wrong_key"], check=True)
        pubkey = Path("client_key.pub").read_text().strip()
        disk = temp / "home"
        prepare(disk, 8 * 1024 ** 2)
        inject(disk, [
            ("/home/.ssh", 0o40700, b""),
            ("/home/.ssh/authorized_keys", 0o100600, pubkey.encode() + b"\n"),
        ])
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        port = fresh_port()
        print(f"forwarded 127.0.0.1:{port} -> guest :22", flush=True)

        # -------- boot 1: full feature matrix --------
        with boot(temp, "ssh-first", captures=out, controls=True,
                  devices=boot_devices(disk, port)) as (keys, snap, rpc):
            keys("f3")
            time.sleep(.6)
            type_line(keys, "dropbearkey -t ed25519 -f /home/.ssh/dropbear_ed25519_host_key")
            time.sleep(3)
            type_line(keys, "dropbear")
            time.sleep(2)
            snap("started")
            banner = wait_banner(port, 30)
            assert banner, "no SSH banner on forwarded port"
            print("banner:", banner.decode(), flush=True)

            # Unauthorized key must be rejected.
            bad = ssh_cmd(port, "wrong_key", "echo should-not-run", timeout=15)
            assert bad.returncode != 0 and b"should-not-run" not in bad.stdout, (bad.returncode, bad.stdout)
            print("unauthorized key rejected:", bad.stderr.decode(errors="replace").strip().splitlines()[-1] if bad.stderr else "rc!=0", flush=True)

            # Non-interactive command, then sequential sessions.
            r = ssh_cmd(port, "client_key", "echo ssh-command-ok", timeout=15)
            assert r.returncode == 0 and r.stdout == b"ssh-command-ok\n", (r.returncode, r.stdout, r.stderr)
            print("non-interactive command ok", flush=True)
            for i in range(3):
                r = ssh_cmd(port, "client_key", f"echo seq{i}", timeout=15)
                assert r.returncode == 0 and r.stdout == f"seq{i}\n".encode(), (i, r.returncode, r.stdout, r.stderr)
            print("sequential sessions ok", flush=True)

            # Interactive PTY: shell output, Ctrl-C interrupt, Ctrl-D logout.
            sess = Interactive(port, "client_key")
            try:
                assert sess.expect(b"kui", 20), sess.transcript[-400:]
                sess.send(b"echo vty$((20+22))\n")
                assert sess.expect(b"vty42", 10), sess.transcript[-400:]
                print("interactive shell output ok", flush=True)
                sess.send(b"sleep 30\n")
                time.sleep(1.5)
                sess.send(b"\x03")
                time.sleep(1.0)
                sess.send(b"echo cc$((20+22))\n")
                assert sess.expect(b"cc42", 10), sess.transcript[-500:]
                print("Ctrl-C interrupt ok", flush=True)
                sess.send(b"\x04")
                exited = sess.expect(b"closed", 10) or sess.proc.poll() is not None
                time.sleep(2)
                assert exited or sess.proc.poll() is not None, sess.transcript[-400:]
                print("Ctrl-D logout ok", flush=True)
            finally:
                transcript = sess.transcript
                sess.close()
            Path("interactive-transcript.bin").write_bytes(transcript)

            # scp upload + download round trip.
            payload = bytes((i * 7 + 13) % 256 for i in range(20000))
            Path("up.bin").write_bytes(payload)
            r = scp(port, "client_key", "up.bin", "kui@127.0.0.1:/home/up.bin")
            assert r.returncode == 0, (r.returncode, r.stderr)
            r = ssh_cmd(port, "client_key", "sha256sum /home/up.bin", timeout=15)
            print("uploaded sha:", r.stdout, flush=True)
            import hashlib
            want = hashlib.sha256(payload).hexdigest().encode()
            assert r.stdout.split() and r.stdout.split()[0] == want, (r.stdout, want)
            r = scp(port, "client_key", "kui@127.0.0.1:/home/up.bin", "down.bin")
            assert r.returncode == 0, (r.returncode, r.stderr)
            assert Path("down.bin").read_bytes() == payload
            print("scp round trip ok", flush=True)

            fp1 = fingerprint()
            assert fp1, "no ed25519 fingerprint in known_hosts"
            print("host key fingerprint:", fp1, flush=True)
            type_line(keys, "sync")
            time.sleep(2)
        shutil.copy(disk, out / "home-debug.img")

        # -------- boot 2: same disk, strict host key check --------
        port2 = fresh_port()
        with boot(temp, "ssh-second", captures=out, controls=True,
                  devices=boot_devices(disk, port2)) as (keys, snap, rpc):
            keys("f3")
            time.sleep(.6)
            type_line(keys, "dropbear")
            time.sleep(2)
            banner = wait_banner(port2, 30)
            assert banner, "no SSH banner on second boot"
            r = ssh_cmd(port2, "client_key", "echo second-boot-ok", timeout=15, strict=True)
            assert r.returncode == 0 and r.stdout == b"second-boot-ok\n", (r.returncode, r.stdout, r.stderr)
            fp2 = fingerprint()
            assert fp2 == fp1, (fp1, fp2)
            print("host key persisted across reboot:", fp2, flush=True)
            snap("second")

    print("check-ssh: all checks passed", flush=True)

if __name__ == "__main__":
    main()
