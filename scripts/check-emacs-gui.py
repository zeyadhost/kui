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

def ready(name, snap, timeout=240, need_text=True):
    deadline = time.time() + timeout
    path = None
    while time.time() < deadline:
        path = snap(name)
        root = xt.count_box(path, (800, 40, 1200, 650), lambda r, g, b: (r, g, b) in ((0x27, 0x32, 0x40), (0x22, 0x2c, 0x38)))
        white = xt.count_box(path, (8, 90, 670, 630), lambda r, g, b: r == 255 and g == 255 and b == 255)
        menu_bar = xt.dark_count(path, (5, 28, 675, 50))
        toolbar = xt.dark_count(path, (5, 50, 675, 88))
        mode = xt.dark_count(path, (5, 630, 675, 650))
        buffer_text = xt.dark_count(path, (20, 85, 130, 125))
        if root > 10000 and white > 5000 and menu_bar > 30 and toolbar > 80 and mode > 20 and (not need_text or buffer_text > 3):
            return path
        time.sleep(4)
    raise AssertionError(('GNU Emacs GUI did not become ready', path,
                          xt.dark_count(path, (5, 50, 675, 88)),
                          xt.dark_count(path, (5, 630, 675, 650)),
                          xt.dark_count(path, (20, 85, 130, 125))))

def crop_hash(path, box):
    x0, y0, x1, y1 = box
    width, height, raw = xt.pixels(path)
    digest = hashlib.sha256()
    for y in range(max(0, y0), min(height, y1)):
        digest.update(raw[y*width*3 + max(0, x0)*3:y*width*3 + min(width, x1)*3])
    return digest.hexdigest()

def terminal_hash(snap, label):
    text = ''.join(rows(snap(label), 640))
    print(text, flush=True)
    matches = re.findall(r'[0-9a-f]{64}', text)
    assert matches, ('sha256sum output not readable', text)
    return matches[-1]

def expected(data):
    return hashlib.sha256(data).hexdigest()

def mouse_helpers(rpc):
    # The Start-menu launcher click calibrates the pointer through the screen
    # edges and leaves it exactly on the Start button.
    pointer = [26, 704]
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
    def click_slow(x, y, name='left'):
        # Tool-bar activation depends on Emacs having seen motion over the
        # highlighted item before ButtonPress. Approach nearby quickly, then
        # cross the last few pixels as ordinary small pointer movements.
        move_to(x + 10, y + 18)
        move_to(x, y, slow=True)
        time.sleep(.7)
        xt.button(rpc, True, name)
        xt.button(rpc, False, name)
    def click_precise(x, y, name='left'):
        move_to(x, y, slow=True)
        time.sleep(.7)
        xt.button(rpc, True, name)
        xt.button(rpc, False, name)
    return move_to, click, click_slow, click_precise

with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp/'state').write_bytes(b'kui-widget-state-v1\n'.ljust(262144, b'\0'))
    with boot(temp, 'emacs-gui', delay=.06, captures=out, controls=True) as (keys, snap, rpc):
        # First launch comes through the real Start-menu launcher before
        # Terminal owns keyboard focus; later launches exercise Terminal.
        # GNU Emacs is the sixth Start entry.
        time.sleep(2)
        # Open Start with a real mouse click; the keyboard arrows and Enter
        # then navigate the menu while it owns focus.
        xt.move_relative(rpc, -2000, 2000)
        xt.move_relative(rpc, 26, -15)
        xt.button(rpc, True)
        xt.button(rpc, False)
        time.sleep(.8)
        keys('down', 'down', 'down', 'down', 'down', 'ret')

        launcher_frame = ready('emacs-start-menu-launch', snap, need_text=False)
        assert xt.dark_count(launcher_frame, (5, 28, 675, 50)) > 30, 'launcher frame menu bar missing'
        # The launcher smoke test intentionally starts Emacs without a file.
        # Quit that scratch frame, then use Terminal for file-backed editing.
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+c')
        time.sleep(4)
        keys('f3')
        time.sleep(.8)
        command(keys, 'echo hi >/home/foo.txt')
        command(keys, 'cat /usr/local/share/emacs/30.1/etc/publicsuffix.txt >/home/scroll.txt')
        command(keys, 'xdemo copy clipboard-ok &')
        command(keys, '/usr/local/bin/emacs --no-splash /home/foo.txt')
        first = ready('emacs-first-file', snap)
        assert xt.dark_count(first, (5, 28, 675, 50)) > 30, 'menu bar text missing'
        splash_text = xt.dark_count(first, (150, 150, 600, 600))
        assert splash_text < 80, ('startup splash text still rendered', splash_text)

        move_to, click, click_slow, click_precise = mouse_helpers(rpc)
        # Resize the decorated Emacs frame with a real bottom-right mouse drag.
        # The editor must repaint into the newly exposed width rather than
        # leaving checkerboard or stale white pixels.
        move_to(679, 666, slow=True)
        xt.button(rpc, True)
        move_to(779, 670, slow=True)
        xt.button(rpc, False)
        deadline = time.time() + 45
        while True:
            time.sleep(4)
            resized = snap('emacs-resized')
            expanded = xt.count_box(resized, (690, 110, 755, 600), lambda r, g, b: r == 255 and g == 255 and b == 255)
            menu = xt.dark_count(resized, (5, 28, 755, 50))
            toolbar = xt.dark_count(resized, (5, 50, 755, 88))
            mode = xt.dark_count(resized, (5, 600, 755, 665))
            text = xt.dark_count(resized, (20, 85, 130, 125))
            if expanded > 25000 and menu > 30 and toolbar > 80 and mode > 20 and text > 3:
                break
            if time.time() >= deadline:
                raise AssertionError(('Emacs did not redraw into resized frame area', expanded, menu, toolbar, mode, text))
        keys('a')
        time.sleep(.5)
        snap('emacs-edited')
        click_slow(153, 70)
        time.sleep(2.5)
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+c')
        time.sleep(4)
        keys('f3')
        time.sleep(.7)
        command(keys, 'sha256sum /home/foo.txt')
        assert terminal_hash(snap, 'emacs-first-hash') == expected(b'ahi\n')

        command(keys, '/usr/local/bin/emacs --no-splash /home/foo.txt &')
        second = ready('emacs-second', snap)
        assert xt.dark_count(second, (5, 50, 675, 88)) > 80, 'second frame toolbar missing'
        # Switch from the file buffer to the existing scratch buffer and back
        # with C-x b RET. The server titlebar pixels are exact evidence that
        # Emacs really changed buffers rather than merely accepting keys.
        title_box = (4, 2, 450, 22)
        file_title_hash = crop_hash(second, title_box)
        keys('ctrl+x')
        time.sleep(.25)
        keys('b')
        time.sleep(.25)
        keys('ret')
        time.sleep(1)
        scratch_title = snap('emacs-scratch-buffer')
        assert crop_hash(scratch_title, title_box) != file_title_hash, 'C-x b did not switch buffers'
        keys('ctrl+x')
        time.sleep(.25)
        keys('b')
        time.sleep(.25)
        keys('ret')
        time.sleep(1)
        back_title = snap('emacs-file-buffer-restored')
        assert crop_hash(back_title, title_box) == file_title_hash, 'C-x b did not restore the file buffer'
        # Start C-x C-f, cancel it with C-g, then invoke a real command through
        # M-x. If C-g failed, the following keys would remain stuck in the
        # filename minibuffer and the mode line would not change.
        mode_box = (5, 630, 675, 650)
        mode_before = crop_hash(back_title, mode_box)
        keys('ctrl+x')
        time.sleep(.25)
        keys('ctrl+f')
        time.sleep(.5)
        keys('z')
        time.sleep(.25)
        keys('ctrl+g')
        time.sleep(.5)
        keys('alt+x')
        time.sleep(.4)
        keys('f', 'u', 'n', 'd', 'a', 'm', 'e', 'n', 't', 'a', 'l', 'minus', 'm', 'o', 'd', 'e', 'ret')
        time.sleep(1.2)
        mode_after = snap('emacs-mx-fundamental-mode')
        assert crop_hash(mode_after, mode_box) != mode_before, 'M-x fundamental-mode did not change the mode line'
        # C-x 5 2 creates a second genuine Emacs frame with independent X11 WM
        # decorations; C-x 5 0 deletes it again.
        keys('ctrl+x')
        time.sleep(.25)
        keys('5')
        time.sleep(.25)
        keys('2')
        time.sleep(2.5)
        two_frames = snap('emacs-two-frames')
        focused_titles = xt.count_box(two_frames, (0, 0, 1280, 688), lambda r, g, b: (r, g, b) == (0x35, 0x5d, 0x84))
        unfocused_titles = xt.count_box(two_frames, (0, 0, 1280, 688), lambda r, g, b: (r, g, b) == (0x4a, 0x4d, 0x52))
        assert focused_titles > 100 and unfocused_titles > 100, ('second Emacs frame did not render decorated frames', focused_titles, unfocused_titles)
        keys('ctrl+x')
        time.sleep(.25)
        keys('5')
        time.sleep(.25)
        keys('0')
        time.sleep(1.5)
        keys('b')
        time.sleep(.5)
        # Save through the real File menu. Lucid menus are ordinary X
        # windows; this exercises menu posting, pointer grabs, hit-testing,
        # item activation, redrawing, and the same save path as C-x C-s.
        click(18, 38)
        time.sleep(1)
        menu_open = snap('emacs-file-menu')
        popup_text = xt.dark_count(menu_open, (4, 52, 285, 270))
        assert popup_text > 150, ('File menu did not render readable items', popup_text)
        click_precise(42, 216)
        time.sleep(2)
        # Drag-select the inserted "bahi" text, verify Emacs's real highlight
        # color, then use M-w to own CLIPBOARD through the X selection path.
        move_to(29, 99, slow=True)
        xt.button(rpc, True)
        move_to(63, 99, slow=True)
        xt.button(rpc, False)
        # Region highlight rendering lags the release while Emacs finishes
        # redisplay, especially under TCG; poll rather than assume fixed timing.
        deadline = time.time() + 40
        while True:
            time.sleep(2)
            selected = snap('emacs-drag-selection')
            selection_pixels = xt.count_box(selected, (25, 88, 75, 112), lambda r, g, b: (r, g, b) == (238, 220, 130))
            if selection_pixels > 25:
                break
            if time.time() >= deadline:
                raise AssertionError(('mouse drag selection did not highlight', selection_pixels))
        keys('alt+w')
        time.sleep(.8)
        # Convert CLIPBOARD with a separate real X client while Emacs is
        # still alive. X selections vanish when their owner exits unless a
        # clipboard manager exists, so this ordering is required by the X11
        # selection model rather than being a test artifact.
        keys('f3')
        time.sleep(.7)
        command(keys, 'sha256sum /home/foo.txt')
        assert terminal_hash(snap, 'emacs-second-hash') == expected(b'bahi\n')
        command(keys, 'xdemo qpaste')
        time.sleep(1.5)
        command(keys, 'sha256sum /home/xdemo-paste.txt')
        assert terminal_hash(snap, 'emacs-xclient-clipboard-hash') == expected(b'bahi')
        # Return keyboard focus to the still-running Emacs frame and quit it.
        click(60, 99)
        time.sleep(.5)
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+c')
        time.sleep(4)
        keys('f3')
        time.sleep(.7)

        # PRIMARY flows the other way: xdemo owns it, Emacs inserts it with a
        # real middle-click, then saves exact bytes to a fresh file. The first
        # xdemo copy client lost ownership when Emacs's drag/M-w claimed PRIMARY
        # and that selection then died with its owner, so re-establish ownership
        # with a fresh client before pasting.
        command(keys, 'xdemo copy clipboard-ok &')
        command(keys, 'echo >/home/paste.txt')
        command(keys, '/usr/local/bin/emacs --no-splash /home/paste.txt')
        ready('emacs-paste-frame', snap, need_text=False)
        click_precise(60, 99)
        time.sleep(.4)
        click_precise(60, 99, 'middle')
        deadline = time.time() + 40
        while True:
            time.sleep(2)
            pasted_frame = snap('emacs-middle-paste')
            pasted_pixels = xt.dark_count(pasted_frame, (25, 85, 190, 120))
            if pasted_pixels > 150:
                break
            if time.time() >= deadline:
                raise AssertionError(('middle-click PRIMARY paste did not render text', pasted_pixels))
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
        command(keys, 'sha256sum /home/paste.txt')
        assert terminal_hash(snap, 'emacs-primary-paste-hash') == expected(b'clipboard-ok\n')

        # Drag Emacs's native X scrollbar in a long file. No keyboard input is
        # involved, so the large pixel change proves the scrollbar itself
        # scrolled and triggered a correct redraw.
        command(keys, '/usr/local/bin/emacs --no-splash')
        ready('emacs-scroll-scratch', snap, need_text=False)
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+f')
        time.sleep(.8)
        keys('s', 'c', 'r', 'o', 'l', 'l', 'dot', 't', 'x', 't', 'ret')
        time.sleep(1)
        ready('emacs-scroll-frame', snap)
        before_scroll = snap('emacs-before-scroll')
        before_hash = crop_hash(before_scroll, (25, 90, 670, 600))
        move_to(12, 105, slow=True)
        xt.button(rpc, True)
        move_to(12, 350, slow=True)
        xt.button(rpc, False)
        time.sleep(2)
        after_scroll = snap('emacs-after-scrollbar-drag')
        after_hash = crop_hash(after_scroll, (25, 90, 670, 600))
        assert after_hash != before_hash, 'scrollbar drag did not change the rendered buffer'
        move_to(400, 300)
        for _ in range(4):
            xt.button(rpc, True, 'wheel-up')
            xt.button(rpc, False, 'wheel-up')
        time.sleep(1.5)
        wheel_scroll = snap('emacs-after-wheel-scroll')
        wheel_hash = crop_hash(wheel_scroll, (25, 90, 670, 600))
        assert wheel_hash != after_hash, 'mouse wheel did not scroll the Emacs buffer'
        keys('ctrl+x')
        time.sleep(.3)
        keys('ctrl+c')
        time.sleep(4)

        # The review-finding scenario end to end: a dirty Emacs buffer and an
        # X session exit request. The session must stay visible while Emacs
        # decides, and only the separately confirmed force request tears it
        # down.
        keys('f3')
        time.sleep(.7)
        command(keys, 'echo dirty >/home/dirty.txt')
        command(keys, '/usr/local/bin/emacs --no-splash /home/dirty.txt')
        ready('emacs-dirty-frame', snap, need_text=False)
        keys('z')
        time.sleep(1)
        keys('ctrl+alt+esc')
        time.sleep(3)
        pending = snap('emacs-exit-pending')
        checker = lambda r, g, b: (r, g, b) in ((0x27, 0x32, 0x40), (0x22, 0x2c, 0x38))
        pending_root = xt.count_box(pending, (700, 40, 1200, 650), checker)
        assert pending_root > 1000, ('exit request closed the session while Emacs had unsaved edits', pending_root)
        # Emacs answered the delete request with its save prompt in the
        # minibuffer instead of dying: dark prompt text on the bottom line.
        time.sleep(2)
        prompted = snap('emacs-exit-save-prompt')
        minibuf = xt.dark_count(prompted, (25, 665, 670, 690))
        assert minibuf > 10, ('Emacs did not surface a prompt after the graceful close request', minibuf)
        # Answer "n" to the save prompts so Emacs can finish on its own, or
        # force the session down with the second exit request either way.
        keys('ctrl+alt+esc')
        time.sleep(3)
        forced = snap('emacs-exit-forced')
        forced_root = xt.count_box(forced, (700, 40, 1200, 650), checker)
        assert forced_root < 1000, ('force-confirmed exit did not close the X session', forced_root)
print('GNU Emacs GUI QEMU checks passed')
