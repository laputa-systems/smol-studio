#!/bin/bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
ctx=${1:?Usage: named-volume.sh DOCKER_CONTEXT}
docker=(docker --context "$ctx")
image="${BENCH_IMAGE_PREFIX:-}python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac"
volume="studio-vol-$(uuidgen | tr '[:upper:]' '[:lower:]')"
opts=(--platform linux/arm64 --network none --cpus 1 --memory 256m --mount "type=volume,source=$volume,target=/data")
verify='from pathlib import Path
files=list(Path("/data/existing").iterdir())
assert len(files)==1000 and all(f.read_bytes()==bytes([9])*1024 for f in files)'
marker='test "$(cat /data/marker)" = peer'
writer="$volume-writer"
peer="$volume-peer"
"${docker[@]}" volume create "$volume" >/dev/null
cleanup() {
    rc=$?
    for name in "$writer" "$peer"; do
        if "${docker[@]}" container inspect "$name" >/dev/null 2>&1; then "${docker[@]}" rm -f "$name" >/dev/null || rc=1; fi
    done
    "${docker[@]}" volume rm "$volume" >/dev/null || rc=1
    exit "$rc"
}
trap cleanup EXIT
"${docker[@]}" run -d --name "$writer" "${opts[@]}" "$image" sleep 900 >/dev/null
result=$("${docker[@]}" exec -i "$writer" python - <"$here/named_volume_guest.py")
"${docker[@]}" run -d --name "$peer" "${opts[@]}" "$image" sleep 900 >/dev/null
"${docker[@]}" exec "$peer" python -c "$verify"
"${docker[@]}" exec "$peer" sh -ec 'printf peer >/data/marker'
"${docker[@]}" exec "$writer" sh -ec "$marker"
"${docker[@]}" rm -f "$writer" "$peer" >/dev/null
"${docker[@]}" run --rm "${opts[@]}" "$image" python -c "$verify"
"${docker[@]}" run --rm "${opts[@]}" "$image" sh -ec "$marker"
jq -e --arg image "$image" '. + {image:$image,shared:true,persisted:true}' <<<"$result"
