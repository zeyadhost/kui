"""Run the guest client on Linux with the same pinned CA bundle."""
import base64
import os
import re
import resource
import struct
import subprocess
import tempfile
from pathlib import Path

resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
env = os.environ.copy()
env.pop("MONID_API_KEY", None)
tools = Path("build/tools")
subprocess.run(["bash", "scripts/build-tools.sh"], env=env, check=True)
with tempfile.TemporaryDirectory(dir="/tmp") as folder:
    root = Path(folder)
    exe = root/"smoke"
    subprocess.run([tools/"sdk/bin/musl-gcc", "-DMONID_HOST", "-Os", "-static",
                    "-fno-pie", "-no-pie", "-Ibuild/tools/bearssl-0.6/inc",
                    "userspace/monid.c", tools/"bearssl-0.6/build/libbearssl.a",
                    "-o", exe], env=env, check=True)
    pem = (tools/"cacert-2026-12-03.pem").read_bytes()
    certs = re.findall(rb"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", pem, re.DOTALL)
    with (root/"roots.der").open("wb") as out:
        for cert in certs:
            der = base64.b64decode(cert)
            out.write(struct.pack("<H", len(der)) + der)
    raise SystemExit(subprocess.run([exe], cwd=root, timeout=52, check=False).returncode)
