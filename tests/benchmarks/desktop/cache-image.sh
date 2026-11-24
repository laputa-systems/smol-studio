#!/bin/bash
set -euo pipefail
ctx=${1:?Usage: cache-image.sh CONTEXT}
image="${BENCH_IMAGE_PREFIX:-}python@sha256:900229622a576409d52f7a66b24cf441415a828d7e503b0107bf56452a4e44ac"
docker --context "$ctx" pull --platform linux/arm64 "$image"
docker --context "$ctx" tag "$image" smol-studio-benchmark:http-arm64
