"""Boot the dedicated self-test image without attaching any user disks."""
import os
import re
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path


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


def report_faults(log):
    # Locate guest faults in the unstripped binaries from this exact build.
    matches = re.findall(r"Ring-3 fault pid=\d+ vec=\d+ rip=(0x[0-9a-f]+)", log)
    for address in matches[-1:]:
        for binary in ("busybox-1.36.1/busybox_unstripped", "tcc-0.9.27/tcc"):
            path = Path("build/tools") / binary
            if path.is_file():
                start = int(address, 16)
                print(f"Candidate {binary} at {address}", flush=True)
                subprocess.run(["addr2line", "-f", "-e", path, address], check=False)
                subprocess.run(["objdump", "-d", f"--start-address={start}",
                                f"--stop-address={start + 32}", path], check=False)


# Stays open for the whole run: QEMU opens it as its home disk on every boot.
home = tempfile.NamedTemporaryFile()  # noqa: SIM115
home.write(b"kui-home-volume-v1\n")
home.seek(64)
home.write(b"kui-home-test-only\n")
home.truncate(4 * 1024 * 1024)
# Seed the older on-disk format and verify migration on both boots.
legacy = struct.pack("<5I", 0o100644, 1000, 1000, len(b"/home/legacy"), 2) + b"/home/legacyv1"
header = struct.pack("<8sQI", b"KUIHOME1", 2, len(legacy))
home.seek(512)
home.write((header + struct.pack("<I", zlib.crc32(header + legacy))).ljust(512, bytes(1)) + legacy)
home.flush()

for ram, cpus in [(128, 1), (1024, 4)]:
    if cpus > 1 and os.getenv("KUI_NO_ACPI"):
        continue
    kvm = not os.getenv("KUI_TCG") and os.access("/dev/kvm", os.R_OK | os.W_OK)
    accel = ["-enable-kvm", "-cpu", "host"] if kvm else ["-accel", "tcg", "-cpu", "max"]
    if os.getenv("KUI_NO_AVX"):
        accel = ["-accel", "tcg", "-cpu", "qemu64"]
    command = ["qemu-system-x86_64", *accel, "-display", "none", "-serial", "stdio",
               "-monitor", "none", "-nic", "none", "-no-reboot", "-m", str(ram),
               "-smp", str(cpus), "-cdrom", "build/kui-check.iso", "-boot", "order=d",
               "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]
    print(f"QEMU {ram} MiB, {cpus} vCPU", flush=True)
    torn = cpus == 1
    if os.getenv("KUI_NO_ACPI"):
        command += ["-machine", "acpi=off"]
    with tempfile.NamedTemporaryFile() as disk, tempfile.TemporaryDirectory() as tmp:
        data = Path(tmp) / "data.iso"
        nested = Path(tmp) / "nested"
        (nested / "src").mkdir(parents=True)
        (nested / "src/test").write_bytes(b"nested")
        (nested / "large").write_bytes(bytes(range(256)) * 1024)
        command += ["-drive", f"file={home.name},format=raw,if=none,id=home",
                    "-device", "virtio-blk-pci,drive=home"]
        blob = Path(tmp) / "sample.bin"
        blob.write_bytes(b"B\0" * 4096 + b"\n")
        subprocess.run([sys.executable, "scripts/make-data.py", str(data),
                        "--include", str(blob), "--include", str(nested)], check=True)
        if cpus == 1:
            command += ["-drive", f"file={data},format=raw,if=none,id=data,readonly=on,media=cdrom",
                        "-device", "ide-cd,drive=data,bus=ide.0,unit=0"]
        else:
            command += ["-drive", f"file={data},format=raw,if=none,id=data,readonly=on",
                        "-device", "virtio-blk-pci,drive=data,disable-legacy=on"]
        journal(disk, torn)
        command += ["-drive", f"file={disk.name},format=raw,if=none,id=state",
                    "-device", "ide-hd,drive=state,bus=ide.0,unit=1,serial=kui-widget-state"]
        try:
            run = subprocess.run(command, stdout=subprocess.PIPE, timeout=60, check=False)
        except subprocess.TimeoutExpired as error:
            log = (error.stdout or b"").decode(errors="replace")
            report_faults(log)
            raise SystemExit(log + "\nKernel timeout")
    log = run.stdout.decode(errors="replace")
    route = "PIC" if os.getenv("KUI_NO_ACPI") else "I/O APIC"
    if f"timer: 8254 PIT via {route} at " not in log:
        raise SystemExit(log + f"\nExpected timer route {route}")
    print(f"Timer via {route}")
    frames = re.search(r"KUI_TEST frames=(\d+)", log)
    if (run.returncode != 33 or "KUI_TEST PASS" not in log or
            f"KUI_TEST home=ok reboot={str(cpus > 1).lower()}" not in log or
            "KUI_TEST nested_signals=ok local_vectors=ok fd63=ok" not in log or
            "KUI_TEST compiler=ok musl=ok pkg=ok" not in log or
            (os.getenv("KUI_NO_AVX") and "[fpu] FXSAVE + SSE" not in log) or
            "KUI_TEST tls=ok descriptors=ok pthreads=4 mutex=12000" not in log or
            "KUI_TEST compositor=ok restart=ok" not in log or
            (cpus>1 and "KUI_TEST linux_ap_preemption=ok" not in log) or
            "KUI_TEST ash=ok pipeline=ok redirect=ok" not in log or
            "KUI_TEST vfs=ok" not in log or
            (cpus > 1 and "KUI_TEST ap_fault=14" not in log) or
            f"KUI_TEST workers=256 native_ap_cores={cpus-1}" not in log or
            "KUI_TEST supervisor=ok queues=ok" not in log or
            "KUI_TEST lazy=512 cow=ok heap=3072 pressure=ok" not in log or
            "KUI_TEST lifecycle=ok rounds=8 x87=ok sse2=ok" not in log or
            f"KUI_TEST elf=320 linux_ap_cores={cpus-1}" not in log or
            "KUI_TEST local_dso=ok" not in log or
            "KUI_TEST dynamic=ok" not in log or
            f"KUI_TEST smp_workers={cpus-1}" not in log or
            "KUI_TEST ipc=ok" not in log or
            "KUI_TEST tty=ok" not in log or
            "KUI_TEST shell=ok" not in log or
            f"KUI_TEST app_generation={7 if torn else 8}\n" not in log.replace("\r", "") or
            ("[APP] Ignoring incomplete or corrupt save in slot 1" in log) != torn or
            not frames or int(frames[1]) < ram * 128 or f"smp: {cpus}/{cpus}" not in log):
        raise SystemExit(log + f"\nKernel test failed (QEMU status {run.returncode})")
    print("\n".join(line for line in log.splitlines() if line.startswith(("KUI_TEST", "[fpu]"))))
