#!/usr/bin/env python3
"""QEMU gate for simultaneous real xcb clients and WM mouse interaction."""
import hashlib
from pathlib import Path
import runpy
import tempfile
import time

boot = runpy.run_path("scripts/check-viewers.py")["boot"]
import x11test as xt
rows = runpy.run_path("scripts/terminal-cells.py")["rows"]
out = Path("build/x11").resolve()
out.mkdir(exist_ok=True)
codes = {'$':'shift+4','?':'shift+slash','-':'minus',' ':'spc','/':'slash','.':'dot','|':'shift+backslash',
         '>':'shift+dot','<':'shift+comma','&':'shift+7',"'":'apostrophe','=':'equal',':':'shift+semicolon'}

def command(keys, s):
    # Launching any visible X client raises the X surface. Bring the existing
    # terminal forward before each subsequent shell command so input injection
    # remains deterministic.
    keys('f3')
    time.sleep(.25)
    keys(*(codes.get(c, c) for c in s), 'ret')
    time.sleep(.9)

with tempfile.TemporaryDirectory() as tmp:
    temp = Path(tmp)
    (temp/'state').write_bytes(b'kui-widget-state-v1\n'.ljust(262144, b'\0'))
    with boot(temp, 'x11', delay=.055, captures=out, controls=True) as (keys, snap, rpc):
        keys('f3')
        time.sleep(.8)
        command(keys, 'xdemo copy clipboard-ok &')
        command(keys, 'xdemo one 30 40 0x203060 &')
        command(keys, 'xdemo paste 260 170 0x603020 &')
        time.sleep(4)
        first = snap('x11-clients')
        blue = xt.color_box(first, (0x20, 0x30, 0x60), 10)
        red = xt.color_box(first, (0x60, 0x30, 0x20), 10)
        assert blue and blue[4] > 1500, ('missing first xdemo rectangle', blue)
        assert red and red[4] > 1500, ('missing second xdemo rectangle', red)
        assert xt.dark_count(first, (35, 45, 130, 105)) > 15, 'first xdemo label missing'
        assert xt.dark_count(first, (265, 175, 440, 250)) > 30, 'clipboard text was not pasted into second client'

        pointer = [640, 360]
        def move_by(dx, dy):
            xt.move_relative(rpc, dx, dy)
            pointer[0] += dx
            pointer[1] += dy
        def move_to(x, y):
            move_by(x - pointer[0], y - pointer[1])
        def click(x, y):
            move_to(x, y)
            xt.button(rpc, True)
            xt.button(rpc, False)

        # Drag the second decorated X window by its titlebar using real mouse
        # events. The borderless X surface uses the desktop viewport as its
        # native resolution, so framebuffer coordinates are X coordinates here.
        move_to(350, 158)
        xt.button(rpc, True)
        move_by(90, 45)
        xt.button(rpc, False)
        time.sleep(1)
        moved = snap('x11-drag')
        red0 = xt.color_box(first, (0x60, 0x30, 0x20), 10)
        red2 = xt.color_box(moved, (0x60, 0x30, 0x20), 10)
        assert red2 and red2[4] > 1500, 'second client disappeared after drag'
        assert red2[0] - red0[0] > 45 and red2[1] - red0[1] > 20, ('WM drag did not move client', red0, red2)

        # Resize the same client from the frame's bottom-right resize corner.
        # xdemo redraws its fill proportional to the ConfigureNotify width.
        move_to(552, 338)
        xt.button(rpc, True)
        move_by(60, 40)
        xt.button(rpc, False)
        time.sleep(1)
        resized = snap('x11-resize')
        grown = xt.color_box(resized, (0x60, 0x30, 0x20), 10)
        assert grown and grown[4] > red2[4] + 300, ('WM resize did not grow/redraw client', red2, grown)

        # Exercise focus/click inside the first client and verify both remain
        # composited afterwards.
        click(100, 100)
        time.sleep(.6)
        focus = snap('x11-focus')
        assert xt.color_box(focus, (0x20, 0x30, 0x60), 10)
        assert xt.color_box(focus, (0x60, 0x30, 0x20), 10)
        focused_title = xt.count_box(focus, (26, 16, 234, 40), lambda r, g, b: (r, g, b) == (0x35, 0x5d, 0x84))
        assert focused_title > 3000, ('click did not focus/raise first client', focused_title)

        # Close the first client through its decorated close button. The second
        # client and the X root must remain alive afterwards.
        click(222, 28)
        time.sleep(1)
        closed = snap('x11-close')
        assert not xt.color_box(closed, (0x20, 0x30, 0x60), 10), 'close button did not destroy first client'
        assert xt.color_box(closed, (0x60, 0x30, 0x20), 10), 'second client disappeared when first closed'

        # Open the X root menu with a real right click and use its explicit
        # Exit X11 item. The checkerboard root and taskbar chip must disappear,
        # returning input/display ownership to the normal kui desktop.
        move_to(900, 400)
        xt.button(rpc, True, 'right')
        xt.button(rpc, False, 'right')
        time.sleep(.8)
        menu = snap('x11-rootmenu')
        panel = xt.count_box(menu, (900, 400, 1132, 454), lambda r, g, b: r > 210 and g > 210 and b > 210)
        menu_text = xt.dark_count(menu, (908, 404, 1125, 424))
        assert panel > 3000 and menu_text > 20, ('X root menu did not render', panel, menu_text)
        xt.button(rpc, True)
        xt.button(rpc, False)
        # The first Exit X11 request is graceful only: supporting clients get
        # WM_DELETE_WINDOW and the session stays visible until every client
        # finishes. xdemo does not implement the delete protocol, so the
        # checkerboard root must still be here.
        time.sleep(2)
        pending = snap('x11-exit-pending')
        checker_pending = xt.count_box(pending, (700, 40, 1200, 650), lambda r, g, b: (r, g, b) in ((0x27, 0x32, 0x40), (0x22, 0x2c, 0x38)))
        assert checker_pending > 1000, ('graceful exit request closed the session with live clients', checker_pending)
        # Forced disconnection is the separately confirmed action: a second
        # exit request through the relabeled root-menu item.
        xt.button(rpc, True, 'right')
        xt.button(rpc, False, 'right')
        time.sleep(.8)
        force_menu = snap('x11-forcemenu')
        force_panel = xt.count_box(force_menu, (900, 400, 1132, 454), lambda r, g, b: r > 210 and g > 210 and b > 210)
        assert force_panel > 3000, ('X root menu did not reopen for the force confirm', force_panel)
        xt.button(rpc, True)
        xt.button(rpc, False)
        time.sleep(2)
        exited = snap('x11-exit')
        checker = xt.count_box(exited, (700, 40, 1200, 650), lambda r, g, b: (r, g, b) in ((0x27, 0x32, 0x40), (0x22, 0x2c, 0x38)))
        assert checker < 1000, ('X11 server did not exit back to the kui desktop', checker)
        assert not xt.color_box(exited, (0x60, 0x30, 0x20), 10), 'X client remained visible after server exit'

        # The server remains available as a session endpoint after the visible
        # X desktop is closed: launching a new client reopens it cleanly.
        command(keys, 'xdemo one 80 80 0x203060 &')
        time.sleep(3)
        relaunched = snap('x11-relaunched')
        relaunch_blue = xt.color_box(relaunched, (0x20, 0x30, 0x60), 10)
        assert relaunch_blue and relaunch_blue[4] > 1500, ('X11 did not reopen for a new client after exit', relaunch_blue)
print('X11 QEMU checks passed')
