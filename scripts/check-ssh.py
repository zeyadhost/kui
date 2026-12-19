#!/usr/bin/env python3
"""Boot the production ISO, start Dropbear, and drive it with the host's
real OpenSSH client through QEMU user-mode hostfwd. Hermetic: no network
beyond loopback. Verifies public-key login, command execution, sequential
sessions, interactive PTY (including Ctrl-C and Ctrl-D), scp file transfer,
host-key persistence across reboot, and rejection of an unauthorized key."""
import hashlib
import os
import pty
import runpy
import select
import socket
import subprocess
import tempfile
import time
from contextlib import chdir
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
build_data_iso = runpy.run_path("scripts/make-data.py")["build_data_iso"]
out = Path("build/ssh").resolve()
out.mkdir(exist_ok=True)

HOST_KEY = "/home/.ssh/dropbear_ed25519_host_key"
SERVER = f"dropbear -p 10.0.2.15:22 -r {HOST_KEY}"
DEST = "kui@127.0.0.1"


def type_line(keys, text):
    codes = {" ": "spc", "-": "minus", "_": "shift+minus", "/": "slash",
             ".": "dot", ":": "shift+semicolon", ">": "shift+dot"}
    keys(*(codes.get(ch, ch) for ch in text), "ret")
    time.sleep(.3)


def options(port, key, *, first=False):
    # Pin the same guest across two ephemeral forwarded ports. Neither the
    # user's SSH configuration nor their agent should affect the result.
    return ["-F", "/dev/null", "-i", str(key), "-o", f"Port={port}",
            "-o", "HostKeyAlias=kui-test", "-o", "HostKeyAlgorithms=ssh-ed25519",
            "-o", "StrictHostKeyChecking=" + ("accept-new" if first else "yes"),
            "-o", "UserKnownHostsFile=known_hosts", "-o", "GlobalKnownHostsFile=/dev/null",
            "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "-o", "IdentitiesOnly=yes",
            "-o", "IdentityAgent=none", "-o", "PreferredAuthentications=publickey"]


def ssh_cmd(port, key, *args, timeout=20, first=False):
    cmd = ["ssh", *options(port, key, first=first), DEST, *args]
    return subprocess.run(cmd, capture_output=True, timeout=timeout, stdin=subprocess.DEVNULL, check=False)


def scp(port, key, src, dst, timeout=30):
    cmd = ["scp", "-O", *options(port, key), str(src), str(dst)]
    return subprocess.run(cmd, capture_output=True, timeout=timeout, check=False)


def wait_banner(port, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", port), 3) as s:
                s.settimeout(3)
                with s.makefile("rb") as stream:
                    data = stream.readline(256)
                if data.strip() == b"SSH-2.0-dropbear_2026.95":
                    return data.strip()
        except OSError:
            pass
        time.sleep(.4)
    return None


class Interactive:
    """Drive the real ssh client attached to a host pty."""
    def __init__(self, port, key):
        self.master, slave = pty.openpty()
        self.proc = subprocess.Popen(
            ["ssh", "-tt", *options(port, key), DEST],
            env={**os.environ, "TERM": "xterm"},
            stdin=slave, stdout=slave, stderr=slave, close_fds=True)
        os.close(slave)
        self.transcript = b""

    def pump(self, timeout):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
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
        end = time.monotonic() + timeout
        while time.monotonic() < end:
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
            self.proc.wait()


def fingerprint():
    line = subprocess.check_output(["ssh-keygen", "-lf", "known_hosts"], text=True)
    assert "(ED25519)" in line, line
    return line.split()[1]


def boot_devices(disk, port):
    return ("-netdev", f"user,id=nic,restrict=on,hostfwd=tcp:127.0.0.1:{port}-:22",
            "-device", "virtio-net-pci,netdev=nic,disable-legacy=on",
            "-drive", f"file={disk},if=none,id=home,format=raw",
            "-device", "virtio-blk-pci,drive=home")


def fresh_port():
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        return reserve.getsockname()[1]


def main():
    with tempfile.TemporaryDirectory() as tmp, chdir(tmp):
        temp = Path(tmp)
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "client_key"], check=True)
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "wrong_key"], check=True)
        data = temp / "public.iso"
        build_data_iso(data, [Path("client_key.pub")])
        disk = temp / "home"
        prepare(disk, 8 * 1024 ** 2)
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        port = fresh_port()
        print(f"forwarded 127.0.0.1:{port} -> guest :22", flush=True)

        # -------- boot 1: full feature matrix --------
        with boot(temp, "ssh-first", data, captures=out, delay=.085,
                  devices=boot_devices(disk, port)) as (keys, snap):
            keys("f3")
            time.sleep(.6)
            type_line(keys, "mkdir /home/.ssh")
            type_line(keys, "chmod 700 /home/.ssh")
            type_line(keys, "cat /data/client_key.pub > /home/.ssh/authorized_keys")
            type_line(keys, "chmod 600 /home/.ssh/authorized_keys")
            type_line(keys, f"dropbearkey -t ed25519 -f {HOST_KEY}")
            time.sleep(1)
            type_line(keys, "sync")
            type_line(keys, SERVER)
            time.sleep(2)
            snap("started")
            banner = wait_banner(port, 30)
            assert banner, "no SSH banner on forwarded port"
            print("banner:", banner.decode(), flush=True)

            # Unauthorized key must be rejected.
            bad = ssh_cmd(port, "wrong_key", "echo should-not-run", timeout=15, first=True)
            assert bad.returncode == 255 and not bad.stdout and b"Permission denied (publickey)" in bad.stderr, bad
            print("unauthorized key rejected (publickey only)", flush=True)

            # Non-interactive command, then sequential sessions.
            r = ssh_cmd(port, "client_key", "echo ssh-command-ok", timeout=15)
            assert r.returncode == 0 and r.stdout == b"ssh-command-ok\n", (r.returncode, r.stdout, r.stderr)
            print("non-interactive command ok", flush=True)
            r = ssh_cmd(port, "client_key", f"ls -l {HOST_KEY}")
            assert r.returncode == 0 and r.stdout.startswith(b"-rw------- "), r
            print("host key mode 0600", flush=True)
            for i in range(3):
                r = ssh_cmd(port, "client_key", f"echo seq{i}", timeout=15)
                assert r.returncode == 0 and r.stdout == f"seq{i}\n".encode(), (i, r.returncode, r.stdout, r.stderr)
            print("sequential sessions ok", flush=True)

            # Interactive PTY: shell output, Ctrl-C interrupt, Ctrl-D logout.
            sess = Interactive(port, "client_key")
            try:
                assert sess.expect(b"$ ", 20), sess.transcript[-400:]
                sess.send(b"echo vty'42'\n")
                assert sess.expect(b"vty42", 10), sess.transcript[-400:]
                print("interactive shell output ok", flush=True)
                sess.send(b"sleep 30\n")
                time.sleep(1.5)
                sess.send(b"\x03")
                time.sleep(1.0)
                sess.send(b"echo cc$?\n")
                assert sess.expect(b"cc130", 10), sess.transcript[-500:]
                print("Ctrl-C interrupt ok", flush=True)
                sess.send(b"\x04")
                assert sess.proc.wait(timeout=10) == 0, sess.transcript[-400:]
                print("Ctrl-D logout ok", flush=True)
            finally:
                sess.close()

            # scp upload + download round trip.
            payload = bytes((i * 7 + 13) % 256 for i in range(20000))
            Path("up.bin").write_bytes(payload)
            r = scp(port, "client_key", "up.bin", "kui@127.0.0.1:/home/up.bin")
            assert r.returncode == 0, (r.returncode, r.stderr)
            r = ssh_cmd(port, "client_key", "sha256sum /home/up.bin", timeout=15)
            print("uploaded sha:", r.stdout, flush=True)
            want = hashlib.sha256(payload).hexdigest().encode()
            assert r.returncode == 0 and r.stdout.split()[0] == want, (r, want)
            r = scp(port, "client_key", "kui@127.0.0.1:/home/up.bin", "down.bin")
            assert r.returncode == 0, (r.returncode, r.stderr)
            assert Path("down.bin").read_bytes() == payload
            print("scp round trip ok", flush=True)

            fp1 = fingerprint()
            assert fp1, "no ed25519 fingerprint in known_hosts"
            print("host key fingerprint:", fp1, flush=True)
            type_line(keys, "sync")
            time.sleep(2)

        # -------- boot 2: same disk, strict host key check --------
        port2 = fresh_port()
        with boot(temp, "ssh-second", captures=out, delay=.085,
                  devices=boot_devices(disk, port2)) as (keys, snap):
            keys("f3")
            time.sleep(.6)
            type_line(keys, SERVER)
            time.sleep(2)
            banner = wait_banner(port2, 30)
            assert banner, "no SSH banner on second boot"
            r = ssh_cmd(port2, "client_key", "echo second-boot-ok", timeout=15)
            assert r.returncode == 0 and r.stdout == b"second-boot-ok\n", (r.returncode, r.stdout, r.stderr)
            r = ssh_cmd(port2, "client_key", f"ls -l {HOST_KEY}")
            assert r.returncode == 0 and r.stdout.startswith(b"-rw------- "), r
            fp2 = fingerprint()
            assert fp2 == fp1, (fp1, fp2)
            print("host key persisted across reboot:", fp2, flush=True)
            snap("second")

    print("check-ssh: all checks passed", flush=True)

if __name__ == "__main__":
    main()
