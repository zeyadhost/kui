"""Exercise NVMe home binding on disposable GPT images only."""
import runpy
import struct
import subprocess
import tempfile
import time
import zlib
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
snapshots = runpy.run_path("scripts/recover-home.py")["snapshots"]
SECTOR = 512
START = 30720
COUNT = 32768
BEGIN, END = START * SECTOR, (START + COUNT) * SECTOR
OTHER = 10240 * SECTOR


def fixture(temp):
    disk = temp / "gpt.raw"
    with disk.open("xb") as f:
        f.truncate(32 * 1024**2)
    # 4 MiB ESP, 10 MiB data partition and a 16 MiB dedicated home.
    subprocess.run(["sfdisk", "--quiet", disk], check=True, text=True, input=f"""label: gpt
start=2048,size=8192,type=U
start=10240,size=20480,type=L
start={START},size={COUNT},type=L,name="kui-home"
""")
    home = temp / "blank"
    prepare(home, 4 * 1024**2)
    with disk.open("r+b") as f:
        f.seek(2048 * SECTOR)
        f.write(b"\x5a" * (BEGIN - f.tell()))
        f.write(home.read_bytes())
        f.seek(END)
        f.write(b"\xa5" * SECTOR)
    return disk


def change(image, field, fmt, value, *, copies=(1, -1)):
    # Recompute both CRCs so semantic errors reach the layout checks.
    for number in copies:
        header = (number * SECTOR) % len(image)
        table = struct.unpack_from("<Q", image, header + 72)[0] * SECTOR
        struct.pack_into(fmt, image, table + 2 * 128 + field, value)
        struct.pack_into("<I", image, header + 88, zlib.crc32(image[table:table + 16384]))
        struct.pack_into("<I", image, header + 16, 0)
        struct.pack_into("<I", image, header + 16, zlib.crc32(image[header:header + 92]))


def nvme(disk, name="test"):
    return ("-drive", f"file={disk},if=none,id={name},format=raw",
            "-device", f"nvme,drive={name},serial={name}")


def command(keys, line):
    codes = {" ": "spc", "/": "slash", ">": "shift+dot"}
    keys(*(codes.get(c, c) for c in line), "ret")
    time.sleep(.4)


def verify(temp):
    disk = fixture(temp)
    original = disk.read_bytes()
    for label in ("first", "reboot"):
        with boot(temp, label, devices=nvme(disk), captures=temp, delay=.10) as (keys, snap):
            log = (temp / (label + ".log")).read_text()
            assert f"[block] home=nvme-partition sectors={COUNT}" in log, label
            assert "[home] persistent" in log
            keys("f3")
            time.sleep(.5)
            if label == "first":
                command(keys, "echo persisted > /home/proof")
                command(keys, "sync")
            else:
                command(keys, "cat /home/proof")
                assert "persisted" in rows(snap("read-back"))
        after = disk.read_bytes()
        assert after[:BEGIN + SECTOR] == original[:BEGIN + SECTOR] and after[END:] == original[END:]
        part = temp / "partition"
        part.write_bytes(after[BEGIN:END])
        versions = snapshots(part)
        assert versions[max(versions)]["/home/proof"] == b"persisted\n"
    print("NVMe GPT home persisted across reboot. Marker and all outside bytes unchanged.")

    # Preserve transport priority. Namespace IDs need not be contiguous.
    disk.write_bytes(original)
    spare = temp / "spare"
    tagged = (temp / "blank").read_bytes()
    spare.write_bytes(tagged)
    drive = ("-drive", f"file={spare},if=none,id=spare,format=raw")
    preferred = drive + ("-device", "virtio-blk-pci,drive=spare") + nvme(disk)
    with boot(temp, "priority", devices=preferred, captures=temp):
        assert "[block] home=virtio sectors=8192" in (temp / "priority.log").read_text()
    assert disk.read_bytes() == original
    namespaces = ("-device", "nvme,id=ctrl,serial=test", *drive,
                  "-device", "nvme-ns,drive=spare,bus=ctrl,nsid=1",
                  "-drive", f"file={disk},if=none,id=target,format=raw",
                  "-device", "nvme-ns,drive=target,bus=ctrl,nsid=3")
    spare.write_bytes(tagged)
    with boot(temp, "ambiguous", devices=namespaces, captures=temp):
        log = (temp / "ambiguous.log").read_text()
        assert "multiple tagged NVMe homes" in log and "[home] RAM only" in log
    assert disk.read_bytes() == original and spare.read_bytes() == tagged
    spare.write_bytes(bytes(len(tagged)))
    with boot(temp, "third", devices=namespaces, captures=temp):
        assert f"[block] home=nvme-partition sectors={COUNT}" in (temp / "third.log").read_text()
    assert spare.read_bytes() == bytes(len(tagged))
    print("Virtio priority, duplicate refusal and noncontiguous namespace IDs passed.")

    for case in ("untagged", "hybrid", "whole-and-gpt", "backup-only", "primary-crc", "backup-crc", "array-crc",
                 "split", "overlap", "past-end", "too-small", "readonly",
                 "duplicate", "duplicate-guid", "esp", "second-disk"):
        img = bytearray(original)
        extra = ()
        if case == "untagged":
            img[BEGIN] = 0
        elif case == "hybrid":
            img[466] = 0x83
        elif case == "whole-and-gpt":
            img[:32] = original[BEGIN:BEGIN + 32]
        elif case == "backup-only":
            img[:4 * 1024**2] = (temp / "blank").read_bytes()
        elif case == "primary-crc":
            img[SECTOR + 16] ^= 1
        elif case == "backup-crc":
            img[-SECTOR + 16] ^= 1
        elif case == "array-crc":
            img[2 * SECTOR + 56] ^= 1
        elif case == "split":
            change(img, 56, "B", 88, copies=(-1,))
        elif case == "overlap":
            change(img, 32, "<Q", START - 1)
            img[BEGIN - SECTOR:BEGIN] = original[BEGIN:BEGIN + SECTOR]
        elif case == "past-end":
            change(img, 40, "<Q", 2**64 - 1)
        elif case == "too-small":
            change(img, 40, "<Q", START + 2047)
        elif case == "readonly":
            change(img, 48, "<Q", 1 << 60)
        elif case == "duplicate-guid":
            change(img, 16, "16s", original[2 * SECTOR + 16:2 * SECTOR + 32])
        elif case == "esp":
            change(img, 0, "16s", original[2 * SECTOR:2 * SECTOR + 16])
        elif case == "duplicate":
            img[OTHER:OTHER + SECTOR] = original[BEGIN:BEGIN + SECTOR]
        else:
            extra = nvme(temp / "blank", "other")
        disk.write_bytes(img)
        with boot(temp, case, devices=nvme(disk) + extra, captures=temp):
            assert "[home] RAM only" in (temp / (case + ".log")).read_text(), case
        assert disk.read_bytes() == img, case
        assert (temp / "blank").read_bytes() == original[BEGIN:BEGIN + 4 * 1024**2]
        print("Refused", case)

    for case in ("marker-loss", "table-change", "new-duplicate"):
        disk.write_bytes(original)
        with boot(temp, case, devices=nvme(disk), captures=temp, delay=.1, controls=True) as (keys, snap, rpc):
            assert "[home] persistent" in (temp / (case + ".log")).read_text()
            keys("f3")
            time.sleep(.5)
            # Change only this temporary raw file while the vCPUs are stopped.
            rpc("stop")
            img = bytearray(disk.read_bytes())
            if case == "marker-loss":
                img[BEGIN] = 0
            elif case == "table-change":
                change(img, 40, "<Q", START + COUNT - 2)
            else:
                img[OTHER:OTHER + SECTOR] = original[BEGIN:BEGIN + SECTOR]
            with disk.open("r+b") as f:
                f.write(img)
            rpc("cont")
            command(keys, "echo changed > /home/proof")
            command(keys, "sync")
            lines = rows(snap(case))
            assert any("Check /home disk" in line for line in lines), (case, lines)
        assert disk.read_bytes() == img, case
        print("Write blocked after", case)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        verify(temp)
