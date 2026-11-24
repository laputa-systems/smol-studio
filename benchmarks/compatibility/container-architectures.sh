#!/usr/bin/env bash
set -eu
context=${1:?Usage: container-architectures.sh DOCKER_CONTEXT}
image=public.ecr.aws/docker/library/alpine@sha256:bc21487101ae47172509130ee1092cc273a831968d64b617776d1f69c81e42ab
docker --context "$context" info --format 'Docker daemon architecture: {{.Architecture}}' | grep -Ex 'Docker daemon architecture: (aarch64|arm64)'
for pair in 'linux/amd64 x86_64' 'linux/arm64 aarch64'; do
    read -r platform expected <<< "$pair"
    result=$(docker --context "$context" run --rm --platform "$platform" "$image" uname -m)
    printf '%s %s %s\n' "$context" "$platform" "$result"
    test "$result" = "$expected"
done
