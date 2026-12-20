import importlib
import os

mods = (
    'sys os io json re math time pathlib zlib gzip zipfile tarfile bz2 lzma '
    'hashlib hmac secrets base64 binascii pickle csv configparser '
    'xml.etree.ElementTree plistlib sqlite3 ssl ctypes readline curses tkinter '
    'threading queue subprocess asyncio selectors select mmap fcntl termios resource '
    'socket ipaddress urllib.parse decimal fractions statistics random cmath datetime '
    'zoneinfo functools itertools collections typing dataclasses enum argparse logging '
    'unittest pydoc inspect dis traceback unicodedata pyexpat sysconfig ensurepip'
).split()
results = []
for name in mods:
    try:
        importlib.import_module(name)
        results.append(name + ':ok')
    except Exception as exc:
        results.append(name + ':' + type(exc).__name__)

def note(name, fn):
    try:
        fn()
        results.append('use-' + name + ':ok')
    except Exception as exc:
        detail = type(exc).__name__
        if isinstance(exc, OSError):
            detail += '[errno ' + str(exc.errno) + ']'
        results.append('use-' + name + ':' + detail)
        import traceback
        print('probe-failed', name)
        traceback.print_exception(exc)

def compression():
    import gzip, io, tarfile, zipfile, zlib
    assert zlib.decompress(zlib.compress(b'kui')) == b'kui'
    assert gzip.decompress(gzip.compress(b'kui')) == b'kui'
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w') as z:
        z.writestr('x', 'y')
    buf.seek(0)
    with zipfile.ZipFile(buf) as z:
        assert z.read('x') == b'y'
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode='w:gz') as t:
        data = io.BytesIO(b'kui')
        info = tarfile.TarInfo('x')
        info.size = 3
        t.addfile(info, data)
    raw.seek(0)
    with tarfile.open(fileobj=raw, mode='r:gz') as t:
        assert t.extractfile('x').read() == b'kui'

def hashes():
    import base64, binascii, hashlib, hmac, secrets
    assert hashlib.sha256(b'kui').hexdigest() == 'e53423e71e5bac7966d07adaab150d58050314cdfee9ba00f8c2ef08e2519585'
    assert hashlib.blake2s(b'kui').hexdigest() == '898a9287ec3600077540bfc988df73d456be0b43b537dd39bcd4689de5de4594'
    assert hashlib.sha3_256(b'kui').hexdigest() == 'c6f7c6497bf915fa3c09737c14fb81e7830decc7b840a75e8d4f23e1af813a2c'
    assert hmac.new(b'k', b'm', hashlib.sha256).digest()
    assert len(secrets.token_bytes(8)) == 8
    assert base64.b64decode(base64.b64encode(b'kui')) == b'kui'
    assert binascii.crc32(b'kui') == 3722815900

def data_formats():
    import csv, io, pickle, plistlib, xml.etree.ElementTree as ET
    assert pickle.loads(pickle.dumps([1, 2])) == [1, 2]
    rows = list(csv.reader(io.StringIO('a,b\n1,2\n')))
    assert rows == [['a', 'b'], ['1', '2']]
    root = ET.fromstring("<a x='1'>k</a>")
    assert root.attrib['x'] == '1' and root.text == 'k'
    blob = plistlib.dumps(dict(x=[1, 2]))
    assert plistlib.loads(blob)['x'] == [1, 2]

def numeric():
    import cmath, decimal, fractions, random, statistics
    assert decimal.Decimal('0.1') + decimal.Decimal('0.2') == decimal.Decimal('0.3')
    assert fractions.Fraction(1, 3) + fractions.Fraction(1, 6) == fractions.Fraction(1, 2)
    assert statistics.mean([2, 4]) == 3
    assert abs(cmath.sqrt(-1)) == 1
    assert 0 <= random.random() < 1

def threads():
    import queue, threading
    q = queue.Queue()
    q.put(3)
    def work():
        q.put(4)
    t = threading.Thread(target=work)
    t.start()
    t.join()
    assert q.get() + q.get() == 7

def subprocesses():
    import subprocess
    p = subprocess.run(('/bin/echo', 'matrix'), stdout=-1)
    assert p.returncode == 0 and p.stdout == b'matrix\n'

def unix_socketpair():
    import select, socket
    a, b = socket.socketpair()
    try:
        a.setblocking(False)
        b.setblocking(False)
        b.send(b'x')
        poller = select.poll()
        poller.register(a, select.POLLIN)
        assert poller.poll(0)
        assert a.recv(1) == b'x'
    finally:
        a.close()
        b.close()

def signals():
    import signal
    def handler(signum, frame):
        pass
    previous = signal.signal(signal.SIGINT, handler)
    assert previous is not None
    signal.signal(signal.SIGINT, previous)

def event_loop():
    import asyncio, selectors, socket
    async def main():
        loop = asyncio.get_running_loop()
        a, b = socket.socketpair()
        try:
            a.setblocking(False)
            b.setblocking(False)
            received = asyncio.create_task(loop.sock_recv(a, 1))
            await asyncio.sleep(0)
            await loop.sock_sendall(b, b'x')
            assert await asyncio.wait_for(received, 1) == b'x'
            return 5
        finally:
            a.close()
            b.close()
    factory = lambda: asyncio.SelectorEventLoop(selectors.PollSelector())
    with asyncio.Runner(loop_factory=factory) as runner:
        assert runner.run(main()) == 5

def clocks():
    import time
    assert time.time() >= 0 and time.monotonic() >= 0
    assert 0 < time.get_clock_info('monotonic').resolution <= .02
    assert time.get_clock_info('time').resolution <= 1

def polling():
    import os, select
    r, w = os.pipe()
    try:
        os.write(w, b'x')
        poller = select.poll()
        poller.register(r, select.POLLIN)
        assert poller.poll(0)
        assert os.read(r, 1) == b'x'
    finally:
        os.close(r)
        os.close(w)

def select_probe():
    import os, select
    r, w = os.pipe()
    try:
        assert not select.select([r], [], [], 0)[0]
        os.write(w, b'x')
        assert select.select([r], [], [], 0)[0] == [r]
        assert os.read(r, 1) == b'x'
    finally:
        os.close(r)
        os.close(w)

def epoll_probe():
    import select
    ep = select.epoll()
    ep.close()

def memory_map():
    import mmap
    m = mmap.mmap(-1, 4096)
    m[:3] = b'kui'
    m.seek(0)
    assert m.read(3) == b'kui'
    m.close()

def filesystem():
    import os, tempfile
    with tempfile.TemporaryFile() as f:
        f.write(b'kui')
        f.seek(0)
        assert f.read() == b'kui'
    assert os.path.isfile('/lib/python311.zip')

def configuration():
    import sysconfig, zoneinfo
    assert sysconfig.get_config_var('VERSION') == '3.11'
    assert zoneinfo.ZoneInfo is not None

for name, fn in [
    ('compression', compression),
    ('hashes', hashes),
    ('data-formats', data_formats),
    ('numeric', numeric),
    ('threads', threads),
    ('subprocess', subprocesses),
    ('unix-socketpair', unix_socketpair),
    ('signals', signals),
    ('asyncio-poll-selector', event_loop),
    ('clocks', clocks),
    ('poll', polling),
    ('select', select_probe),
    ('epoll', epoll_probe),
    ('mmap', memory_map),
    ('filesystem', filesystem),
    ('configuration', configuration),
]:
    note(name, fn)

with open('/home/matrix.txt', 'w') as f:
    f.write('\n'.join(results) + '\n')
os.sync()
print('matrix-ok')
