#!/bin/bash
# Run on the open macOS desktop with the two pinned ARM64 images already cached.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
if [ "$#" -ne 2 ]; then echo "Usage: $0 {studio|docker|orbstack} NEW_RUN_DIR" >&2; exit 2; fi
app=$1
run=$2
case "$app" in
    studio) ctx=smol; desktop_name='Smol Studio' ;;
    docker) ctx=desktop-linux; desktop_name='Docker Desktop' ;;
    orbstack) ctx=orbstack; desktop_name=OrbStack ;;
    *) exit 2 ;;
esac
cli=(docker --context "$ctx")
compose=("${cli[@]}" compose -p "energy-$(uuidgen | tr -d '-' | cut -c1-12 | tr '[:upper:]' '[:lower:]')" -f "$here/compose.yaml")
sample="$here/sample"
[ -x "$sample" ] || { echo 'Compile the macOS sampler first (see benchmarks/resources/energy/README.md).' >&2; exit 1; }
running=$("${cli[@]}" ps -q)
[ -z "$running" ] || { echo 'Start with zero running containers.' >&2; exit 1; }
mkdir -p "$(dirname "$run")"
mkdir "$run"
tmp=$(mktemp -d)
cleanup() {
    rc=$?
    trap - EXIT
    if [ -n "$audit_pid" ]; then kill "$audit_pid" 2>/dev/null || true; wait "$audit_pid" 2>/dev/null || true; fi
    if [ "$started" = 1 ]; then "${compose[@]}" down --volumes --timeout 5 || rc=1; fi
    rm -rf "$tmp"
    exit "$rc"
}
started=0
audit_pid=''
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
check_image() {
    "${cli[@]}" image save -o "$tmp/image.tar" "$1"
    config=$(tar -xOf "$tmp/image.tar" manifest.json | jq -er 'if length==1 then .[0].Config else error("unexpected image count") end')
    tar -xOf "$tmp/image.tar" "$config" >"$tmp/config.json"
    hash=$(shasum -a 256 "$tmp/config.json" | awk '{print $1}')
    [ "$hash" = "$2" ] && jq -e '.architecture=="arm64"' "$tmp/config.json" >/dev/null ||
        { echo "Unexpected image for $1" >&2; exit 1; }
}
check_image smol-energy-postgres:arm64 31b7df755869f3d5b0a8a87e0f29ea85cac62a522f008681d304e311160d181f
check_image smol-energy-postgrest:arm64 5eb41352b8aced8c574a89713c87181bf1693b833076c42b01fc77180561f50b
vm=$("${cli[@]}" info --format '{{.NCPU}} {{.MemTotal}} {{.ServerVersion}}')
read -r cpus mem version <<< "$vm"
[ "$cpus" -eq 14 ] && [ "$mem" -ge 7516192768 ] && [ "$mem" -le 8589934592 ] ||
    { echo "Expected a 14-vCPU, 8-GiB VM, got $vm" >&2; exit 1; }
started=1
"${compose[@]}" up -d db
db=("${compose[@]}" exec -T db)
for ((i=0; i<60; i++)); do
    if "${db[@]}" pg_isready -h 127.0.0.1 -U postgres >/dev/null; then break; fi
    sleep 1
done
[ "$i" -lt 60 ] || { echo 'Database readiness check failed' >&2; exit 1; }
"${db[@]}" psql -v ON_ERROR_STOP=1 -U postgres < "$here/seed.sql"
"${compose[@]}" up -d api
address=$("${compose[@]}" port api 3000)
url="http://$address/items?id=eq.10000&select=id,value"
expected='[{"id":10000,"value":"b7a782741f667201b54880c925faec4b"}]'
query() { curl --fail --silent --max-time 3 "$url" | jq -se --argjson expected "$expected" '. == [$expected]' >/dev/null; }
for ((i=0; i<60; i++)); do
    if query; then break; fi
    sleep 1
done
[ "$i" -lt 60 ] || { echo 'API readiness check failed' >&2; exit 1; }
state() {
    local ids id record
    ids=$("${compose[@]}" ps -q | sort) || return 1
    [ "$(printf '%s\n' "$ids" | wc -l | tr -d ' ')" = 2 ] || return 1
    while IFS= read -r id; do
        record=$("${cli[@]}" inspect --format '{{.Id}} {{.State.Running}} {{.State.StartedAt}} {{.RestartCount}}' "$id") || return 1
        [[ $record == *" true "* ]] || return 1
        printf '%s\n' "$record"
    done <<< "$ids"
}
ac() { pmset -g batt | sed -n '1p'; }
before=$(state)
power=$(ac)
[[ "$power" == *"AC Power"* ]] || { echo 'AC power required' >&2; exit 1; }
# A remote shell cannot see the login session's windows. It can consume the
# same probe's JSON lines from the GUI session instead.
if [ -n "${ENERGY_WINDOW_LOG:-}" ]; then
    audit=$ENERGY_WINDOW_LOG
else
    audit="$tmp/window.jsonl"
    "$here/window" --hide >/dev/null
    (while "$here/window" >>"$audit"; do sleep 30; done) &
    audit_pid=$!
    sleep 1
fi
clear_windows='.visible == [] and (.apps | any(.name == $desktop_name) and all(.active == false))'
tail -1 "$audit" | jq -se --arg desktop_name "$desktop_name" "length == 1 and (.[0] | ($clear_windows) and (.unix_time >= now - 65 and .unix_time <= now))" >/dev/null ||
    { echo 'Run the window probe in the GUI session and hide the benchmark app.' >&2; exit 1; }
"$sample" "$app" 120 "$run/warmup.csv" "$run/warmup-processes.csv"
measure_start=$(date +%s)
"$sample" "$app" 600 "$run/measurement.csv" "$run/measurement-processes.csv"
measure_end=$(date +%s)
jq -c --argjson lo "$measure_start" --argjson hi "$measure_end" 'select(.unix_time >= $lo and .unix_time <= $hi)' "$audit" > "$run/window.jsonl"
jq -se --arg desktop_name "$desktop_name" --argjson lo "$measure_start" --argjson hi "$measure_end" \
    "length >= 9 and all($clear_windows) and (.[0].unix_time - \$lo <= 65) and (\$hi - .[-1].unix_time <= 65) and ([range(1; length) as \$i | .[\$i].unix_time - .[\$i-1].unix_time] | all(. > 0 and . <= 65))" \
    "$run/window.jsonl" >/dev/null || { echo 'Window visibility changed or the audit is incomplete.' >&2; exit 1; }
query
after=$(state)
[ "$before" = "$after" ] && [ "$(ac)" = "$power" ] || { echo 'Container or power state changed' >&2; exit 1; }
"${compose[@]}" down --volumes --timeout 5
started=0
jq -n --arg app "$app" --arg vm "$vm" --arg power "$power" --argjson expected "$expected" \
   '{app:$app,docker_info_cpu_bytes_version:$vm,power:$power,containers:2,rows_seeded:10000,query_before_and_after:$expected,same_container_start_times:true}' >"$run/run.json.tmp"
mv "$run/run.json.tmp" "$run/run.json"
