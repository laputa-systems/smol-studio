#!/usr/bin/env bash
# Fetch the two pinned Apple Silicon distributions into a fresh build directory.
set -euo pipefail
lock=$(cd "$(dirname "$0")" && pwd)/macos-arm64-inputs.sha256
dest=${1:?Usage: fetch-macos-inputs.sh DIRECTORY [--archived-preview]}
mode=${2:-}
[[ -z $mode || $mode == --archived-preview ]] || exit 2
archived=false
if [[ $(shasum -a 256 "$lock" | cut -d' ' -f1) == 0466149f44544f5fad115f35eed150f06a3aefb731b75d35c9ca8f639c93cbe8 ]]; then
    if [[ $mode != --archived-preview ]]; then
        echo "These checksums identify the historical preview. Pin upstream release checksums before tagging Studio." >&2
        exit 1
    fi
    archived=true
fi
mkdir -p "$dest"
cd "$dest"
for tool in smol smolvm; do
    archive=$(awk -v prefix="^$tool-" '$2 ~ prefix {print $2}' "$lock")
    [[ $archive =~ ^(smol|smolvm)-([0-9]+\.[0-9]+\.[0-9]+)-darwin-arm64\.tar\.gz$ ]] || exit 1
    version=${BASH_REMATCH[2]}
    repo=smol-machines/$tool
    tag=v$version
    if [[ $archived == true ]]; then
        repo=smol-machines/smol-studio
        tag=runtime-darwin-arm64-cfs-refill-1
    fi
    gh release download "$tag" --repo "$repo" --pattern "$archive"
done
shasum -a 256 -c "$lock"
