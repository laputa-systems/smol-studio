#!/usr/bin/env bash
# KUBECONFIG or the explicitly named kubectl context must point at the matching local cluster.
set -euo pipefail
docker_context=${1:?Usage: local-kubernetes-image.sh DOCKER_CONTEXT KUBE_CONTEXT}
kube_context=${2:?Missing Kubernetes context}
client=(kubectl --context "$kube_context" --namespace default)
engine=(docker --context "$docker_context")
"${client[@]}" wait --for=create serviceaccount/default --timeout=120s
work=$(mktemp -d)
name="studio-image-$(date +%s)-$$"
tag="example/$name:dev"
cleanup() {
    "${client[@]}" delete pod "$name-1" "$name-2" --ignore-not-found --wait=false >/dev/null || :
    "${engine[@]}" image rm "$tag" >/dev/null 2>&1 || :
    rm -r "$work"
}
trap cleanup EXIT
cat > "$work/Dockerfile" <<'DOCKERFILE'
FROM public.ecr.aws/docker/library/alpine@sha256:bc21487101ae47172509130ee1092cc273a831968d64b617776d1f69c81e42ab
COPY payload /payload
CMD ["cat", "/payload"]
DOCKERFILE
for revision in 1 2; do
    printf 'revision %s\n' "$revision" > "$work/payload"
    "${engine[@]}" build --tag "$tag" "$work"
    ref=$tag
    if [[ -n ${STUDIO_CLUSTER:-} ]]; then
        ref=$("${STUDIO_BIN:-smol-studio}" --wait-for-kubernetes-image "$STUDIO_CLUSTER" "$tag")
    fi
    "${client[@]}" run "$name-$revision" --restart=Never --image="$ref" --image-pull-policy=Never
    "${client[@]}" wait "pod/$name-$revision" --for="jsonpath={.status.phase}=Succeeded" --timeout=120s
    actual=$("${client[@]}" logs "$name-$revision")
    printf '%s pod %s returned %s\n' "$docker_context" "$revision" "$actual"
    test "$actual" = "revision $revision"
done
