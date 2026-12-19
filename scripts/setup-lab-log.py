#!/usr/bin/env python3
"""Provision or rotate only the encrypted lab module on the local CachyOS ESP."""
import os
import resource
import secrets
import subprocess
import sys
import warnings
from getpass import GetPassWarning, getpass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEST = Path("/boot/kui-log.vault")


def build():
    subprocess.run(["cargo", "build", "--locked", "--release", "--example", "lab-vault"],
                   cwd=ROOT, check=True, env=dict(os.environ, CARGO_TARGET_DIR=str(ROOT/"target")))


def seal(token, phrase, monid=False):
    result = subprocess.run([ROOT/"target/release/examples/lab-vault"] + (["--monid"] if monid else []),
                            input=secrets.token_bytes(16) + token + b"\n" + phrase,
                            stdout=subprocess.PIPE, check=True)
    size, magic = (552, b"KUIMON01") if monid else (104, b"KUILOG01")
    if len(result.stdout) != size or not result.stdout.startswith(magic):
        raise SystemExit("Invalid vault record. Nothing installed.")
    return result.stdout


def install(data):
    # The privileged operations see only ciphertext. Do not replace an
    # unrelated file or write into the root filesystem if the ESP is absent.
    if subprocess.check_output(["findmnt", "-n", "-M", "/boot", "-o", "FSTYPE"]).strip() != b"vfat":
        raise SystemExit("Expected a mounted FAT ESP at /boot.")
    if subprocess.run(["sudo", "test", "-e", DEST], check=False).returncode == 0:
        old = subprocess.check_output(["sudo", "head", "-c", str(len(data)+1), DEST])
        if len(old) != len(data) or not (old.startswith(data[:8]) or not any(old)):
            raise SystemExit(
                f"Unrecognized file at {DEST}. Nothing replaced. "
                "If you can confirm it is your damaged lab vault, move it to an "
                "unused backup name before rerunning setup. Otherwise leave it in place."
            )
    tmp = subprocess.check_output(["sudo", "mktemp", "/boot/.kui-log.XXXXXXXX"], text=True).strip()
    try:
        subprocess.run(["sudo", "dd", "of="+tmp, "conv=fsync", "status=none"], input=data, check=True)
        if subprocess.check_output(["sudo", "cat", tmp]) != data:
            raise SystemExit("Vault write failed verification.")
        subprocess.run(["sudo", "mv", "-T", tmp, DEST], check=True)
        subprocess.run(["sudo", "sync", "-f", DEST], check=True)
    finally:
        subprocess.run(["sudo", "rm", "-f", tmp], check=True)


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["--monid"]):
        raise SystemExit("usage: setup-lab-log.py [--monid]")
    monid = bool(sys.argv[1:])
    if monid:
        DEST = Path("/boot/kui-monid.vault")
    if not sys.stdin.isatty() or os.geteuid() == 0:
        raise SystemExit("Run as your normal user in a local terminal.")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    warnings.simplefilter("error", GetPassWarning)
    build()
    subprocess.run(["sudo", "-v"], check=True)
    try:
        token = getpass("Monid API key (hidden): " if monid else "Pages lab token (hidden): ").encode("ascii")
        phrase = getpass("New independent vault phrase (12-63 printable US ASCII): ").encode("ascii")
        if phrase != getpass("Repeat vault phrase: ").encode("ascii"):
            raise SystemExit("Phrases differ. Nothing installed.")
    except (UnicodeError, GetPassWarning, EOFError, KeyboardInterrupt):
        raise SystemExit("Hidden input failed or cancelled. Nothing installed.") from None
    data = seal(token, phrase, monid)
    del token, phrase
    install(data)
    print("Encrypted lab vault installed. Use its unlock phrase on online boots.")
