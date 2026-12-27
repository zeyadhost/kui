"""Exercise Compact Files in QEMU. Run after make iso, optionally with --small
for the 800x600 pass alone. Captures go to build/files-tests/.
"""
import argparse
import re
import runpy
import shutil
import struct
import subprocess
import tempfile
import time
import zlib
from pathlib import Path

from compact_pixels import colour, icon

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
prepare = runpy.run_path("scripts/make-home.py")["prepare"]
snapshots = runpy.run_path("scripts/recover-home.py")["snapshots"]
out = Path("build/files-tests").resolve()
out.mkdir(exist_ok=True)
note = b"Keep the source intact.\n"


def seed(disk):
    """One committed KUIHOME1 snapshot, including the approved design's sample data."""
    prepare(disk, 4 * 1024 * 1024)
    club = "Projects/Radio Club/"
    payload = bytearray()

    def add(name, data=None):
        path = ("/home/" + name).encode()
        mode = 0o40755 if data is None else 0o100644
        payload.extend(struct.pack("<5I", mode, 1000, 1000, len(path), len(data or b"")))
        payload.extend(path)
        payload.extend(data or b"")

    for path in ("Projects", club[:-1], "work", "work/a", "work/b", "work/c", "work/d"):
        add(path)
    add("work/original.txt", note)
    add("work/d/ticket.txt", b"Old data")
    for folder in ("Antennas", "Archive", "Contacts", "Field day", "Manuals", "Recordings"):
        add(club + folder)
    for name, size in (
        ("Band plan.txt", 2468), ("Call signs.csv", 9382), ("Club meeting.txt", 842),
        ("Equipment.csv", 3104), ("Field day roster.csv", 746), ("Frequency log.csv", 32105),
        ("Inventory.csv", 4823), ("Membership.txt", 906), ("Net schedule.txt", 1975),
        ("Parts list.csv", 673), ("QSL cards.txt", 1720), ("Radio check.txt", 352),
        ("Relay log.csv", 6042), ("Repeater list.txt", 928), ("Station layout.txt", 805),
        ("Weekend net.txt", 220), ("Wire lengths.csv", 3213),
    ):
        add(club + name, (name + "\n").encode().ljust(size))
    add(club + "Field day antenna measurements and tuning notes.txt", (
        b"Field day  /  20 m dipole\n\nStart with two 5.1 m legs.\n"
        b"Raise the centre to 8 m before\ntaking the first reading.\n\n"
        b"14.050 MHz     SWR 1.6\n14.200 MHz     SWR 1.2\n14.350 MHz     SWR 1.4\n"
    ).ljust(1284))
    header = struct.pack("<8sQI", b"KUIHOME1", 2, len(payload))
    with disk.open("r+b") as volume:
        volume.seek(512)
        volume.write((header + struct.pack("<I", zlib.crc32(header + payload))).ljust(512, b"\0"))
        volume.write(payload)


def small_iso(temp):
    root = temp / "iso"
    shutil.copytree("build/iso_root", root)
    config = root / "boot/limine/limine.conf"
    config.write_text(config.read_text().replace(
        "    protocol: limine", "    protocol: limine\n    resolution: 800x600x32", 1))
    image = temp / "small.iso"
    subprocess.run(["xorriso", "-as", "mkisofs", "-R", "-r", "-J", "-b",
                    "boot/limine/limine-bios-cd.bin", "-no-emul-boot", "-boot-load-size", "4",
                    "-boot-info-table", root, "-o", image], check=True, stderr=subprocess.PIPE)
    return image


def capture(name):
    path = snap(name)
    raw = subprocess.check_output([shutil.which("magick") or "convert", path, "-depth", "8", "rgb:-"])
    assert len(raw) == width * height * 3, (name, len(raw))
    return raw


def sample(frame, x, y):
    i = ((top + y) * width + left + x) * 3
    return int.from_bytes(frame[i:i+3], "big")


def pixel(frame, x, y, role):
    actual = sample(frame, x, y)
    assert actual == colour(role), (x, y, hex(actual), role)


def sprite(frame, x, y, slot, bg="face", size=16):
    icon(lambda u, v: sample(frame, u, v), x, y, slot, colour(bg), size)


def region(frame, x, y, dx, dy):
    start = (top+y)*width + left+x
    return b"".join(frame[i*3:(i+dx)*3] for i in range(start, start+dy*width, width))


def label(frame, text, bold=False):
    """Require the exact native Helvetica ink mask, including inter-letter spacing."""
    font = "bold" if bold else "regular"
    atlas = Path(f"assets/fonts/helvetica/{font}.atlas").read_bytes()
    count, baseline, height = struct.unpack_from("<HBB", atlas)
    mask = [bytearray(width) for _ in range(height)]
    pen = 0
    for ch in text:
        code, offset, dx, dy, x, y, advance = struct.unpack_from(
            "<HHBBbbB", atlas, 4 + (ord(ch)-32)*9)
        assert code == ord(ch)
        base = 4 + count*9 + offset
        for i in range(dx*dy):
            if atlas[base+i] and pen+x+i%dx >= 0:
                mask[baseline+y+i//dx][pen+x+i%dx] = 1
        pen += advance
    gap = f".{{{width-pen+2}}}".encode()
    pattern = gap.join(row[1:pen-1] for row in mask)
    assert re.search(pattern, frame[1::3].translate(bytes(i > 150 for i in range(256)))), text


def move(x, y):
    rpc("input-send-event", events=[
        {"type": "abs", "data": {"axis": axis, "value": round(pos * 32767 / limit)}}
        for axis, pos, limit in (("x", left+x, width-1), ("y", top+y, height-1))])
    time.sleep(.22)


def button(down, which="left"):
    rpc("input-send-event", events=[{"type": "btn", "data": {"button": which, "down": down}}])
    time.sleep(.22)


def click(x, y, which="left"):
    move(x, y)
    button(True, which)
    button(False, which)


def enter_folder(index):
    click(208, 156 + index * 20)
    keys("ret")


def chrome(frame, w):
    pixel(frame, 4, 4, "accent")
    sprite(frame, 224, 52, 48)
    sprite(frame, 78, 97, 59, "field")
    pixel(frame, 8, 124, "shadow")
    pixel(frame, w-9, 124, "highlight")


def gallery(small):
    enter_folder(0)  # Projects
    enter_folder(0)  # Radio Club
    move(480, 68)
    normal = capture("compact" if small else "normal")
    chrome(normal, w)
    label(normal, "24 items")
    sprite(normal, 164, 148, 45, "field")
    sprite(normal, 164, 268, 46, "field")
    click(240, 356)
    click(w-38, 66)
    move(480, 68)
    preview = capture("compact-preview" if small else "preview")
    pixel(preview, 410, 356, "accent")
    label(preview, "20 m dipole")
    sprite(preview, w-218, 156, 46, "face", 32)
    sprite(preview, 16 if small else 164, 348, 46, "accent")
    click(w-38, 66)
    click(470, 488)
    click(w-106, 66)
    move(480, 68)
    grid = capture("compact-icons" if small else "icons")
    pixel(grid, w-130, 56, "checked")
    sprite(grid, 201, 134, 45, "field", 32)
    click(w-166, 66)


def controls():
    move(42, 65)
    button(True)
    disabled = capture("disabled")
    button(False)
    pixel(disabled, 10, 52, "face")
    assert colour("disabled").to_bytes(3, "big") in region(disabled, 16, 70, 46, 16)
    move(208, 66)
    hover = capture("hover")
    pixel(hover, 196, 50, "highlight")
    pixel(hover, 198, 54, "hover")
    button(True)
    held = capture("held")
    pixel(held, 196, 50, "shadow")
    pixel(held, 198, 54, "press")
    sprite(held, 225, 53, 48, "press")
    move(365, 66)
    button(False)
    pixel(capture("cancelled"), 340, 54, "hover")
    keys("down")
    focus = capture("focused")
    pixel(focus, 420, 156, "accent")
    pixel(focus, 421, 149, "ink")
    pixel(focus, 420, 149, "accent")
    pixel(focus, 420, 162, "ink")
    move(210, 176)
    pixel(capture("row-hover"), 420, 176, "hover")
    button(True)
    pixel(capture("row-press"), 420, 176, "checked")
    button(False)
    selected = capture("row-selected")
    pixel(selected, 420, 176, "accent")
    pixel(selected, 420, 156, "field")
    sprite(selected, 164, 168, 45, "accent")
    keys("esc")


def copy_tree():
    keys("m")
    label(capture("key-m"), "Folder name")
    keys("esc", "2")
    pixel(capture("key-2"), w-130, 56, "checked")
    keys("1")
    pixel(capture("key-1"), w-170, 56, "checked")
    keys("down", "p")
    label(capture("key-p"), "File details", True)
    keys("p", "ctrl+r")
    pixel(capture("key-refresh"), 420, 156, "accent")
    click(50, 184)
    label(capture("root"), "home")
    keys("ctrl+l", "slash", *"home", "ret")
    label(capture("address"), "Projects")
    keys("down", "ctrl+c", "down", "ret", "ctrl+v")
    time.sleep(.75)
    label(capture("tree"), "Copied Projects")
    click(48, 160)


def operations():
    click(50, 160)  # Home
    enter_folder(1)  # work
    click(215, 236)
    keys("f2")
    snap("rename")
    keys(*"ticket", "dot", *"txt", "ret")
    # All three Paste entry points must copy actual bytes. Cut then moves
    # the last copy to d, leaving the renamed source and the other two copies.
    for index in range(3):
        click(215, 236)
        keys("ctrl+c")
        enter_folder(index)
        if index == 0:
            keys("ctrl+v")
        elif index == 1:
            click(60, 38)
            snap("edit")
            click(100, 108)
        else:
            click(255, 210, "right")
            snap("background")
            click(320, 270)
        pixel(capture("paste-" + "abc"[index]), 410, 156, "accent")
        if index == 2:
            keys("ctrl+x")
        keys("backspace")
    enter_folder(3)
    keys("ctrl+v")
    label(capture("replace"), "Replace the existing")
    keys("ret")  # Cancelling retains the cut source and the original destination.
    label(capture("unchanged"), "8 B")
    keys("ctrl+v", "tab", "ret")
    pixel(capture("move-result"), 410, 156, "accent")
    click(226, 64)
    snap("new-folder")
    keys(*"notes", "ret", "ctrl+n", *"draft", "dot", *"txt", "ret")
    keys("alt+ret")
    label(capture("properties"), "Modified")
    keys("esc", "delete")
    label(capture("delete-draft"), "draft.txt")
    keys("tab", "ret")
    click(48, 160)
    copy_tree()
    enter_folder(0)
    enter_folder(0)
    resize()
    keys("q")
    time.sleep(.45)
    location = ("slash", *"home", "slash", *"work", "slash", "d", "ret")
    keys(*"ls", "spc", *location)
    lines = rows(snap("check"), shell=True)
    assert {"notes/", "ticket.txt"} <= set(" ".join(lines).split()), lines
    keys(*"files", "spc", *location)
    tty = " ".join(rows(snap("terminal-files"), shell=False))
    assert "/home/work/d" in tty and "ticket.txt" in tty and "notes" in tty, tty
    keys("q")
    time.sleep(.45)
    keys("f2")
    hidden = capture("monitor-hidden")
    keys("f2")
    shown = capture("monitor-restored")
    assert sample(hidden, 1000-left, 33-top) != colour("accent")
    pixel(shown, 1000-left, 33-top, "accent")


def verify(disk, before):
    generations = snapshots(disk)
    tree = generations[max(generations)]
    assert {p: data for p, data in tree.items() if p.startswith("/home/Projects")} == {
        p: data for p, data in before.items() if p.startswith("/home/Projects")}
    work = {p.removeprefix("/home/work/"): data for p, data in tree.items()
            if p.startswith("/home/work/")}
    expected = dict.fromkeys(("a", "b", "c", "d", "d/notes"))
    for directory in ("", "a/", "b/", "d/"):
        expected[directory + "ticket.txt"] = note
    expected.update({p.removeprefix("/home/"): data for p, data in before.items()
                     if p.startswith("/home/Projects")})
    assert work == expected, work


def navigation():
    click(238, 136)
    label(capture("descending"), "Wire lengths.csv")
    click(238, 136)
    keys("end")
    click(385, 476)  # Clear focus dots over the glyph mask on the last visible row.
    scrolled = capture("scrolled")
    label(scrolled, "Wire lengths.csv")
    pixel(scrolled, 420, 476, "accent")
    keys("home")
    click(208, 256)
    pixel(capture("recordings"), 420, 256, "accent")
    keys("ret")
    move(480, 68)
    empty = capture("empty")
    pixel(empty, 420, 156, "field")
    click(36, 64)  # Back
    pixel(capture("back"), 420, 256, "accent")
    click(96, 64)  # Forward
    move(480, 68)
    assert region(capture("forward"), 156, 124, 716, 368) == region(empty, 156, 124, 716, 368)
    keys("alt+left")
    pixel(capture("alt-back"), 420, 256, "accent")
    keys("alt+right")
    assert region(capture("alt-forward"), 156, 124, 716, 368) == region(empty, 156, 124, 716, 368)
    click(156, 64)  # Up
    keys("ctrl+f", *"field", "ctrl+l")
    path = capture("path")
    pixel(path, 73, 95, "bright")
    sprite(path, 164, 148, 45, "field")
    sprite(path, 164, 168, 46, "field")
    sprite(path, 164, 188, 46, "field")
    pixel(path, 170, 216, "field")
    keys("esc")
    click(w-20, 105)
    click(329, 316, "right")
    move(437, 376)
    context = capture("context")
    pixel(context, 308, 316, "accent")
    pixel(context, 336, 376, "accent")
    keys("esc", "delete")
    move(480, 68)
    delete = capture("delete")
    keys("ret")  # Cancel must have initial focus
    pixel(capture("cancel-delete"), 308, 316, "accent")
    click(308, 316)
    sprite(capture("retained"), 164, 308, 46, "accent")
    keys("ctrl+x")
    click(68, 209)  # Temporary
    keys("ctrl+v")
    move(480, 68)
    blocked = capture("move")
    label(delete, "Delete file", True)
    label(blocked, "Copy here")
    keys("tab", "ret")
    label(capture("copied-here"), "Club meeting.txt")
    keys("ctrl+l", "slash", *"missing", "ret")
    label(capture("missing"), "no longer available")
    keys("esc")


def resize():
    global left, top
    move(w-10, 510)
    button(True)
    move(490, 290)
    button(False)
    move(420, 62)
    minimum = capture("minimum")
    chrome(minimum, 560)
    sprite(minimum, 16, 148, 45, "field")
    click(524, 15)
    left, top = 0, 0
    maximized = capture("maximized")
    chrome(maximized, width)
    sprite(maximized, 164, 148, 45, "field")
    pixel(maximized, width-9, height-59, "highlight")
    click(width-36, 15)
    left, top = 200, 85
    chrome(capture("restored"), 560)


def run(small):
    global width, height, left, top, w, keys, snap, rpc
    width, height = (800, 600) if small else (1280, 720)
    w = min(880, width-24)
    left, top = (width-w)//2, (height-30-520)//2
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        (temp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
        disk = temp / "home"
        seed(disk)
        before = snapshots(disk)[2]
        devices = ("-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0",
                   "-drive", f"file={disk},format=raw,if=none,id=home",
                   "-device", "virtio-blk-pci,drive=home")
        media = None
        if small:
            media = temp / "data.iso"
            data = runpy.run_path("scripts/make-data.py")
            data["build_data_iso"](media)
        with boot(temp, "files-" + str(width), image=media, devices=devices, controls=True, captures=out,
                  boot_iso=small_iso(temp) if small else None, delay=.1) as (keys, snap, rpc):
            keys("f3")
            time.sleep(.5)
            keys(*"files", "spc", "minus", "g", "ret")
            time.sleep(.65)
            if not small:
                controls()
            gallery(small)
            if not small:
                navigation()
                operations()
            else:
                # Imported Data is readable but has no statvfs accounting.
                click(55, 234)
                label(capture("data"), "metrics.csv")
                click(210, 156)
                keys("ctrl+x")
                click(55, 160)
                keys("ctrl+v")
                label(capture("data-move"), "Copy here")
                keys("tab", "ret")
                label(capture("data-copied"), "Copied metrics.csv")
        if small:
            generations = snapshots(disk)
            imported = data["SAMPLE_FILES"]["metrics.csv"].encode()
            assert generations[max(generations)] == {**before, "/home/metrics.csv": imported}
        else:
            verify(disk, before)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    size = parser.add_mutually_exclusive_group()
    size.add_argument("--small", action="store_true")
    size.add_argument("--large", action="store_true")
    args = parser.parse_args()
    if not args.small:
        run(False)
    if not args.large:
        run(True)
    print("Graphical Files checks passed")
