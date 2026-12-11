"""Boot the dedicated self-test image without attaching any user disks."""
import os
import re
import subprocess
import struct
import tempfile
import sys
from pathlib import Path
import zlib


def journal(disk, torn):
    disk.write(b"kui-widget-state-v1\n")
    disk.truncate(256 * 1024)
    for sector, generation in [(135, 7), (195, 8)]:
        payload = struct.pack("<IBB", generation, 0, 0)
        header = struct.pack("<8sII", b"KUIAPP01", generation, len(payload))
        disk.seek(sector * 512)
        disk.write(header + struct.pack("<I", zlib.crc32(header + payload)))
        # Simulate a committed header whose payload sector never reached disk.
        if not (torn and generation == 8):
            disk.seek((sector + 1) * 512)
            disk.write(payload)
    disk.flush()


for ram, cpus in [(128, 1), (1024, 4)]:
    kvm = not os.getenv("KUI_TCG") and os.access("/dev/kvm", os.R_OK | os.W_OK)
    accel = ["-enable-kvm", "-cpu", "host"] if kvm else ["-accel", "tcg", "-cpu", "max"]
    command = ["qemu-system-x86_64", *accel, "-display", "none", "-serial", "stdio",
               "-monitor", "none", "-nic", "none", "-no-reboot", "-m", str(ram),
               "-smp", str(cpus), "-cdrom", "build/kui-check.iso", "-boot", "order=d",
               "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]
    print(f"QEMU {ram} MiB, {cpus} vCPU", flush=True)
    torn = cpus == 1
    with tempfile.NamedTemporaryFile() as disk, tempfile.TemporaryDirectory() as tmp:
        data = Path(tmp) / "data.iso"
        blob = Path(tmp) / "sample.bin"
        blob.write_bytes(b"B\0" * 4096 + b"\n")
        subprocess.run([sys.executable, "scripts/make-data.py", str(data),
                        "--include", str(blob)], check=True)
        command += ["-drive", f"file={data},format=raw,if=none,id=data,readonly=on,media=cdrom",
                    "-device", "ide-cd,drive=data,bus=ide.0,unit=0,serial=kui-data"]
        journal(disk, torn)
        command += ["-drive", f"file={disk.name},format=raw,if=none,id=state",
                    "-device", "ide-hd,drive=state,bus=ide.0,unit=1,serial=kui-widget-state"]
        try:
            run = subprocess.run(command, stdout=subprocess.PIPE, timeout=60)
        except subprocess.TimeoutExpired as error:
            raise SystemExit((error.stdout or b"").decode(errors="replace") + "\nKernel timeout")
    log = run.stdout.decode(errors="replace")
    frames = re.search(r"KUI_TEST frames=(\d+)", log)
    if (run.returncode != 33 or "KUI_TEST PASS" not in log or
            "KUI_TEST vfs=ok" not in log or
            "KUI_TEST ipc=ok" not in log or
            f"KUI_TEST app_generation={7 if torn else 8}\n" not in log.replace("\r", "") or
            ("[APP] Ignoring incomplete or corrupt save in slot 1" in log) != torn or
            not frames or int(frames[1]) < ram * 128 or f"smp: {cpus}/{cpus}" not in log):
        raise SystemExit(log + f"\nKernel test failed (QEMU status {run.returncode})")
    print("\n".join(line for line in log.splitlines() if line.startswith("KUI_TEST")))
