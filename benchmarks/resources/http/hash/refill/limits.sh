#!/usr/bin/env bash
# Check cgroup v2 CPU limits under contention, using Python inside the workload image.
set -euo pipefail
ctx=${1:?Usage: limits.sh DOCKER_CONTEXT}
image=${BENCH_IMAGE:-public.ecr.aws/docker/library/python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac}
printf 'cpu_limit,elapsed_s,cgroup_cpu_s,average_cores,throttled_periods\n'
for cap in 0.5 1 2; do
    docker --context "$ctx" run --rm -i --pull=never --cpus="$cap" "$image" python - "$cap" <<'PY'
import multiprocessing
from pathlib import Path
import sys
import time

def work():
    while True:
        pass

def counters():
    text = Path("/sys/fs/cgroup/cpu.stat").read_text()
    return {key: int(value) for key, value in (line.split() for line in text.splitlines())}

cap = float(sys.argv[1])
quota, period = map(int, Path("/sys/fs/cgroup/cpu.max").read_text().split())
assert quota / period == cap
workers = [multiprocessing.Process(target=work) for _ in range(4)]
for worker in workers:
    worker.start()
try:
    time.sleep(1)
    start = time.monotonic()
    before = counters()
    time.sleep(8)
    after = counters()
    elapsed = time.monotonic() - start
    cpu = (after["usage_usec"] - before["usage_usec"]) / 1e6
    throttled = after["nr_throttled"] - before["nr_throttled"]
    print(f"{cap:g},{elapsed:.6f},{cpu:.6f},{cpu/elapsed:.6f},{throttled}")
    # Two partially sampled quota periods bound the CPU time at the endpoints.
    assert cpu <= cap * (elapsed + 2 * period / 1e6) + 0.01
    assert throttled > 0
finally:
    for worker in workers:
        worker.terminate()
    for worker in workers:
        worker.join()
PY
done
