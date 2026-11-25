#!/bin/bash
# The guest hash uses Python from the benchmark image.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
ctx=${1:?Usage: run.sh CONTEXT VM_PID [periods|quota]}
vm=${2:?Supply the VM process PID}
cli=(docker --context "$ctx")
work=$(mktemp -d)
project="hash-probe-$(uuidgen | tr '[:upper:]' '[:lower:]')"
printf "services:\n  web:\n    cpus: 0\n" > "$work/limits.yaml"
compose=("${cli[@]}" compose -p "$project" -f "$here/../compose.yaml" -f "$work/limits.yaml")
cleanup() {
    "${compose[@]}" down --timeout 1 >&2
    rm -rf "$work"
}
trap cleanup EXIT
clang -Wall -Werror -O2 "$here/measure.c" -o "$work/measure"
export BENCH_IMAGE=${BENCH_IMAGE:-python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac}
"${compose[@]}" up -d >&2
guest='import hashlib, os, sys, time
from pathlib import Path
def counters():
    return dict(line.split() for line in Path("/sys/fs/cgroup/cpu.stat").read_text().splitlines())
def runqueue():
    path = Path("/proc/self/schedstat")
    return int(path.read_text().split()[1]) if path.exists() else -1
def migrations():
    path = Path("/proc/self/sched")
    for line in path.read_text().splitlines() if path.exists() else []:
        if line.split(":")[0].strip() == "se.nr_migrations":
            return int(line.split(":")[1])
    return -1
if sys.argv[1] == "pinned":
    os.sched_setaffinity(0, {min(os.sched_getaffinity(0))})
m = migrations()
block = b"x"*1048576
h = hashlib.sha256()
a, q = counters(), runqueue()
start, cpu = time.monotonic(), time.process_time()
for _ in range(8192):
    h.update(block)
cpu, elapsed = time.process_time()-cpu, time.monotonic()-start
wait = (runqueue()-q)/1e9 if q >= 0 else -1
b = counters()
assert h.hexdigest() == "4648a8564e93a3edbb4c578fd59a8ea5a3339e72cf4246351496fbdcfdd2d767"
throttle = (int(b["throttled_usec"])-int(a["throttled_usec"]))/1e6
periods = int(b["nr_throttled"])-int(a["nr_throttled"])
moves = migrations()-m if m >= 0 else -1
print(f"{elapsed:.6f},{cpu:.6f},{wait:.6f},{throttle:.6f},{periods},{moves}", end="", flush=True)'
printf 'trial,condition,guest_wall_s,guest_cpu_s,guest_runqueue_s,cgroup_throttled_s,throttled_periods,migrations,host_wall_s,vm_cpu_s,vm_pcore_cpu_s\n'
conditions=(quota max pinned pinned quota max max pinned quota)
if [[ ${3:-} == periods ]]; then
    conditions=(quota long short short quota long long short quota)
elif [[ ${3:-} == quota ]]; then
    conditions=(quota quota quota)
elif [[ -n ${3:-} ]]; then
    echo "Unknown experiment: $3" >&2
    exit 2
fi
trial=0
service=$("${compose[@]}" ps -q web)
for limit in "${conditions[@]}"; do
    period=100000
    case "$limit" in
        long) period=1000000 ;;
        short) period=10000 ;;
    esac
    quota=$period
    if [[ $limit == max ]]; then quota=-1; fi
    "${cli[@]}" update --cpu-period="$period" --cpu-quota="$quota" "$service" >&2
    trial=$((trial+1))
    printf '%s,%s,' "$trial" "$limit"
    "$work/measure" "$vm" "${compose[@]}" exec -T web python -c "$guest" "$limit" </dev/null
done
