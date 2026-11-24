#!/bin/bash
# Prepare shared, offline inputs once using an already running local engine.
set -euo pipefail
ctx=${1:?Usage: prepare.sh LOCAL_CONTEXT NEW_INPUT_DIRECTORY}
dest=${2:?Supply a new directory}
here=$(cd "$(dirname "$0")" && pwd)
mkdir "$dest"
cd "$dest"
dest=$PWD
[[ $(docker context inspect "$ctx" --format '{{.Endpoints.docker.Host}}') == unix:///* ]]
unset DOCKER_HOST DOCKER_CONTEXT BUILDX_BUILDER BUILDKIT_HOST
d=(docker --context "$ctx")
curl --fail --silent --show-error --location --retry 3 https://nginx.org/download/nginx-1.28.0.tar.gz -o nginx.tar.gz
echo 'c6b5c6b086c0df9d3ca3ff5e084c1d0ef909e6038279c71c1c3e985f576ff76a  nginx.tar.gz' | shasum -a 256 -c -
builder="studio-prep-$(uuidgen | tr '[:upper:]' '[:lower:]')"
trap '"${d[@]}" buildx rm "$builder" >&2' EXIT
"${d[@]}" buildx create --name "$builder" --driver docker-container --driver-opt "image=$(cat "$here/buildkit-image")" --bootstrap
mkdir empty
"${d[@]}" buildx build --builder "$builder" --platform linux/arm64 --provenance=false -f "$here/Toolchain.Dockerfile" --output "type=oci,dest=$dest/toolchain.tar" empty
mkdir toolchain
tar xf toolchain.tar -C toolchain
jq -er '.manifests | select(length == 1) | .[0].digest' toolchain/index.json >toolchain.digest
