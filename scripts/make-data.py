#!/usr/bin/env python3
"""Generate a read-only ISO9660 data disk image for kui."""

import argparse
import os
import re
import shutil
import subprocess
import tempfile
import uuid
from pathlib import Path

SECTOR_SIZE = 2048
PVD_OFFSET = 16 * SECTOR_SIZE

SAMPLE_SERVER_LOG = """\
00:01:02Z INFO  api-gateway   startup complete listen=8080 us-east
00:01:05Z INFO  db-proxy      pool initialized active=8 idle=16 us-east
00:01:14Z INFO  api-gateway   GET /v1/health status=200 ms=4
00:01:28Z INFO  auth-svc      session check ok status=200 ms=11
00:01:41Z WARN  cache-node    eviction spike keys_evicted=412 hit_rate=0.81 eu-west
00:01:55Z ERROR db-proxy      query timeout table=invoices elapsed_ms=3004 us-east
00:01:56Z ERROR api-gateway   POST /v1/invoices status=504 db-proxy ms=3012
00:02:09Z INFO  search-idx    segment merge finished docs=14200 ms=89
00:02:23Z WARN  billing-worker retry scheduled job=4819 attempt=2 backoff_ms=500
00:02:37Z ERROR billing-worker ledger write failed job=4819 timeout eu-west
00:02:51Z INFO  api-gateway   GET /v1/orders status=200 ms=19
00:03:04Z WARN  auth-svc      rate limit near threshold bucket=login-eu usage=0.92
00:03:18Z ERROR cache-node    replica sync failed peer=cache-02 status=503 ap-south
00:03:32Z INFO  db-proxy      connection recovered active=10 idle=14 us-east
00:03:46Z ERROR search-idx    shard unavailable shard=3 code=E_DISK_RO ap-south
00:04:01Z INFO  billing-worker batch settled jobs=64 failed=1 ms=145
00:04:15Z WARN  api-gateway   slow upstream GET /v1/search status=200 ms=640
00:04:29Z INFO  api-gateway   metrics flush ok exported=18
"""

SAMPLE_METRICS_CSV = """\
service,region,env,status,requests,errors,p95_ms
api-gateway,us-east,prod,ok,14820,2,42
api-gateway,eu-west,prod,ok,11240,0,51
api-gateway,ap-south,staging,ok,3120,0,64
auth-svc,us-east,prod,ok,9640,0,18
auth-svc,eu-west,prod,degraded,8410,7,145
billing-worker,us-east,prod,ok,2150,0,110
billing-worker,eu-west,prod,error,1980,14,490
cache-node,eu-west,prod,degraded,32400,3,29
cache-node,ap-south,prod,error,18750,21,310
db-proxy,us-east,prod,error,16300,19,820
search-idx,us-east,staging,ok,4510,0,95
search-idx,ap-south,prod,error,7890,11,640
"""

SAMPLE_FILES = {
    "server.log": SAMPLE_SERVER_LOG,
    "metrics.csv": SAMPLE_METRICS_CSV,
}


def verify_volume_id(iso_path: Path, expected_volume_id: str) -> None:
    with iso_path.open("rb") as image:
        image.seek(PVD_OFFSET)
        pvd = image.read(SECTOR_SIZE)
    if len(pvd) != SECTOR_SIZE or pvd[0:7] != b"\x01CD001\x01":
        raise SystemExit(f"Generated ISO missing primary volume descriptor: {iso_path}")
    actual = pvd[40:72].decode("ascii", errors="replace").strip()
    if actual != expected_volume_id:
        raise SystemExit(
            f"Generated ISO volume ID mismatch: expected {expected_volume_id!r}, got {actual!r}"
        )


def build_data_iso(output_path: Path, include=()) -> str:
    if shutil.which("xorriso") is None:
        raise SystemExit("xorriso is required to build the data disk image")

    volume_id = uuid.uuid4().hex.upper()
    output_path.parent.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="kui-data-stage-") as stage_dir:
        stage_root = Path(stage_dir)
        for name, content in SAMPLE_FILES.items():
            (stage_root / name).write_text(content, encoding="utf-8", newline="\n")

        total = sum(len(value.encode()) for value in SAMPLE_FILES.values())
        count = len(SAMPLE_FILES)

        def add(source, parent, depth=1):
            nonlocal count, total
            count += 1
            target = parent / source.name
            if count > 64 or depth > 7 or len(str(target.relative_to(stage_root))) > 249:
                raise SystemExit("Data image limit is 64 entries, 7 levels and 249 bytes per path")
            if source.is_symlink() or source.name in (".", ".."):
                raise SystemExit(f"Unsupported path: {source}")
            if not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", source.name) or target.exists():
                raise SystemExit(f"Unsupported or duplicate data filename: {source.name}")
            if source.is_dir():
                target.mkdir()
                for child in sorted(source.iterdir()):
                    add(child, target, depth + 1)
                return
            if source.resolve() == output_path.resolve() or not source.is_file():
                raise SystemExit(f"Expected a regular file separate from the output: {source}")
            with source.open("rb") as stream:
                data = stream.read(1024 * 1024 + 1)
            total += len(data)
            if len(data) > 1024 * 1024 or total > 4 * 1024 * 1024:
                raise SystemExit("Data image limit: 64 files, 1 MiB each, 4 MiB total")
            target.write_bytes(data)

        for source in include:
            add(source, stage_root)

        tmp_fd, tmp_name = tempfile.mkstemp(
            prefix=f".{output_path.name}.",
            suffix=".tmp",
            dir=output_path.parent,
        )
        os.close(tmp_fd)
        tmp_path = Path(tmp_name)
        tmp_path.unlink()

        try:
            result = subprocess.run(
                [
                    "xorriso",
                    "-as",
                    "mkisofs",
                    "-R",
                    "-r",
                    "-A", "KUI-DATA",
                    "-V",
                    volume_id,
                    "-o",
                    str(tmp_path),
                    str(stage_root),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            if result.returncode != 0:
                details = result.stderr.strip() or result.stdout.strip()
                raise SystemExit(f"xorriso failed (exit {result.returncode}): {details}")
            verify_volume_id(tmp_path, volume_id)
            os.replace(tmp_path, output_path)
        finally:
            if tmp_path.exists():
                tmp_path.unlink()

    return volume_id


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "output",
        nargs="?",
        default="build/data.iso",
        help="Output ISO9660 path (default: build/data.iso)",
    )
    parser.add_argument("--include", action="append", type=Path, default=[],
                        help="Copy a file or directory into the data image root (repeatable)")
    args = parser.parse_args()
    output_path = Path(args.output)
    volume_id = build_data_iso(output_path, args.include)
    size_bytes = output_path.stat().st_size
    print(f"Built {output_path} ({size_bytes} bytes, volume_id={volume_id})")


if __name__ == "__main__":
    main()
