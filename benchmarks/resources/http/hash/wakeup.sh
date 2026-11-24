#!/bin/bash
# Measure timer overshoot with one guest CPU idle or kept runnable.
set -euo pipefail
ctx=${1:?Usage: wakeup.sh CONTEXT}
image=${BENCH_IMAGE:-python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac}
docker --context "$ctx" run --pull=never --platform linux/arm64 --rm -i "$image" python - <<'GUEST'
import os, signal, time
print("cpu,condition,delay_ms,excess_ms")
for core in sorted(os.sched_getaffinity(0))[:2]:
    os.sched_setaffinity(0, {core})
    for state in ("idle", "busy", "busy", "idle"):
        pid = os.fork() if state == "busy" else None
        if pid == 0:
            os.nice(15)
            while True:
                pass
        try:
            time.sleep(0.1)
            for ms in (1, 5, 10)*16:
                before = time.monotonic_ns()
                time.sleep(ms/1000)
                extra = (time.monotonic_ns()-before)/1e6-ms
                print(f"{core},{state},{ms},{extra:.6f}")
        finally:
            if pid:
                os.kill(pid, signal.SIGTERM)
                os.waitpid(pid, 0)
GUEST
