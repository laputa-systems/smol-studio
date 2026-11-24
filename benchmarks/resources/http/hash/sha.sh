#!/bin/bash
set -euo pipefail
ctx=${1:?Usage: sha.sh CONTEXT}
image=${BENCH_IMAGE:-python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac}
docker --context "$ctx" run --rm -i --pull=never --platform linux/arm64 "$image" python - <<'GUEST'
import ctypes, os, re, subprocess, sys
lib = ctypes.CDLL("libcrypto.so.3")
lib.OPENSSL_info.restype = ctypes.c_char_p
flags = lib.OPENSSL_info(1008).decode()
mask = int(re.search("0x[0-9a-f]+", flags).group(), 16)
sha256 = 1 << 4
assert mask & sha256
print("mode,capability_mask,seconds,digest", flush=True)
program = """import hashlib, time
h = hashlib.sha256()
data = b'x'*1048576
start = time.perf_counter()
for _ in range(1024):
    h.update(data)
print(f'{time.perf_counter()-start:.6f},{h.hexdigest()}')"""
for mode in ("normal","masked","masked","normal","normal","masked"):
    env = os.environ.copy()
    if mode == "masked":
        env["OPENSSL_armcap"] = hex(mask & ~sha256)
    print(mode, env.get("OPENSSL_armcap",hex(mask)), sep=",", end=",", flush=True)
    subprocess.run([sys.executable,"-c",program], env=env, check=True)
GUEST
