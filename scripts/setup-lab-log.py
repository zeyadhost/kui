#!/usr/bin/env python3
"""Provision or rotate only the encrypted lab module on the local CachyOS ESP."""
from getpass import getpass, GetPassWarning
from pathlib import Path
import os
import resource
import secrets
import subprocess
import sys
import warnings

ROOT = Path(__file__).resolve().parents[1]
DEST = Path("/boot/kui-log.vault")


def build():
    subprocess.run(["cargo", "build", "--locked", "--release", "--example", "lab-vault"],
                   cwd=ROOT, check=True, env=dict(os.environ, CARGO_TARGET_DIR=str(ROOT/"target")))


def seal(token, phrase):
    result = subprocess.run([ROOT/"target/release/examples/lab-vault"],
                            input=secrets.token_bytes(16) + token + b"\n" + phrase,
                            stdout=subprocess.PIPE, check=True)
    if len(result.stdout) != 104 or not result.stdout.startswith(b"KUILOG01"):
        raise SystemExit("Invalid vault record. Nothing installed.")
    return result.stdout


def install(data):
    # The privileged operations see only ciphertext. Do not replace an
    # unrelated file or write into the root filesystem if the ESP is absent.
    if subprocess.check_output(["findmnt", "-n", "-M", "/boot", "-o", "FSTYPE"]).strip() != b"vfat":
        raise SystemExit("Expected a mounted FAT ESP at /boot.")
    if subprocess.run(["sudo", "test", "-e", DEST]).returncode == 0:
        old = subprocess.check_output(["sudo", "head", "-c", "105", DEST])
        if len(old) != 104 or not (old.startswith(b"KUILOG01") or not any(old)):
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
    if not sys.stdin.isatty() or os.geteuid() == 0:
        raise SystemExit("Run as your normal user in a local terminal.")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    warnings.simplefilter("error", GetPassWarning)
    build()
    subprocess.run(["sudo", "-v"], check=True)
    try:
        token = getpass("Pages lab token (hidden): ").encode("ascii")
        phrase = getpass("New independent vault phrase (12-63 printable US ASCII): ").encode("ascii")
        if phrase != getpass("Repeat vault phrase: ").encode("ascii"):
            raise SystemExit("Phrases differ. Nothing installed.")
    except (UnicodeError, GetPassWarning, EOFError, KeyboardInterrupt):
        raise SystemExit("Hidden input failed or cancelled. Nothing installed.") from None
    data = seal(token, phrase)
    del token, phrase
    install(data)
    print("Encrypted lab vault installed. Use its unlock phrase on online boots.")
