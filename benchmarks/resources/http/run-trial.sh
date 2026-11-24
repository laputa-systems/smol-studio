#!/bin/bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
app=${1:?Usage: run-trial.sh APP NEW_DIRECTORY [--empty] [--background-containers COUNT]}
dir=${2:?Supply a new directory}
shift 2
case "$app" in studio) ctx=smol;; docker) ctx=desktop-linux;; orbstack) ctx=orbstack;; *) exit 2;; esac
empty=0
background=0
while (( $# )); do
    case "$1" in
        --empty) empty=1; shift ;;
        --background-containers) background=${2:?Missing count}; shift 2 ;;
        *) exit 2 ;;
    esac
done
cli=(docker --context "$ctx")
running=$("${cli[@]}" ps -q)
count=$(awk 'NF{n++} END{print n+0}' <<<"$running")
[[ $count == "$background" ]] || { echo "Expected $background running containers, found $count" >&2; exit 1; }
[[ -x $here/sample ]] || { echo 'Compile the native sampler first.' >&2; exit 1; }
mkdir -p "$(dirname "$dir")"
mkdir "$dir"
capture() {
    local phase=$1
    shift
    "$here/sample" "$app" -- "$dir/$phase.csv" "$dir/$phase.processes.csv" "$@"
}
if (( empty )); then sleep 360; capture empty_desktop sleep 30; exit; fi
export BENCH_IMAGE=smol-studio-benchmark:http-arm64
"${cli[@]}" image inspect "$BENCH_IMAGE" >/dev/null
project="studio-bench-$(uuidgen | tr '[:upper:]' '[:lower:]')"
compose=("${cli[@]}" compose -p "$project" -f "$here/compose.yaml")
cleanup() {
    rc=$?
    "${compose[@]}" down --volumes --timeout 3 || rc=1
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
now() { /usr/bin/perl -MTime::HiRes=clock_gettime,CLOCK_MONOTONIC -e 'print clock_gettime(CLOCK_MONOTONIC)'; }
start=$(now)
/usr/bin/perl -e 'alarm 120; exec @ARGV or die $!' -- "${compose[@]}" up -d
address=$("${compose[@]}" port web 8080)
deadline=$((SECONDS + 10))
until curl -fsS --max-time 2 --noproxy '*' "http://$address/ready" -o "$dir/response" && cmp -s "$dir/response" "$here/site/ready"; do
    (( SECONDS < deadline )) || { echo 'HTTP readiness failed' >&2; exit 1; }
    sleep 0.1
done
awk -v s="$start" -v e="$(now)" 'BEGIN {print "compose_to_HTTP_ready_s"; printf "%.9f\n",e-s}' >"$dir/startup.csv"
sleep 5
capture idle_service sleep 30
capture hash_8GiB "${compose[@]}" exec -T web python -c 'import hashlib
h = hashlib.sha256()
block = b"x" * (1024 * 1024)
for _ in range(8192):
    h.update(block)
print(h.hexdigest(), flush=True)' >"$dir/hash.log"
grep -Fxq 4648a8564e93a3edbb4c578fd59a8ea5a3339e72cf4246351496fbdcfdd2d767 "$dir/hash.log"
