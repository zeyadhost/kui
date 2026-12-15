#!/usr/bin/env python3
"""Exercise the real FAT image and USB stack with disposable KVM disks."""
import json
import os
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import tempfile
import time

builder = runpy.run_path("scripts/make-lab-usb.py")
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
OFFSET = builder["START"] * 512
SLOT = 65536
CANARIES = ["fixture name", "02:00:00:00:00:ab", "02-00-00-00-00-cd",
            "fixture-input", "fixture-nonce"]
TRACE = [
    "wifi: 8086:24f3 01:00.0 rev=3a BAR0=0x7c100000",
    "wifi: PCIe cap=0x40 DEVCAP=10000ec0 FLR=true",
    "wifi: image API 36.c8e8e144.0 SHA256 ok PHY=00330018",
    "wifi: INIT ALIVE cafe LMAC=36.c8e8e144 SCD=00817080",
    "wifi: REGULAR ALIVE cafe LMAC=36.c8e8e144 SCD=00817080",
    "wifi: scan complete, strongest channel=7 RSSI=-52 dBm",
    "wifi: assoc RX status=0 AID=1",
    "wifi: EAPOL M3 MIC verified",
    "wifi: IF=00089000 GP=0004000d RESET=00000000 INT=00000000",
    "wifi: probe stopped, DMA off",
]


def synthetic(temp, fixture=None):
    # Replace only the absent-device message in a disposable kernel source
    # tree. No synthetic command-line switch or test credentials ship.
    kernel = temp / "kernel"
    shutil.copytree("kernel", kernel, ignore=shutil.ignore_patterns("target"))
    for name in ("assets", "userspace", "openui-core"):
        (temp / name).symlink_to(Path(name).resolve(), target_is_directory=True)
    with (kernel / "Cargo.toml").open("a") as manifest:
        manifest.write("\n[workspace]\n")
    source = kernel / "src/drivers/iwl8260/mod.rs"
    marker = 'output("wifi: 8086:24f3 absent, skipped", None);'
    code = source.read_text()
    assert code.count(marker) == 1
    private = [f"wifi: SSID={CANARIES[0]} BSSID={CANARIES[1]}", f"i219: MAC {CANARIES[2]}",
               f"wifi: passphrase={CANARIES[3]}", f"wifi: SNonce={CANARIES[4]}"]
    calls = "\n".join(f"output({json.dumps(line)}, None);" for line in private + TRACE)
    source.write_text(code.replace(marker, fixture or calls))
    target = temp / "target"
    subprocess.run(["cargo", "build", "--locked", "--release", "--features", "wifi-probe",
                    "--target-dir", target], cwd=kernel, check=True,
                   env=dict(os.environ, KUI_BUILD_SHA="synthetic"))
    root = temp / "root"
    shutil.copytree("build/wifi-root", root)
    shutil.copyfile(target / "x86_64-unknown-none/release/kui-kernel", root / "boot/kui-kernel")
    return root


def boot(temp, image, home, readonly=False, removable=True, internal=None, second=None, late=False, observe=None):
    firmware = Path(os.getenv("OVMF_DIR", "/usr/share/edk2/x64"))
    nvram = temp / "vars.fd"
    shutil.copyfile(firmware / "OVMF_VARS.4m.fd", nvram)
    serial = temp / "serial.log"
    serial.write_bytes(b"")
    before = home.read_bytes()
    # Use io_uring for both boot backends. Under KVM the default threaded
    # backend intermittently timed out inside OVMF/Limine before entry.
    cmd = [
        "qemu-system-x86_64", "-machine", "q35,accel=kvm", "-cpu", "host", "-smp", "2",
        "-m", "1024M", "-display", "none", "-nic", "none", "-no-reboot", "-monitor", "stdio" if late or observe else "none",
        "-drive", f"if=pflash,format=raw,readonly=on,file={firmware}/OVMF_CODE.4m.fd",
        "-drive", f"if=pflash,format=raw,file={nvram}", "-serial", f"file:{serial}",
        "-device", "qemu-xhci,id=x",
        "-drive", f"file={home},format=raw,if=none,id=home", "-device", "virtio-blk-pci,drive=home",
    ]
    if internal:
        esp = internal.read_bytes()
        cmd += ["-drive", f"if=none,id=esp,aio=io_uring,format=raw,file={internal}",
                "-device", "virtio-blk-pci,drive=esp,bootindex=1"]
    if image:
        cmd += ["-drive", f"if=none,id=stick,aio=io_uring,format=raw,file={image}"
                + (",readonly=on" if readonly else "")]
        if not late:
            cmd += ["-device", "usb-storage,bus=x.0,drive=stick,removable=" + ("on" if removable else "off")]
    if second:
        cmd += ["-drive", f"if=none,id=extra,aio=io_uring,format=raw,file={second}",
                "-device", "usb-storage,bus=x.0,drive=extra,removable=on"]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as proc:
        try:
            deadline = time.monotonic() + 50
            while time.monotonic() < deadline and proc.poll() is None:
                trace = serial.read_bytes()
                if observe:
                    observe(proc.stdin, trace)
                if late and b"discovery 1/4 storage=0 no matching volume" in trace:
                    proc.stdin.write(b"device_add usb-storage,bus=x.0,drive=stick,removable=on\n")
                    proc.stdin.flush()
                    late = False
                if b"[wm] userspace compositor pid=" in trace:
                    break
                time.sleep(.1)
            else:
                raise AssertionError(serial.read_bytes()[-1600:])
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
    log = serial.read_text(errors="replace")
    assert "[home] RAM only" in log and "Saved files and vault stay offline" in log
    assert "[block] home=" not in log and home.read_bytes() == before
    if internal:
        assert internal.read_bytes() == esp
    print("\n".join(line for line in log.splitlines() if line.startswith("lab-log:")), flush=True)
    return log


def record(image, before, slot):
    data = image.read_bytes()
    fat = struct.unpack_from("<I", before, OFFSET + 36)[0]
    pos = OFFSET + (32 + 2 * fat + 1) * 512 + slot * SLOT
    assert before[:pos] == data[:pos] and before[pos+SLOT:] == data[pos+SLOT:]
    file = subprocess.check_output(["mtype", "-i", f"{image}@@{OFFSET}", "::/KUIBOOT.LOG"])
    raw = file[slot*SLOT:(slot+1)*SLOT]
    assert raw == data[pos:pos+SLOT]
    lines = raw.rstrip(b"\0").decode("ascii").splitlines()
    assert lines[0].startswith(f"--- kui boot {slot+1} build=") and "utc_unix=" in lines[0]
    assert lines[1].startswith("fb: ") and lines[-1] == "desktop: initializing"
    print(f"boot {slot+1}: {len(lines)} lines, other sectors and home unchanged", flush=True)
    return lines


def separate_usb(temp, internal, home):
    print("internal virtio boot without USB", flush=True)
    log = boot(temp, None, home, internal=internal)
    assert log.count("lab-log: discovery ") == 4
    assert TRACE[-1] in log and 'seeking FAT32 label="KUI-LOG"' in log
    assert "no USB mass storage identified" in log and "log export failed, no volume matched" in log

    # Nonbootable removable disk, unrelated first partition, FAT32 second.
    stick = temp / "carrier.img"
    fat = temp / "partition.img"
    data_part = temp / "data.img"
    with data_part.open("xb") as f:
        f.truncate(16 * 1024**2)
    subprocess.run(["mkfs.exfat", "-L", "COS_DATA", data_part], check=True)
    offset = 34816 * 512
    with stick.open("xb") as f:
        f.truncate(offset + 64 * 1024**2)
    subprocess.run(["sfdisk", "--quiet", stick], check=True, input=(
        b"label: dos\nstart=2048, size=32768, type=7\nstart=34816, type=c\n"))
    with fat.open("xb") as f:
        f.truncate(64 * 1024**2)
    subprocess.run(["mkfs.fat", "-F", "32", "-n", "KUI-LOG", fat], check=True)
    sentinel = temp / "KEEP.TXT"
    sentinel.write_bytes(b"unrelated data")
    subprocess.run(["mcopy", "-i", fat, sentinel, "::/"], check=True)
    with stick.open("r+b") as f, fat.open("rb") as source:
        f.seek(2048 * 512)
        with data_part.open("rb") as data_source:
            shutil.copyfileobj(data_source, f)
        f.seek(offset)
        shutil.copyfileobj(source, f)
    before = stick.read_bytes()
    print("damaged backup boot sector refuses export before any write", flush=True)
    bad = bytearray(before)
    backup = struct.unpack_from("<H", bad, offset + 50)[0]
    assert backup == 6
    bad[offset + backup * 512 + 11] ^= 1
    stick.write_bytes(bad)
    log = boot(temp, stick, home, internal=internal)
    assert "backup boot sector mismatch" in log and "KUIBOOT.LOG appended" not in log
    assert stick.read_bytes() == bad
    print("invalid signature retains raw entries and never writes", flush=True)
    bad = bytearray(before)
    bad[510:512] = bytes([0x12, 0x34])
    stick.write_bytes(bad)
    log = boot(temp, stick, home, internal=internal)
    assert "signature[510..512]=12 34 0x55AA=false" in log
    assert "LBA 1 EFI PART=false" in log and "partition table invalid" in log
    assert "MBR #2 boot=0x00 type=0x0c start=34816 sectors=131072" in log
    assert "no volume matched" in log and stick.read_bytes() == bad
    stick.write_bytes(before)
    print("mislabeled partition 2 beside an exFAT data volume", flush=True)
    subprocess.run(["mlabel", "-i", f"{stick}@@{offset}", "::KUI_LOG"], check=True)
    wrong = stick.read_bytes()
    log = boot(temp, stick, home, internal=internal)
    assert 'exFAT label="COS_DATA" (unsupported)' in log
    assert 'FAT32 label="KUI_LOG" (label mismatch)' in log
    assert "log export failed, no volume matched" in log and stick.read_bytes() == wrong
    stick.write_bytes(before)
    print("internal virtio boot with separate USB partition 2", flush=True)
    log = boot(temp, stick, home, internal=internal)
    assert "reopened and verified" in log and "reported sector size=512 B" in log
    assert "signature[510..512]=55 aa 0x55AA=true" in log and "LBA 1 EFI PART=false" in log
    for i, (kind, start, size) in enumerate(((7, 2048, 32768), (12, 34816, 131072),
                                              (0, 0, 0), (0, 0, 0)), 1):
        assert f"MBR #{i} boot=0x00 type=0x{kind:02x} start={start} sectors={size}" in log
    assert stick.read_bytes()[:offset] == before[:offset]
    print("attach USB after the first unsuccessful discovery", flush=True)
    stick.write_bytes(before)
    log = boot(temp, stick, home, internal=internal, late=True)
    assert "discovery 1/4 storage=0 no matching volume" in log
    assert "storage=1 KUI-LOG found" in log and log.count("KUIBOOT.LOG appended") == 1
    after = stick.read_bytes()
    assert before[:offset] == after[:offset]
    fat.write_bytes(after[offset:])
    subprocess.run(["fsck.fat", "-n", fat], check=True)
    assert subprocess.check_output(["mtype", "-i", fat, "::/KEEP.TXT"]) == sentinel.read_bytes()
    data = subprocess.check_output(["mtype", "-i", fat, "::/KUIBOOT.LOG"])
    assert len(data) == 16 * SLOT and not any(data[SLOT:])
    lines = data.rstrip(b"\0").decode("ascii").splitlines()
    assert "entry=kui (8260 wpa2)" in lines[0] and all(line in lines for line in TRACE)
    assert not any(token in "\n".join(lines) for token in CANARIES)
    # Attach the same labelled filesystem as a second, partitionless
    # device. The exporter must finish discovery before its first write.
    other = fat.read_bytes()
    assert "multiple KUI-LOG" in boot(temp, stick, home, internal=internal, second=fat)
    assert stick.read_bytes() == after and fat.read_bytes() == other
    print(f"USB creation: {len(lines)} lines, internal virtio, home, partition 1 and KEEP.TXT unchanged", flush=True)


def check(temp):
    home = temp / "home"
    prepare(home, 4 * 1024**2)
    image = temp / "usb.img"
    builder["create"](Path("build/wifi-root"), image, timeout=0)
    original = image.read_bytes()
    log = boot(temp, image, home)
    assert "KUIBOOT.LOG appended" in log and "LBA 1 EFI PART=true" in log
    assert "MBR #1 boot=0x00 type=0xee start=1" in log
    assert "wifi: 8086:24f3 absent, skipped" in record(image, original, 0)
    saved = image.read_bytes()
    log = boot(temp, image, home, readonly=True)
    assert "lab-log: ERROR" in log and log.count("lab-log: discovery ") == 1
    assert "append unverified" in log and "failed transfer LBA=" in log
    assert "KUIBOOT.LOG appended" not in log
    assert "partition table unreadable" not in log
    assert image.read_bytes() == saved
    log = boot(temp, image, home, removable=False)
    assert "fixed media, skipped" in log and "log export failed, no volume matched" in log
    assert image.read_bytes() == saved

    fixture = temp / "fixture.img"
    builder["create"](synthetic(temp), fixture, timeout=0, default_entry=2)
    # The internal virtio image is itself a labelled ESP with a preallocated log, so
    # the byte comparison also catches accidental writes to the boot device.
    # Keep the FAT contents identical. Only a permitted partition type
    # with valid checksums may qualify, even if the root label matches.
    gpt = temp / "gpt.img"
    for kind, allowed in (("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", True),
                          ("0FC63DAF-8483-4772-8E79-3D69D8477DE4", False)):
        gpt.write_bytes(original)
        subprocess.run(["sfdisk", "--part-type", gpt, "1", kind], check=True)
        before = gpt.read_bytes()
        log = boot(temp, gpt, home, internal=fixture)
        assert "LBA 1 EFI PART=true" in log
        assert ("KUIBOOT.LOG appended" in log) == allowed
        if not allowed:
            assert "no volume matched" in log and gpt.read_bytes() == before
    separate_usb(temp, fixture, home)
    for slot in range(2):
        before = fixture.read_bytes()
        log = boot(temp, fixture, home)
        assert all(token in log for token in CANARIES)
        lines = record(fixture, before, slot)
        assert "entry=kui (8260 wpa2)" in lines[0]
        assert all(line in lines for line in TRACE)
        assert not any(token in "\n".join(lines) for token in CANARIES)
        assert lines.count("wifi: [redacted]") == 3 and "i219: MAC [redacted]" in lines
    print("Lab USB append, redaction, read-only and fixed-media refusal passed.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        check(Path(folder))
