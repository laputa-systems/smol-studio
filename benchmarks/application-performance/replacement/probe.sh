#!/bin/bash
# Run against an already loaded copy of the benchmark NGINX image on macOS.
set -euo pipefail
ctx=${1:?Usage: probe.sh CONTEXT NGINX_IMAGE NEW_RESULT_DIRECTORY}
image=${2:?}
out=${3:?}
case "$ctx" in smol|desktop-linux|orbstack) ;; *) exit 2 ;; esac
unset DOCKER_HOST DOCKER_CONTEXT
[[ $(docker context inspect "$ctx" --format '{{.Endpoints.docker.Host}}') == unix:///* ]]
d=(docker --context "$ctx")
"${d[@]}" image inspect "$image" >/dev/null
mkdir "$out"
name="studio-replace-$(uuidgen | tr '[:upper:]' '[:lower:]')"
cleanup() { "${d[@]}" rm -f "$name" >/dev/null 2>&1 || :; }
trap cleanup EXIT
now() { /usr/bin/perl -MTime::HiRes=clock_gettime,CLOCK_MONOTONIC -e 'printf "%.0f", clock_gettime(CLOCK_MONOTONIC)*1000'; }
"${d[@]}" info --format '{{.ServerVersion}} {{.KernelVersion}} {{.NCPU}} {{.MemTotal}}' >"$out/engine.txt"
printf 'detach_first\tdisconnect_ms\tkill_ms\tremove_ms\n' >"$out/bridge.tsv"
for detach in no yes yes no no yes; do
    "${d[@]}" run -d --pull never --name "$name" "$image" >/dev/null
    disconnect=0
    if [[ $detach == yes ]]; then
        begin=$(now)
        "${d[@]}" network disconnect bridge "$name"
        disconnect=$(( $(now) - begin ))
    fi
    begin=$(now)
    "${d[@]}" kill "$name" >/dev/null
    killed=$(now)
    "${d[@]}" rm "$name" >/dev/null
    printf '%s\t%d\t%d\t%d\n' "$detach" "$disconnect" "$((killed-begin))" "$(( $(now)-killed ))" >>"$out/bridge.tsv"
done

# Allocate an unused loopback port, then reuse it after the old forward disappears.
"${d[@]}" run -d --pull never --name "$name" -p 127.0.0.1::8080 "$image" >/dev/null
port=$("${d[@]}" port "$name" 8080/tcp | awk -F: '$1=="127.0.0.1"{print $NF}')
[[ $port =~ ^[0-9]+$ ]]
url="http://127.0.0.1:$port/"
wait_host() {
    local deadline=$((SECONDS+20))
    until curl -fsS --max-time 1 --noproxy '*' "$url" 2>/dev/null | grep -q 'Welcome to nginx!'; do
        (( SECONDS < deadline )) || return 1
        sleep 0.025
    done
}
wait_host
printf 'trial\tguest_http_ms\thost_http_ms\n' >"$out/http.tsv"
for trial in 1 2 3 4 5 6; do
    "${d[@]}" rm -f "$name" >/dev/null
    sleep 1.3
    "${d[@]}" run -d --pull never --name "$name" -p "127.0.0.1:$port:8080" "$image" >/dev/null
    begin=$(now)
    guest=NA
    if [[ $ctx == smol && -n ${SMOLVM_BIN:-} ]]; then
        (
            "$SMOLVM_BIN" machine exec --name smol-studio-containers -- sh -ec '
                for i in $(seq 1 80); do
                    if wget -qO- -T 1 "$1" | grep -q "Welcome to nginx!"; then exit 0; fi
                    sleep 0.025
                done
                exit 1' sh "$url" >/dev/null
            now >"$out/guest-clock"
        ) &
        guest_pid=$!
    fi
    wait_host
    host=$(( $(now) - begin ))
    if [[ $ctx == smol && -n ${SMOLVM_BIN:-} ]]; then
        wait "$guest_pid"
        guest=$(( $(cat "$out/guest-clock") - begin ))
        rm "$out/guest-clock"
    fi
    printf '%d\t%s\t%d\n' "$trial" "$guest" "$host" >>"$out/http.tsv"
done
