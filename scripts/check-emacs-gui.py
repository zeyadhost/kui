#!/usr/bin/env python3
"""QEMU gate for real GNU Emacs GUI rendering, keyboard editing, saving and repeated exit."""
import hashlib
from pathlib import Path
import re
import runpy
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
import x11test as xt
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/emacs-gui").resolve()
out.mkdir(exist_ok=True)
codes = {'$':'shift+4','?':'shift+slash','-':'minus',' ':'spc','/':'slash','.':'dot','|':'shift+backslash',
         '>':'shift+dot','<':'shift+comma','&':'shift+7',"'":'apostrophe','=':'equal',':':'shift+semicolon'}

def command(keys, s):
    keys(*(codes.get(c, c) for c in s), 'ret')
    time.sleep(.35)

def ready(name, snap, timeout=240):
    deadline = time.time() + timeout
    path = None
    while time.time() < deadline:
        path = snap(name)
        root = xt.count_box(path, (800, 40, 1200, 650), lambda r, g, b: (r, g, b) in ((0x27, 0x32, 0x40), (0x22, 0x2c, 0x38)))
        white = xt.count_box(path, (8, 90, 670, 630), lambda r, g, b: r == 255 and g == 255 and b == 255)
        toolbar = xt.dark_count(path, (5, 50, 675, 88))
        mode = xt.dark_count(path, (5, 630, 675, 650))
        buffer_text = xt.dark_count(path, (20, 85, 130, 125))
        if root > 10000 and white > 5000 and toolbar > 80 and mode > 20 and buffer_text > 3:
            return path
        time.sleep(4)
    raise AssertionError(('GNU Emacs GUI did not become ready', path,
                          xt.dark_count(path, (5, 50, 675, 88)),
                          xt.dark_count(path, (5, 630, 675, 650)),
                          xt.dark_count(path, (20, 85, 130, 125))))

def terminal_hash(snap, label):
    text = ''.join(rows(snap(label), 640))
    print(text, flush=True)
    matches = re.findall(r'[0-9a-f]{64}', text)
    assert matches, ('sha256sum output not readable', text)
    return matches[-1]

def expected(data):
    return hashlib.sha256(data).hexdigest()

def mouse_helpers(rpc):
    pointer = [640, 360]
    def raw_move(dx, dy):
        events = []
        if dx:
            events.append(dict(type="rel", data=dict(axis="x", value=dx)))
        if dy:
            events.append(dict(type="rel", data=dict(axis="y", value=dy)))
        rpc("input-send-event", events=events)
        time.sleep(.035)
    def move_by(dx, dy, slow=False):
        if not slow:
            xt.move_relative(rpc, dx, dy)
            pointer[0] += dx
            pointer[1] += dy
            return
        while dx or dy:
            sx = max(-2, min(2, dx))
            sy = max(-2, min(2, dy))
            if sx and sy:
                # Alternating axes looks more like a human diagonal drag and
                # avoids QEMU compressing a large batch into one endpoint.
                raw_move(sx, 0)
                raw_move(0, sy)
            elif sx:
                raw_move(sx, 0)
            else:
                raw_move(0, sy)
            dx -= sx
            dy -= sy
        pointer[0] += 0
    def move_to(x, y, slow=False):
        dx, dy = x - pointer[0], y - pointer[1]
        if slow:
            while dx or dy:
                sx = max(-2, min(2, dx))
                sy = max(-2, min(2, dy))
                if sx:
                    raw_move(sx, 0)
                    dx -= sx
                    pointer[0] += sx
                if sy:
                    raw_move(0, sy)
                    dy -= sy
                    pointer[1] += sy
        else:
            move_by(dx, dy)
    def click(x, y, name='left'):
        move_to(x, y)
        xt.button(rpc, True, name)
        xt.button(rpc, False, name)
    return move_to, click

with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp/'state').write_bytes(b'kui-widget-state-v1\n'.ljust(262144, b'\0'))
    with boot(temp, 'emacs-gui', delay=.06, captures=out, controls=True) as (keys, snap, rpc):
        keys('f3')
        time.sleep(.8)
        command(keys, 'echo hi >/home/foo.txt')
        command(keys, '/usr/local/bin/emacs --no-splash /home/foo.txt')

        first = ready('emacs-first', snap)
        assert xt.dark_count(first, (5, 28, 675, 50)) > 30, 'menu bar text missing'
        splash_text = xt.dark_count(first, (150, 150, 600, 600))
        assert splash_text < 80, ('startup splash text still rendered', splash_text)

        move_to, click = mouse_helpers(rpc)
        # Resize the decorated Emacs frame with a real bottom-right mouse drag.
        # The editor must repaint into the newly exposed width rather than
        # leaving checkerboard or stale white pixels.
        move_to(679, 666)
        xt.button(rpc, True)
        move_to(779, 684, slow=True)
        xt.button(rpc, False)
        time.sleep(2)
        resized = snap('emacs-resized')
        expanded = xt.count_box(resized, (690, 110, 755, 600), lambda r, g, b: r == 255 and g == 255 and b == 255)
        assert expanded > 25000, ('Emacs did not redraw into resized frame area', expanded)
        assert xt.dark_count(first, (5, 630, 675, 650)) > 20, 'mode line missing'
        keys('a')
        time.sleep(.5)
        snap('emacs-edited')
        click(154, 70)
        time.sleep(1.5)
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+c')
        time.sleep(4)
        keys('f3')
        time.sleep(.7)
        command(keys, 'sha256sum /home/foo.txt')
        assert terminal_hash(snap, 'emacs-first-hash') == expected(b'ahi\n')

        command(keys, '/usr/local/bin/emacs --no-splash /home/foo.txt')
        second = ready('emacs-second', snap)
        assert xt.dark_count(second, (5, 50, 675, 88)) > 80, 'second frame toolbar missing'
        keys('b')
        time.sleep(.5)
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+s')
        time.sleep(1.5)
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+c')
        time.sleep(4)
        keys('f3')
        time.sleep(.7)
        command(keys, 'sha256sum /home/foo.txt')
        assert terminal_hash(snap, 'emacs-second-hash') == expected(b'bahi\n')
print('GNU Emacs GUI QEMU checks passed')
