"""Exercise PCI, USB and IDE transports using only disposable QEMU disks."""

import argparse
import os
import subprocess
import tempfile
from pathlib import Path

DEVICES = {
    "virtio": ["virtio-blk-pci,disable-legacy=on,queue-size=8"],
    "virtio-legacy": ["virtio-blk-pci,disable-modern=on"],
    "ahci": ["ich9-ahci,id=sata", "ide-hd,bus=sata.0"],
    "nvme": ["pci-bridge,id=storage,chassis_nr=23", "nvme,bus=storage"],
    "ata": ["ide-hd,bus=ide.1,unit=1"],
    "usb": ["qemu-xhci,id=xhci", "usb-kbd,bus=xhci.0", "usb-mouse,bus=xhci.0", "usb-storage,bus=xhci.0"],
}


def boot(iso, kind, large):
    kvm = os.access("/dev/kvm", os.R_OK | os.W_OK) and not os.getenv("KUI_TCG")
    accel = ["-enable-kvm", "-cpu", "host"] if kvm else ["-accel", "tcg", "-cpu", "max"]
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp) / "test.raw"
        other = Path(tmp) / "untagged.raw"
        disk = bytearray(4096 * 512)
        disk[:32] = b"kui-home-volume-v1\n".ljust(32, b"\0")
        disk[32:64] = b"kui-block-test-only\n".ljust(32, b"\0")
        home.write_bytes(disk)
        # Sparse tails exercise 48-bit ATA addressing and 16-byte SCSI CDBs.
        sectors = 4096
        if large:
            sectors += 1 << (28 if kind == "ata" else 32)
            with home.open("r+b") as image:
                image.truncate(sectors * 512)
        unrelated = b"not a home disk".ljust(len(disk), b"\xa5")
        other.write_bytes(unrelated)
        command = [
            "qemu-system-x86_64", *accel, "-display", "none", "-serial", "stdio",
            "-monitor", "none", "-nic", "none", "-no-reboot", "-m", "192",
            "-smp", "2", "-cdrom", str(iso), "-boot", "order=d",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={other},format=raw,if=none,id=other",
            "-device", "virtio-blk-pci,drive=other,serial=untagged",
            "-drive", f"file={home},format=raw,if=none,id=home",
        ]
        *controllers, device = DEVICES[kind]
        for controller in controllers:
            command += ["-device", controller]
        command += ["-device", f"{device},drive=home,serial=kui-home"]
        try:
            result = subprocess.run(command, stdout=subprocess.PIPE, timeout=60, check=False)
        except subprocess.TimeoutExpired as error:
            raise SystemExit((error.stdout or b"").decode(errors="replace") + f"\n{kind} timed out")
        log = result.stdout.decode(errors="replace")
        if (result.returncode != 33 or f"[block] home={kind} sectors={sectors}" not in log
                or "KUI_TEST block=ok bytes=66048" not in log):
            raise SystemExit(f"{log}\n{kind} failed with QEMU status {result.returncode}")
        if kind == "usb" and not all(f"[USB] Boot {device}" in log for device in ("keyboard", "mouse")):
            raise SystemExit(f"{log}\nUSB HID displaced by storage")
        expected = bytes((i * 31 + i // 257 + 19) & 255 for i in range(129 * 512))
        disk[17 * 512:146 * 512] = expected
        if not large:
            disk[-512:] = expected[:512]
        with home.open("rb") as image:
            if image.read(len(disk)) != disk or other.read_bytes() != unrelated:
                raise SystemExit(f"{kind} changed unexpected sectors")
            image.seek((sectors - 1) * 512)
            if image.read(513) != expected[:512]:
                raise SystemExit(f"{kind} wrong last sector")
        print(f"{kind} read, write, flush and bounds checks passed ({sectors} sectors)", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iso", default="build/kui-check.iso", type=Path)
    parser.add_argument("--device", choices=DEVICES)
    parser.add_argument("--large", action="store_true", help="exercise sparse disks over 128 GiB (ATA) or 2 TiB")
    args = parser.parse_args()
    for transport in ([args.device] if args.device else DEVICES):
        boot(args.iso, transport, args.large)
