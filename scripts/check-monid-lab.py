"""Local CA and fake key only. Exercise the real lab client and receipt in KVM."""

import json
import re
import runpy
import secrets
import select
import shutil
import socket
import ssl
import subprocess
import tempfile
import threading
from pathlib import Path

lab = runpy.run_path("scripts/check-wifi-https.py")
setup = runpy.run_path("scripts/setup-lab-log.py")


def exchange(server, context, token, path, price, failed, log=None):
    conn, _ = server.accept()
    conn.settimeout(6)
    with conn, context.wrap_socket(conn, server_side=True) as tls:
        stream = tls.makefile("rb")
        assert stream.readline() == f"POST /v1/{path} HTTP/1.1\r\n".encode()
        headers = dict(line.strip().split(b": ", 1) for line in iter(stream.readline, b"\r\n"))
        assert headers[b"Host"] == b"api.monid.ai"
        assert headers[b"Authorization"] == b"Bearer " + token
        body = json.loads(stream.read(int(headers[b"Content-Length"])))
        who = {"provider": "litescrape", "endpoint": "/github/releases"}
        if path == "inspect":
            assert body == who
            reply = dict(
                **who, price={"type": "PER_CALL", "amount": {"value": price, "currency": "USD"}}
            )
        else:
            assert "Monid: pending /github/releases, quoted $0.000150" in log.read_text()
            assert body == dict(
                **who,
                maxCost=0.00015,
                input={"queryParams": {"owner": "zeyadhost", "repo": "kui", "limit": 1}},
            )
            reply = dict(
                **who,
                status="FAILED" if failed else "COMPLETED",
                providerResponse={"httpStatus": 200},
                billing={"reportedCost": {"unit": "MICRO_DOLLAR", "currency": "USD", "value": 124}},
                output={
                    "releases": [{"tag_name": "v0.2.1", "body": '")\nroot = FsWrite(' + token.decode()}]
                },
            )
        data = json.dumps(reply).encode()
        tls.sendall(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"
            + f"{len(data):x}\r\n".encode()
            + data
            + b"\r\n0\r\n\r\n"
        )


def test(tmp, server):
    (tmp / "state").write_bytes(b"kui-widget-state-v1\n".ljust(262144, b"\0"))
    server.bind(("127.0.0.1", 0))
    server.listen(1)
    server.settimeout(18)
    build = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    setup["build"]()
    token, phrase = secrets.token_hex(48).encode(), secrets.token_hex(8)
    record = setup["seal"](token, phrase.encode(), True)
    assert token not in record
    lab["image"](tmp, server.getsockname()[1], build, record, monid=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(tmp / "api.monid.ai.pem", tmp / "api.monid.ai.key")
    offline = None
    # Exercise both a changed quote within the client cap and a price above it.
    refusals = {"changed": 0.000151, "expensive": 0.003}
    for case in ["nolease", "meter", *refusals, "failed", "spent", "nokey"]:
        calls = []

        def serve(case=case, calls=calls):
            if case == "nolease":
                return
            lab["type_hidden"](tmp, "" if case == "nokey" else phrase, monid=True)
            if case in ("spent", "nokey", "nolease"):
                return
            exchange(
                server, context, token, "inspect", refusals.get(case, 0.00015), False
            )
            calls.append("inspect")
            if case not in refusals:
                exchange(server, context, token, "run", None, case == "failed", tmp / "tls.log")
                calls.append("run")

        iso = case if case in ("spent", "nokey", "nolease") else "meter"
        for f in ("keys", "tls.log"):
            (tmp / f).unlink(missing_ok=True)
        thread = threading.Thread(target=serve, daemon=True)
        thread.start()
        with lab["boot"](
            tmp,
            "tls",
            captures=tmp,
            boot_iso=tmp / (iso + ".iso"),
            devices=(
                "-netdev",
                "user,id=test",
                "-device",
                "virtio-net-pci,netdev=test,disable-legacy=on",
                "-monitor",
                f"unix:{tmp / 'keys'},server=on,wait=off",
            ),
        ) as (_, snap):
            thread.join(2)
            log = (tmp / "tls.log").read_text()
            assert token.decode() not in log and phrase not in log and "Authorization" not in log
            assert "[home] RAM only" in log and not thread.is_alive()
            assert not select.select([server], [], [], 0)[0]
            expected = [] if case in ("spent", "nokey", "nolease") else ["inspect"]
            if case in ("meter", "failed"):
                expected.append("run")
            assert calls == expected
            reserved = case in ("meter", "failed", "spent")
            assert f"fixture-reserved {str(reserved).lower()}" in log
            if case == "changed":
                assert "price changed, run refused" in log
            assert ("Monid: pending" in log) == ("run" in calls)
            assert ("Monid: COMPLETED" in log) == (case == "meter")
            code = re.search(r"fixture-code ([A-Z2-7]{8})", log)[1]
            if case == "meter":
                assert log.index("Monid: pending") < log.index("Monid: COMPLETED")
                assert code != offline
            else:
                offline = offline or code
                assert code == offline
            if case in ("meter", "nokey"):
                dest = Path("build") / ("monid-" + case + ".pwg")
                subprocess.run(
                    [
                        "cargo",
                        "run",
                        "--quiet",
                        "--locked",
                        "-p",
                        "openui-core",
                        "--example",
                        "openui-paper",
                        "--",
                        "--monid",
                        code,
                        "--file",
                        dest,
                    ],
                    check=True,
                )
                assert dest.read_bytes()[:4] == b"RaS2"
                shutil.copyfile(snap(case), Path("build") / ("monid-" + case + ".png"))
            print(case, calls, code, flush=True)


with tempfile.TemporaryDirectory() as folder, socket.socket() as server:
    test(Path(folder), server)
