#!/usr/bin/env python3
"""Verify kui's Xbox 360 PowerPC64 kernel on QEMU, Xenon direct ELF, and XeLL Reloaded."""

import argparse
import hashlib
import json
import os
import re
import resource
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

from xenon_media import boot_files, make_dvd

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_ELF = ROOT / "build/kui-xenon.elf"
DEFAULT_LAB = Path("/home/zy/kui-artifacts/xell-lab")
REF_W = 1280
REF_H = 720
REF_FRAME_BYTES = REF_W * REF_H * 3
QEMU_RGB_BASE = 0x0600_0000
REF_LABELS = ("desktop", "start-menu", "plasma-click", "terminal", "wheel-latest", "wheel-older")


def check_elf_header(elf_path: Path):
    data = elf_path.read_bytes()
    if len(data) < 52 or data[:6] != b"\x7fELF\x01\x02":
        raise SystemExit(f"{elf_path}: expected big-endian ELF32 header")
    etype, emachine, _, entry = struct.unpack_from(">HHII", data, 16)
    if (etype, emachine, entry) != (2, 20, 0x01200000):
        raise SystemExit(
            f"{elf_path}: expected ET_EXEC EM_PPC entry=0x01200000, got ({etype}, {emachine}, {entry:#x})"
        )
    return len(data)


def find_qemu():
    for cand in (
        os.getenv("QEMU_PPC64"),
        shutil.which("qemu-system-ppc64"),
        str(DEFAULT_LAB / "bin/qemu-system-ppc64"),
    ):
        if cand and Path(cand).is_file():
            return cand
    raise SystemExit("qemu-system-ppc64 not found (set QEMU_PPC64 or install qemu-system-ppc)")


def rgb24_to_png(raw_rgb: bytes, width: int, height: int, out_png: Path):
    if len(raw_rgb) != width * height * 3:
        raise ValueError(f"RGB length {len(raw_rgb)} != {width * height * 3}")

    rows = bytearray()
    stride = width * 3
    for y in range(height):
        rows.append(0)
        rows.extend(raw_rgb[y * stride:(y + 1) * stride])

    def chunk(tag: bytes, payload: bytes) -> bytes:
        return (
            struct.pack(">I", len(payload))
            + tag
            + payload
            + struct.pack(">I", zlib.crc32(tag + payload) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(rows), 6))
        + chunk(b"IEND", b"")
    )
    out_png.parent.mkdir(parents=True, exist_ok=True)
    out_png.write_bytes(png)


def build_host_reference(out_dir: Path) -> list[Path]:
    crate = ROOT / "build/xenon/host-ref"
    (crate / "src").mkdir(parents=True, exist_ok=True)
    template = (ROOT / "scripts/xenon-host-ref.rs").read_text()
    (crate / "src/main.rs").write_text(template.replace("__KUI_ROOT__", str(ROOT)))
    kver = None
    for line in (ROOT / "kernel/Cargo.toml").read_text().splitlines():
        if line.startswith("version ="):
            kver = line.split('"')[1]
            break
    if not kver:
        raise SystemExit("Missing kernel package version")
    (crate / "Cargo.toml").write_text(
        f"""[package]
name = "kui-xenon-host-ref"
version = "{kver}"
edition = "2021"

[workspace]

[dependencies]
openui-core = {{ path = "{ROOT / 'openui-core'}" }}
spin = "0.9"
vte = {{ version = "0.15.0", default-features = false }}
libm = "0.2"
"""
    )
    env = dict(os.environ, KUI_ROOT=str(ROOT), CARGO_BUILD_JOBS=os.environ.get("CARGO_BUILD_JOBS", "3"))
    subprocess.run(
        ["cargo", "build", "--release", "--offline", "--manifest-path", str(crate / "Cargo.toml")],
        cwd=crate,
        env=env,
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    binary = crate / "target/release/kui-xenon-host-ref"
    result = subprocess.run(
        [str(binary), str(out_dir)],
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    hashes = {}
    for line in result.stdout.splitlines():
        if line.startswith("HOST-REF "):
            _, label, idx, h = line.split()
            hashes[(label, int(idx))] = h
    paths = []
    for i in range(len(REF_LABELS)):
        p = out_dir / f"host-compact-{i}.rgb"
        if not p.is_file() or p.stat().st_size != REF_FRAME_BYTES:
            raise SystemExit(f"Host reference frame missing or wrong size: {p}")
        paths.append(p)
    print(f"PASS host reference x86_64 ({len(paths)} frames rendered; compact[0] fnv1a={hashes.get(('compact', 0))})")
    return paths


def run_qemu(elf_path: Path):
    qemu = find_qemu()
    host_paths = build_host_reference(ROOT / "build/xenon/ref-host")
    start = time.monotonic()
    qemu_tmp = Path(os.environ.get("TMPDIR", str(ROOT / "build/xenon")))
    qemu_tmp.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="kui-xenon-qemu-", dir=qemu_tmp) as d:
        tmp = Path(d) / "mem"
        # A board supplies the 970 decrementer. Direct ELF entry bypasses ROM.
        rom = Path(d) / "blank.bin"
        rom.write_bytes(bytes(1 << 20))
        cmd = [
            qemu,
            "-machine", "mac99",
            "-bios", str(rom),
            "-cpu", "970",
            "-m", "256M",
            "-smp", "1",
            "-display", "none",
            "-nodefaults",
            "-nic", "none",
            "-serial", "none",
            "-monitor", "none",
            "-qmp", "stdio",
            "-S",
            "-device", f"loader,file={elf_path},cpu-num=0",
        ]
        with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as p:
            def read():
                s = p.stdout.readline()
                if not s:
                    raise RuntimeError("QEMU exited unexpectedly")
                return json.loads(s)

            def rpc(op, **args):
                p.stdin.write(json.dumps({"execute": op, "arguments": args}) + "\n")
                p.stdin.flush()
                while True:
                    r = read()
                    if "error" in r:
                        raise RuntimeError(r)
                    if "return" in r:
                        return r["return"]

            def mem(addr, count):
                rpc("pmemsave", val=addr, size=count, filename=str(tmp))
                return tmp.read_bytes()

            try:
                if "QMP" not in read():
                    raise RuntimeError("Missing QMP greeting")
                rpc("qmp_capabilities")
                rpc("cont")
                mark = b"\0" * 8
                while time.monotonic() - start < 30:
                    time.sleep(0.05)
                    mark = mem(0x800000, 8)
                    if mark[:4] in (b"PASS", b"FAIL"):
                        break
                rpc("stop")
                if mark[:4] != b"PASS":
                    regs = rpc("human-monitor-command", **{"command-line": "info registers"})[:1600]
                    print(regs)
                    raise SystemExit(f"QEMU PowerPC 970 guest failed: mark={mark!r} detail={int.from_bytes(mark[4:], 'big')}")
                data = mem(QEMU_RGB_BASE, len(REF_LABELS) * REF_FRAME_BYTES)
                native = mem(QEMU_RGB_BASE + len(data), REF_FRAME_BYTES)
                if not any(native) or native == data[3 * REF_FRAME_BYTES:4 * REF_FRAME_BYTES]:
                    raise SystemExit("Missing native Terminal checkpoint")
            finally:
                if p.poll() is None:
                    rpc("quit")

    out_dir = ROOT / "build/xenon"
    rgb24_to_png(native, REF_W, REF_H, out_dir / "native-terminal.png")
    print("PASS PPC64 native jobs, pipelines, FAT32 syscalls, PTY, protection faults, preemption and Terminal input")
    for i, label in enumerate(REF_LABELS):
        frame = data[i * REF_FRAME_BYTES:(i + 1) * REF_FRAME_BYTES]
        host = host_paths[i].read_bytes()
        mismatches = sum(1 for a, b in zip(frame, host) if a != b)
        if frame != host:
            # Save mismatched frames to help debugging.
            rgb24_to_png(frame, REF_W, REF_H, out_dir / f"mismatch-qemu-{i}.png")
            rgb24_to_png(host, REF_W, REF_H, out_dir / f"mismatch-host-{i}.png")
            raise SystemExit(f"MISMATCH on {label}: {mismatches:,} differing bytes between PowerPC QEMU and x86 host")
        digest = hashlib.sha256(frame).hexdigest()[:16]
        rgb24_to_png(frame, REF_W, REF_H, out_dir / f"ref-{label}.png")
        print(f"PASS cross-arch {label:10} 1280x720 pixel-exact ({mismatches} byte diffs, sha256={digest})")
    print(f"QEMU PowerPC 970 passed ({len(REF_LABELS)} x 1280x720 desktop checkpoints matched x86-64 host byte-for-byte in {time.monotonic() - start:.2f}s)")


def detile_xenos_to_rgb(tiled: bytes, width: int, height: int, stride_w: int) -> bytes:
    out = bytearray(width * height * 3)
    for y in range(height):
        tile_row = (y >> 5) * 32 * stride_w
        sub_y = ((y & 1) << 2) | (((y & 31) >> 1) << 6)
        xor_y = (y & 8) << 2
        row_base = y * width * 3
        for x in range(width):
            idx = (tile_row + ((x >> 5) << 10) + (x & 3) + (((x & 31) >> 2) << 3) + sub_y) ^ xor_y
            off = idx * 4
            dst = row_base + x * 3
            out[dst] = tiled[off + 2]
            out[dst + 1] = tiled[off + 1]
            out[dst + 2] = tiled[off]
    return bytes(out)


def find_xenon_ram_base(pid: int, mem_fd: int):
    maps = Path(f"/proc/{pid}/maps").read_text()
    cands = []
    for line in maps.splitlines():
        if "rw-p" not in line or len(line.split()) > 5:
            continue
        a, b = [int(v, 16) for v in line.split()[0].split("-")]
        if b - a >= (512 << 20):
            cands.append((a, b))
    if not cands:
        return None
    a, b = max(cands, key=lambda ab: ab[1] - ab[0])
    if b - a > (512 << 20) + 4096:
        for addr in range(a, b - (512 << 20), 4096):
            if (
                os.pread(mem_fd, 16, addr + 16 + (480 << 20)) == b"\xcd" * 16
                and os.pread(mem_fd, 32, addr + 16 + (504 << 20)) == b"\xcd" * 32
            ):
                return addr + 16
    return a + 16


def check_xell_scanout(output: bytes, scanout: tuple[int, int, int, int, int]):
    # Decode against the loader's dimensions. A self-consistent 640-wide
    # kernel capture can still be two broken strips on a 1280-wide display.
    surfaces = re.findall(rb"Xenos FB with [^\r\n]*?\((\d+)x(\d+)\) at 0x([0-9a-fA-F]+)", output)
    if not surfaces:
        raise SystemExit("Missing XeLL framebuffer geometry in UART log")
    width, height, pointer = surfaces[-1]
    w, h = int(width), int(height)
    # libxenon maps physical memory at 0x80000000 for its console.
    expected = (w, h, (w + 31) & ~31, (h + 31) & ~31, int(pointer, 16) & 0x7fffffff)
    if scanout != expected:
        raise SystemExit(f"XeLL framebuffer {expected} disagrees with kui {scanout}")
    if not re.search(rb"\[kui-xenon\] xenos [^\r\n]+\((XenosRegs|Viewport)\)", output):
        raise SystemExit("XeLL boot did not detect a hardware display mode")
    print(f"PASS XeLL and kui agree on {w}x{h} and the tiled framebuffer")


def run_xenon(elf_path: Path, mode: str, lab: Path, capture_png: Path, av_pack: int):
    xenon_bin = lab / "bin/Xenon"
    stage2 = lab / "bin/stage2.elf32"
    if not xenon_bin.is_file():
        raise SystemExit(f"Xenon binary not found at {xenon_bin}")
    loader = mode.startswith("xell")
    if loader and not stage2.is_file():
        raise SystemExit(f"XeLL stage2 not found at {stage2}")

    stages = []
    if loader:
        stages += [
            b"XeLL - Xenon linux loader second stage v0.993",
            b"Found: dvd0:/",
            f"'dvd0:/xenon.elf' found, loading {elf_path.stat().st_size}...".encode(),
            b"Launching ELF...",
            b"KUI-XELL-HANDOFF-PASS",
            b"KUI-SE98-MODULE-PASS",
            b"KUI-JOBS-PASS",
            b"KUI-USER-PTY-PASS",
            b"[kui-xenon] user decrementer: Preempted",
        ]
    else:
        stages += [b"KUI-DIRECT-ELF-ONLY", b"KUI-JOBS-PASS", b"KUI-USER-PTY-PASS"]
    stages += [
        b"KUI-XENOS-FB-PASS",
        b"KUI-DESKTOP-PASS",
        b"KUI-TEST-PASS",
    ]

    limit = 420 if loader else 180
    log_path = ROOT / "build/xenon" / f"{mode}.log"
    log_path.parent.mkdir(parents=True, exist_ok=True)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    os.sched_setaffinity(0, sorted(os.sched_getaffinity(0))[:4])

    tmp_root = Path(os.environ.get("TMPDIR", str(ROOT / "build/xenon")))
    tmp_root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f"kui-xenon-{mode}-", dir=tmp_root) as folder:
        root = Path(folder)
        guest = root / "xenon.elf"
        shutil.copyfile(elf_path, guest)
        boot_elf = stage2 if loader else guest
        cfg = root / ".local/share/Xenon/config.toml"
        cfg.parent.mkdir(parents=True)
        iso = root / "kui-xenon.iso"
        disk = root / "blank.img"
        if loader:
            with disk.open("wb") as blank:
                blank.truncate(8 << 20)
            make_dvd(iso, boot_files(guest), user_test=True)
        cfg.write_text(f"""[SMC]
PowerOnType = 18
AvPackType = {av_pack}
UARTSystem = "print"
[XCPU]
ElfLoader = true
Simulate1BL = true
[Paths]
ElfBinary = {json.dumps(str(boot_elf))}
ODDImage = {json.dumps(str(iso))}
HDDImage = {json.dumps(str(disk))}
[Network]
Enabled = false
[Log]
Type = "sync"
Level = 2
[HighlyExperimental]
CPUExecutor = "Interpreted"
""")
        env = {"HOME": folder, "PATH": os.defpath, "LC_ALL": "C"}
        if loader:
            env["KUI_XELL_STAGE2"] = "1"
        start = time.monotonic()
        fb_info = None
        with log_path.open("wb") as log:
            proc = subprocess.Popen(
                ["stdbuf", "-oL", "-eL", str(xenon_bin)],
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=subprocess.STDOUT,
                cwd=root,
            )
            try:
                pos = 0
                while time.monotonic() - start < limit and proc.poll() is None:
                    time.sleep(0.2)
                    output = log_path.read_bytes()
                    if b"KUI-TEST-FAIL" in output or b"PANIC:" in output:
                        raise SystemExit(f"Guest reported failure/panic. See {log_path}:\n{output[-2000:].decode(errors='replace')}")
                    while stages and (i := output.find(stages[0], pos)) >= 0:
                        stage = stages.pop(0)
                        pos = i + len(stage)
                        print(f"PASS {mode} {stage.decode().strip()} ({time.monotonic() - start:.1f}s)")
                    if not stages:
                        m = re.findall(
                            rb"\[kui-xenon\] xenos (\d+)x(\d+) stride (\d+)x(\d+) @ 0x([0-9a-fA-F]+)",
                            output,
                        )
                        if m:
                            w, h, sw, sh, base = (int(v, 16) if idx >= 4 else int(v) for idx, v in enumerate(m[-1]))
                            if loader:
                                check_xell_scanout(output, (w, h, sw, sh, base))
                            # Let a few more live frames animate on screen before snapshotting.
                            time.sleep(2.5)
                            with open(f"/proc/{proc.pid}/mem", "rb", buffering=0) as mem:
                                ram_base = find_xenon_ram_base(proc.pid, mem.fileno())
                                if ram_base is None:
                                    raise SystemExit("Could not locate Xenon guest RAM mapping")
                                raw_tiled = os.pread(mem.fileno(), sw * sh * 4, ram_base + base)
                            fb_info = (w, h, sw, sh, base, raw_tiled)
                        break
                if stages:
                    raise SystemExit(
                        f"FAIL {mode} waiting for {stages[0].decode().strip()}. See {log_path}:\n"
                        + log_path.read_text(errors="replace")[-2400:]
                    )
            finally:
                if proc.poll() is None:
                    proc.kill()
                proc.wait()

        if fb_info is not None:
            w, h, sw, sh, base, raw_tiled = fb_info
            rgb = detile_xenos_to_rgb(raw_tiled, w, h, sw)
            rgb24_to_png(rgb, w, h, capture_png)
            colors = set()
            for y in range(0, h, 3):
                for x in range(0, w, 4):
                    o = (y * w + x) * 3
                    colors.add((rgb[o], rgb[o + 1], rgb[o + 2]))
            if len(colors) < 32:
                raise SystemExit(f"Xenos framebuffer too uniform ({len(colors)} colors) at {capture_png}")
            # Both 1 px top bevels in the 30 px Compact taskbar must survive tiled scanout.
            for ty, color in [(h - 30, b"\x53\x59\x5f"), (h - 29, b"\x77\x7f\x85")]:
                hits = sum(rgb[o:o+3] == color for o in range(ty * w * 3, (ty+1) * w * 3, 3))
                if hits < w * 9 // 10:
                    raise SystemExit(f"Taskbar bevel at {ty} matched only {hits}/{w} pixels in {capture_png}")
            print(
                f"PASS {mode} Xenos {w}x{h} scanout captured to {capture_png} "
                f"(stride {sw}x{sh}, base {base:#x}, {len(colors)} sampled colors)"
            )
        else:
            raise SystemExit(f"{mode}: desktop ran but Xenos mode line was not captured in UART log")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf", type=Path, default=DEFAULT_ELF)
    parser.add_argument("--mode", choices=("qemu", "xenon", "xell", "all"), default="all")
    parser.add_argument("--lab", type=Path, default=DEFAULT_LAB)
    parser.add_argument("--capture-dir", type=Path, default=ROOT / "build/xenon")
    args = parser.parse_args()

    size = check_elf_header(args.elf)
    print(f"PASS elf32-be-ppc header ({size:,} bytes @ 0x01200000)", flush=True)

    if args.mode in ("qemu", "all"):
        run_qemu(args.elf)
    if args.mode in ("xenon", "all"):
        run_xenon(args.elf, "xenon", args.lab, args.capture_dir / "xenon-desktop.png", av_pack=87)
    if args.mode in ("xell", "all"):
        run_xenon(args.elf, "xell", args.lab, args.capture_dir / "xell-desktop.png", av_pack=31)


if __name__ == "__main__":
    main()
