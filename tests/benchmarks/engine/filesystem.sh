#!/bin/bash
set -euo pipefail
ctx=${1:?Usage: filesystem.sh DOCKER_CONTEXT}
here=$(cd "$(dirname "$0")" && pwd)
image="${BENCH_IMAGE_PREFIX:-}python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac"
docker=(docker --context "$ctx")
work=$(mktemp -d "$HOME/studio-fs-XXXXXXXX")
name=$(basename "$work")
volume="$name-data"
cleanup() {
    rc=$?
    if "${docker[@]}" container inspect "$name" >/dev/null 2>&1; then "${docker[@]}" rm -f "$name" >/dev/null || rc=1; fi
    "${docker[@]}" volume rm "$volume" >/dev/null || rc=1
    rm -rf "$work"
    exit "$rc"
}
"${docker[@]}" volume create "$volume" >/dev/null
trap cleanup EXIT
guest=(python -u /bench/filesystem_guest.py)
"${docker[@]}" run -d --name "$name" --platform linux/arm64 -p 127.0.0.1::8080 \
    -v "$here:/bench:ro" -v "$work:/work" -v "$volume:/vol" "$image" "${guest[@]}" serve >/dev/null
for ((i=0; i<12; i++)); do printf before > "$work/edit-$i"; done
writes=$("${docker[@]}" exec "$name" "${guest[@]}" writes)
address=$("${docker[@]}" port "$name" 8080/tcp)
# Keep the socket and monotonic clock in one process across all watcher samples.
/usr/bin/perl "$here/watch-client.pl" "${address##*:}" "$work" "${docker[@]}" exec "$name" "${guest[@]}" watch |
    jq -e --argjson writes "$writes" --arg context "$ctx" --arg image "$image" '. + $writes + {context:$context,image:$image}'
