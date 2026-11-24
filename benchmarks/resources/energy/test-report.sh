#!/bin/bash
# Replay the published trials, then exercise failure cases on a disposable copy.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
results="$here/results"
bash "$here/report.sh" "$results"/{D1,S1,O1,O2,S2,D2,S3,D3} | diff -u "$results/trials.csv" -

work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
run="$work/S3"
cp -R "$results/S3" "$run"
reject() {
    if bash "$here/report.sh" "$run" >"$work/output" 2>"$work/error"; then
        echo "Accepted invalid input: $1" >&2
        exit 1
    fi
    [ "$(wc -l < "$work/output")" -eq 1 ] || { echo "Reported a rejected trial: $1" >&2; exit 1; }
}
# Zero deltas are valid. A missing or nonnumeric value in their place is not.
for bad in '' missing; do
    awk -F, -v OFS=, -v bad="$bad" 'NR==2 {$5=bad} {print}' "$results/S3/measurement.csv" >"$run/measurement.csv"
    reject "invalid energy delta"
done
cp "$results/S3/measurement.csv" "$run/measurement.csv"
awk -F, -v OFS=, '$1=="smol-studio (bind watcher)" {$3="unknown"} {print}' \
    "$results/S3/measurement-processes.csv" >"$run/measurement-processes.csv"
reject "invalid process counter"
cp "$results/S3/measurement-processes.csv" "$run/measurement-processes.csv"
jq '.query_before_and_after = []' "$results/S3/run.json" >"$run/run.json"
reject "missing database row"
echo 'All eight trials matched. All invalid inputs were rejected.'
