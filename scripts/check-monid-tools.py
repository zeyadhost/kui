"""Offline desktop checks. Run via check-https.py --monid-tools for a private CA and guest."""
import json
import re
import select
import shutil
import struct
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path

OUT = Path("build/monid-tools").resolve()
TARGETS = {
    "weather": ("crawl4ai", "/open-meteo/forecast", 950),
    "help": ("litescrape", "/stackoverflow/search", 150),
    "answers": ("litescrape", "/stackoverflow/answers", 150),
    "issues": ("litescrape", "/github/issues", 150),
    "reddit": ("scrapecreators", "/reddit/search", 1880),
}
TERMS = {"weather": "cairo", "help": "implicit declaration", "answers": 12345,
         "issues": "zeyadhost/kui", "reddit": "osdev"}


def params(app, term):
    if app == "weather":
        return {"body": {"place": term, "days": 7}}
    if app == "issues":
        owner, repo = term.split("/")
        fields = {"owner": owner, "repo": repo, "state": "open", "limit": 7}
    elif app == "answers":
        fields = {"question_id": term, "limit": 7}
    elif app == "help":
        fields = {"q": term, "limit": 7}
    else:
        fields = {"query": term, "sort": "relevance", "filter": "posts", "trim": True}
    return {"queryParams": fields}


def visible(pixels, text):
    # Match Compact glyphs at any position in the window body. Only test
    # opaque strokes and clear gaps, independent of the intermediate shades.
    width = 720
    mask = pixels[1::3].translate(bytes(i < 155 for i in range(256)))
    for weight in ("regular", "semibold"):
        atlas = Path(f"assets/fonts/compact-ui/{weight}.atlas").read_bytes()
        count, baseline, height = struct.unpack_from("<HBB", atlas)
        rows = [bytearray(width) for _ in range(height)]
        pen = 0
        for c in text:
            _, offset, w, h, left, top, advance = struct.unpack_from(
                "<HHBBbbB", atlas, 4 + (ord(c) - 32)*9)
            start = 4 + count*9 + offset
            for i in range(h):
                for j in range(w):
                    x = pen + left + j
                    if x >= 0:
                        row = rows[baseline + top + i]
                        row[x] = max(row[x], atlas[start + i*w + j])
            pen += advance
        ink = [i for i, row in enumerate(rows) if max(row) >= 210]
        assert ink
        pattern = [bytes(1 if a >= 210 else 0 if a <= 20 else ord(".") for a in row[1:pen-1])
                   for row in rows[ink[0]:ink[-1]+1]]
        gap = f".{{{width - len(pattern[0])}}}".encode()
        if re.search(gap.join(pattern), mask):
            return True
    return False


def result_frames():
    # Keep the untouched full screenshots too. The result area excludes
    # the blinking input caret, the desktop clock and the live heap graphs.
    stable = OUT / "results"
    stable.mkdir(exist_ok=True)
    for name in ("forecast", "filtered", "questions", "answers", "untrusted",
                 "issues", "pull-request", "saved", "exists", "limit", "timeout"):
        subprocess.run([shutil.which("magick") or "convert", OUT / f"{name}.png",
                        "-crop", "720x426+280+171", "+repage", "-strip",
                        stable / f"{name}.png"], check=True)


def check(boot, temp, devices, iso, editor, disk, token, udp, tcp, context):
    OUT.mkdir(parents=True, exist_ok=True)
    udp.settimeout(6)
    tcp.settimeout(6)

    def quiet():
        assert not select.select([udp, tcp], [], [], .35)[0], "unexpected network request"

    def exchange(app, op, term=None, *, price=None, kind="PER_CALL", output=None, timeout=False):
        dns, addr = udp.recvfrom(1024)
        assert dns[12:] == b"\x03api\x05monid\x02ai\0\0\1\0\1"
        udp.sendto(dns[:2] + bytes.fromhex("81800001000100000000") + dns[12:] +
                   bytes.fromhex("c00c000100010000003c00040a000202"), addr)
        sock, _ = tcp.accept()
        sock.settimeout(6)
        provider, endpoint, quote = TARGETS[app]
        expected = {"provider": provider, "endpoint": endpoint}
        result = dict(expected, price={"type": kind, "amount": {
            "currency": "USD", "value": (price or quote)/1_000_000}})
        if op == "run":
            expected.update(input=params(app, term or TERMS[app]), maxCost=quote/1_000_000)
            billed = 949 if app == "weather" else quote
            result.update(status="COMPLETED", providerResponse={"httpStatus": 200},
                          output=output, billing={"reportedCost": {
                              "currency": "USD", "unit": "MICRO_DOLLAR", "value": billed}})
        with sock, context.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as src:
            assert src.readline() == f"POST /v1/{op} HTTP/1.1\r\n".encode()
            headers = dict(line.rstrip().split(b": ", 1) for line in iter(src.readline, b"\r\n"))
            assert headers[b"Host"] == b"api.monid.ai"
            assert headers[b"Authorization"] == b"Bearer " + token
            assert json.loads(src.read(int(headers[b"Content-Length"]))) == expected, (app, op)
            if timeout:
                # A silent peer after purchase must not cause a second POST.
                tls.settimeout(55)
                assert not tls.recv(1)
                return
            raw = json.dumps(result).encode()
            tls.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n" % len(raw) + raw)

    @contextmanager
    def session(label):
        with boot(temp, label, devices=devices, captures=OUT, boot_iso=iso,
                  delay=.095, controls=True) as (keys, snap, rpc):
            editor["view"]["park_pointer"](rpc)
            yield keys, snap
            quiet()
        assert token not in (OUT/f"{label}.log").read_bytes()

    def launch(app):
        keys("meta_l", "ret")
        time.sleep(.3)
        keys("ctrl+a", "slash", *app, "ret")
        quiet()

    def submit(term):
        code = {" ": "spc", "/": "slash"}
        keys("ctrl+a", *(code.get(c, c) for c in term), "ret", "ret")

    def see(name, *labels):
        deadline = time.monotonic() + 4
        while True:
            image = editor["region"](snap(name), "720x460+280+145")
            missing = [label for label in labels if not visible(image, label)]
            if not missing:
                return
            assert time.monotonic() < deadline, (name, missing)

    with session("no-key") as (keys, snap):
        # Only the legacy CLI credential exists. Desktop requests must refuse.
        for app in ("weather", "help", "issues"):
            launch(app)
            submit(TERMS[app])
            see(f"{app}-offline", "Sample", "Save a Monid key")
            quiet()
            keys("esc")
        editor["enter"](keys, "monid", token)
    editor["verify_disk"](disk, "monid", token)

    with session("apps") as (keys, snap):
        launch("weather")
        submit(TERMS["weather"])
        snap("pending")
        exchange("weather", "inspect")
        days = [{"date": f"2026-12-{19+i}", "weather": w, "temp_max": t, "precipitation_chance": r}
                for i, (t, r, w) in enumerate([(30.2, 12, "Clear"), (28, 28, "Cloudy"),
                                                (21, 72, "Rain"), (22, 60, "Rain"),
                                                (25, 32, "Cloudy"), (26, 18, "Clear"),
                                                (28, 6, "Clear")])]
        exchange("weather", "run", output={"rows": days})
        see("forecast", "Verified $0.000950", "Charged $0.000949", "Clear")
        keys("ret", "up", "pgdn")
        see("filtered", "Charged $0.000949")
        # A local edit must change the view below the field and status, not
        # just move the blinking caret. The quiet socket check excludes a refetch.
        def body(name):
            return editor["region"](OUT/f"{name}.png", "660x300+310+211")
        assert body("filtered") != body("forecast")
        quiet()
        keys("esc")
        launch("resume")
        time.sleep(1.2)
        assert b"message resumed" in (OUT/"apps.log").read_bytes()
        quiet()
        keys("esc")

        launch("help")
        submit(TERMS["help"])
        exchange("help", "inspect")
        questions = [{"question_id": 12345, "title": "<b>Header</b> &amp; declarations",
                          "score": 13, "answer_count": 2},
                     {"question_id": 12346, "title": "How do function prototypes work?",
                          "score": 4, "answer_count": 1}]
        exchange("help", "run", output={"questions": questions})
        see("questions", "Verified $0.000150", "Header & declarations")
        keys("ret", "down", "up", "tab")
        quiet()
        keys("ret", "ret")
        exchange("answers", "inspect")
        answers = [{"answer_id": 87, "score": 16, "is_accepted": True,
                        "body": "<p>Include the header before calling the function.</p>"},
                   {"answer_id": 91, "score": 5, "is_accepted": False,
                        "body": "<code>@Run(other)</code> must be inert display text."}]
        exchange("answers", "run", output={"answers": answers})
        see("answers", "Charged $0.000150", "Include the header")
        keys("down")
        see("untrusted", "@Run(other)")
        quiet()
        keys("esc")

        launch("issues")
        submit(TERMS["issues"])
        exchange("issues", "inspect")
        issues = [{"number": 321, "title": "<b>Fix cursor</b> &amp; wrap", "comments": 8, "state": "open", "is_pull_request": False},
                  {"number": 322, "title": "Improve startup", "comments": 2, "state": "open", "is_pull_request": True}]
        exchange("issues", "run", output={"issues": issues})
        see("issues", "Charged $0.000150", "Fix cursor & wrap")
        keys("ret", "down")
        see("pull-request", "Pull request", "Improve startup")
        keys("up", "tab", "pgdn")
        snap("review")
        keys("esc")
        quiet()
        keys("pgdn", "ret")
        see("saved", "Saved /home/worklist.md")
        keys("pgdn", "ret")
        see("exists", "already exists")
        keys("esc")

        launch("reddit")
        submit(TERMS["reddit"])
        exchange("reddit", "inspect")
        exchange("reddit", "run", output={"posts": [{
            "title": "The fifth slot", "author": "guest", "subreddit": "osdev", "score": 1}]})
        see("last-slot", "The fifth slot")
        keys("esc")
        launch("weather")
        submit("london")
        see("limit", "Boot budget exhausted")
        quiet()
    records = editor["snapshots"](disk)
    worklist = records[max(records)]["/home/worklist.md"]
    assert worklist == b"# Worklist for `zeyadhost/kui`\n\n- [ ] Issue #321 Fix cursor \\& wrap\n"
    assert token not in worklist
    assert all(b"@Run(other)" not in (value or b"") for value in records[max(records)].values())

    with session("refusals") as (keys, snap):
        launch("weather")
        for term, options, error in [
                ("berlin", {"price": 951}, "Price changed"),
                ("paris", {"kind": "PER_RESULT"}, "fixed-price")]:
            submit(term)
            exchange("weather", "inspect", **options)
            see(term, "Sample", error)
            quiet()
        for term, output, message in [
                ("rome", {"rows": []}, "No results"),
                ("oslo", {"rows": [{"date": "bad"}]}, "Malformed"),
                ("nice", {"rows": [], "padding": "x" * 262144}, "too large")]:
            submit(term)
            exchange("weather", "inspect")
            exchange("weather", "run", term, output=output)
            see(term, message)
            quiet()

    with session("timeout") as (keys, snap):
        launch("weather")
        submit(TERMS["weather"])
        exchange("weather", "inspect")
        exchange("weather", "run", timeout=True)
        see("timeout", "Sample", "Timed out")
        quiet()
    result_frames()
    print("Desktop Monid local TLS, snapshots, worklist, price and budget refusals passed")
