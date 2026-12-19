#!/usr/bin/env bash
# Compile the pinned userspace BearSSL sources for ring 0, without libc,
# red zone, floating point, OS time or an implicit entropy source.
set -euo pipefail
cd "$(dirname "$0")/.."
bash scripts/build-tools.sh
cd build/tools
echo '6705bba1714961b41a728dfc5debbe348d2966c117649392f8c8139efc83ff14  bearssl.tar.gz' | sha256sum --check --status
mkdir -p ../lab-tls
cd ../lab-tls
tar xf ../tools/bearssl.tar.gz
flags=(-Os -ffreestanding -fno-stack-protector -fno-pie -fno-pic -mno-red-zone -mcmodel=kernel -mgeneral-regs-only -fno-asynchronous-unwind-tables -DBR_USE_URANDOM=0 -DBR_USE_UNIX_TIME=0 -DBR_RDRAND=0 -DBR_AES_X86NI=0 -DBR_SSE2=0)
make -s -C bearssl-0.6 -j4 CFLAGS="${flags[*]}" lib
cc "${flags[@]}" -Wall -Werror -Ibearssl-0.6/inc -c ../../kernel/src/drivers/iwl8260/tls.c -o tls.o
cp bearssl-0.6/build/libbearssl.a liblabtls.a
cc "${flags[@]}" -Wall -Werror -c ../../kernel/src/monid/decode.c -o monid.o
cc "${flags[@]}" -Wall -Werror -Ibearssl-0.6/inc -I../../userspace -c ../../kernel/src/drivers/iwl8260/gateway.c -o gateway.o
ar rcs liblabtls.a tls.o gateway.o monid.o
python3 - <<'PY'
import base64,re,struct,pathlib
pem=pathlib.Path('../tools/cacert-2026-12-03.pem').read_bytes()
roots=[base64.b64decode(x) for x in re.findall(rb'-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----',pem,re.S)]
assert 100 < len(roots) < 256
pathlib.Path('roots.der').write_bytes(b''.join(struct.pack('<H',len(x))+x for x in roots))
PY
