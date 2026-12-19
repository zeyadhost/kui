"""Verify the bundled mg editor's Emacs keys and persistent /home files in QEMU."""
import hashlib
import runpy
import subprocess
import sys
import tempfile
import time
from pathlib import Path

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/emacs").resolve()
out.mkdir(exist_ok=True)
codes = {" ": "spc", "/": "slash", ".": "dot", "-": "minus"}
transcript = []


def type_text(keys, text):
    keys(*(codes.get(c, c) for c in text))


def command(keys, line):
    type_text(keys, line)
    keys("ret")
    time.sleep(.55)


def mx(keys, name):
    keys("esc", "x")
    type_text(keys, name)
    keys("ret")
    time.sleep(.25)


def check(name, *expected):
    lines = rows(snap(name))
    visible = [line for line in lines if line]
    print(name, visible, flush=True)
    transcript.append(f"== {name} ==\n" + "\n".join(visible))
    for value in expected:
        assert any(value in line for line in lines), (name, value, visible)


with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    disk = temp / "home"
    subprocess.run([sys.executable, "scripts/make-home.py", str(disk)], check=True)
    devices = ("-drive", f"file={disk},format=raw,if=none,id=home",
               "-device", "virtio-blk-pci,drive=home")
    with boot(temp, "emacs", devices=devices, delay=.085, captures=out) as (keys, snap):
        keys("f3")
        time.sleep(.6)
        command(keys, "emacs /home/kui-note.txt")
        check("01-open", "Mg: kui-note.txt", "New file")

        # Character movement builds the first three lines out of order.
        type_text(keys, "ac")
        keys("ctrl+a")
        type_text(keys, "b")
        keys("ctrl+e", "ret")
        type_text(keys, "xyz")
        keys("ret", "ctrl+p", "ctrl+e")
        type_text(keys, "x")
        keys("ret")
        type_text(keys, "ac")
        keys("ctrl+b")
        type_text(keys, "b")
        keys("ctrl+f")
        type_text(keys, "d")
        keys("ret")

        # Mark with C-Space, kill the first two words, then yank them at line end.
        type_text(keys, "one two three")
        keys("ctrl+a", "ctrl+spc", "esc", "f", "esc", "f", "ctrl+w", "ctrl+e", "ctrl+y", "ret")

        # M-x and incremental search both leave observable edits in the file.
        mx(keys, "beginning-of-buffer")
        keys("ctrl+s")
        type_text(keys, "one")
        keys("ret")
        type_text(keys, "x")
        mx(keys, "end-of-buffer")
        type_text(keys, "final")
        keys("ret")
        check("02-edited", "bac", "xyzx", "abcd", "threeonex two", "final")
        keys("ctrl+x", "ctrl+s")
        time.sleep(.5)
        check("03-saved", "Wrote /home/kui-note.txt")

        # Visit a second file, save it, then use the default previous buffer.
        keys("ctrl+x", "ctrl+f")
        time.sleep(.3)
        type_text(keys, "/home/emacs-second.txt")
        keys("ret")
        time.sleep(.35)
        type_text(keys, "second buffer")
        keys("ret")
        check("04-second", "Mg: emacs-second.txt", "second buffer")
        keys("ctrl+x", "ctrl+s")
        time.sleep(.5)
        keys("ctrl+x", "b", "ret")
        time.sleep(.45)
        check("05-switch-buffer", "Mg: kui-note.txt", "final")
        keys("ctrl+x", "ctrl+c")
        time.sleep(.8)
        check("06-quit", "kui:/$")

        command(keys, "cat /home/kui-note.txt")
        check("07-cat-note", "bac", "xyzx", "abcd", "threeonex two", "final")
        command(keys, "cat /home/emacs-second.txt")
        check("08-cat-second", "second buffer")
        command(keys, "mg /home/kui-note.txt")
        check("09-reopen", "Mg: kui-note.txt", "bac", "final")
        keys("ctrl+x", "ctrl+c")
        time.sleep(.7)
        check("10-back-at-shell", "kui:/$")

        # Start menu -> Apps -> Emacs (mg). The entry autostarts /bin/emacs.
        keys("meta_l", "down", "right", "down", "down", "ret")
        time.sleep(1.2)
        check("11-menu-launch", "Mg: *scratch*")
        keys("ctrl+x", "ctrl+c")
        time.sleep(.7)
        check("12-menu-quit", "kui:/$")

    expected = b"bac\nxyzx\nabcd\n threeonex two\n\nfinal\n"
    second = b"second buffer\n"
    recovery = [sys.executable, "scripts/recover-home.py", str(disk)]
    subprocess.run([*recovery, "--extract", temp / "saved"], check=True)
    note = (temp / "saved/kui-note.txt").read_bytes()
    other = (temp / "saved/emacs-second.txt").read_bytes()
    (out / "recovered-kui-note.txt").write_bytes(note)
    (out / "recovered-emacs-second.txt").write_bytes(other)
    assert note == expected, (note, expected)
    assert other == second, (other, second)
    elf = Path("build/iso_root/boot/emacs.elf").stat().st_size
    archive = Path("build/iso_root/boot/bin.tar").stat().st_size
    assert elf <= 1024 * 1024
    # /bin carries the full program set on this branch (python3, doom, the
    # Dropbear trio, mg and the rest), so the ceiling is the boot-module
    # limit pack-bin.py enforces rather than the base system's footprint.
    assert archive <= 12 * 1024 ** 2
    report = "\n".join([
        f"kui-note.txt sha256 {hashlib.sha256(expected).hexdigest()}",
        f"emacs-second.txt sha256 {hashlib.sha256(second).hexdigest()}",
        f"emacs ELF {elf} bytes; /bin archive {archive} bytes",
        "verified bindings: C-a C-e C-p C-b C-f C-Space M-f C-w C-y M-x C-s C-x C-f C-x C-s C-x b C-x C-c",
        "verified launch paths: emacs file argument, mg alias and Start > Apps > Emacs (mg)",
        "files recovered from the persistent home image after the QEMU run",
    ])
    (out / "verification.txt").write_text(report + "\n")
    (out / "transcript.txt").write_text("\n\n".join(transcript) + "\n")
    print(report)
    print("mg Emacs-key and persistent-home checks passed")
