#!/bin/bash
# Exercise a local Mac Docker context using the same clients and inputs.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
ctx=${1:?Usage: run.sh LOCAL_DOCKER_CONTEXT}
d=(docker --context "$ctx")
unset DOCKER_HOST DOCKER_CONTEXT BUILDX_BUILDER BUILDKIT_HOST
socket=$(docker context inspect "$ctx" --format '{{.Endpoints.docker.Host}}')
[[ $socket == unix:///* ]] || { echo 'Expected a local Docker socket.' >&2; exit 1; }
work=$(mktemp -d "$HOME/studio-compat.XXXXXX")
name="studio-compat-$(basename "$work" | cut -d. -f2 | tr '[:upper:]' '[:lower:]')"
image="$name:dev"
cleanup() {
    rc=$?
    trap - EXIT
    cd "$here"
    ids=$("${d[@]}" ps -aq --filter "label=devcontainer.local_folder=$work/dev") || rc=1
    for id in $ids; do "${d[@]}" rm -f "$id" >/dev/null || rc=1; done
    if "${d[@]}" buildx inspect "$name" >/dev/null 2>&1; then "${d[@]}" buildx rm "$name" >&2 || rc=1; fi
    if "${d[@]}" image inspect "$image" >/dev/null 2>&1; then "${d[@]}" image rm "$image" >/dev/null || rc=1; fi
    rm -r "$work"
    exit "$rc"
}
trap cleanup EXIT
mkdir -p "$work/build" "$work/dev/.devcontainer"
cd "$work"
alpine=public.ecr.aws/docker/library/alpine@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f
buildkit=mirror.gcr.io/moby/buildkit@sha256:baf6138eb8c37644800c7c913fba051e840ebb9ba13eaf92d92ef9a1712d0b4c
export POSTGRES_IMAGE=public.ecr.aws/docker/library/postgres@sha256:f2f98726820d0342055351c6e9d36e705f5bfffb3dd53ff556325114b08afb6d
printf 'COPY passed\n' > build/payload
printf 'FROM %s\nCOPY payload /payload\nRUN grep -Fx "COPY passed" /payload\nCMD ["cat","/payload"]\n' "$alpine" >build/Dockerfile
"${d[@]}" buildx create --name "$name" --driver docker-container --driver-opt "image=$buildkit" --bootstrap >&2
for phase in uncached cached; do
    build=(buildx build --progress plain --builder "$name" --load -t "$image")
    if [[ $phase == uncached ]]; then build+=(--no-cache); fi
    "${d[@]}" "${build[@]}" build 2>&1 | tee "$work/build.log" >&2
    if [[ $phase == cached ]]; then
        awk '/] COPY payload \/payload$/ {copy=$1}
             /] RUN grep -Fx "COPY passed" \/payload$/ {run=$1}
             $2=="CACHED" {cached[$1]=1}
             END {exit !(cached[copy] && cached[run])}' "$work/build.log"
    fi
    result=$("${d[@]}" run --rm "$image")
    [[ $result == 'COPY passed' ]]
    printf '%s\tbuildx_%s_copy_load_run\tpass\n' "$ctx" "$phase"
done
npm install --no-audit --no-fund --prefix "$work" @devcontainers/cli@0.91.0 @testcontainers/postgresql@12.2.2 pg@8.23.1 >&2
export DOCKER_HOST=$socket TESTCONTAINERS_DOCKER_SOCKET_OVERRIDE=/var/run/docker.sock
cp "$here/postgres.mjs" .
node postgres.mjs </dev/null
printf '%s\ttestcontainers_postgres_query\tpass\n' "$ctx"
jq -n --arg image "$alpine" '{image:$image,workspaceFolder:"/workspace",workspaceMount:"source=${localWorkspaceFolder},target=/workspace,type=bind",postCreateCommand:"printf ready > /workspace/created",remoteUser:"root"}' >dev/.devcontainer/devcontainer.json
node_modules/.bin/devcontainer up --workspace-folder "$work/dev" </dev/null >&2
node_modules/.bin/devcontainer exec --workspace-folder "$work/dev" sh -c 'test "$(cat /workspace/created)" = ready' </dev/null >&2
test "$(cat dev/created)" = ready
printf '%s\tdevcontainer_up_postcreate_exec\tpass\n' "$ctx"
