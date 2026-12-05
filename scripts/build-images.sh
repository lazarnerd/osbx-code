#!/usr/bin/env bash
# Build (and optionally push) the osbx-code OCI images locally:
#   - osbx-code-server (host webapp container)
#   - osbx-code-agent  (Kit v3 sandbox agent mixin)
#   - osbx-code-base   (Kit v3 minimal dev workload)
#
# Usage:
#   ./scripts/build-images.sh [--registry ghcr.io/lazarnerd/osbx-code] [--tag latest] [--push] [IMAGE...]
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)
REGISTRY="ghcr.io/lazarnerd/osbx-code"
TAG="latest"
PUSH=0
TARGETS=()

while [ $# -gt 0 ]; do
  case "$1" in
    --registry) REGISTRY="${2:?--registry needs a value}"; shift ;;
    --tag)      TAG="${2:?--tag needs a value}"; shift ;;
    --push)     PUSH=1 ;;
    -h|--help)  sed -n '2,8p' "$0"; exit 0 ;;
    *)          TARGETS+=("$1") ;;
  esac
  shift
done

if [ "${#TARGETS[@]}" -eq 0 ]; then
  TARGETS=(osbx-code-server osbx-code-agent osbx-code-base)
fi

cd "$ROOT"
for name in "${TARGETS[@]}"; do
  case "$name" in
    osbx-code-server)
      df="docker/server.Dockerfile"
      ;;
    osbx-code-agent)
      df="kits/mixins/osbx-code-agent/osbx-code-agent.dockerfile"
      ;;
    osbx-code-base)
      df="kits/workload/osbx-code-base/osbx-code-base.dockerfile"
      ;;
    *)
      echo "error: unknown image target '${name}' (expected: osbx-code-server, osbx-code-agent, osbx-code-base)" >&2
      exit 1
      ;;
  esac
  echo "==> building ${REGISTRY}/${name}:${TAG} (${df})"
  docker build -f "$df" -t "${REGISTRY}/${name}:${TAG}" .
  if [ "$PUSH" = 1 ]; then
    docker push "${REGISTRY}/${name}:${TAG}"
  fi
done
