#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_DIR="$(mktemp -d)"
trap 'rm -rf "$OUT_DIR"' EXIT

docker build \
  --file "${SCRIPT_DIR}/Dockerfile" \
  --target artifact \
  --output "type=local,dest=${OUT_DIR}" \
  "${SCRIPT_DIR}"

cp "${OUT_DIR}/quickjs_guest.wasm" "${SCRIPT_DIR}/quickjs_guest.wasm"
SHA="$(shasum -a 256 "${SCRIPT_DIR}/quickjs_guest.wasm" | awk '{print $1}')"
SIZE="$(wc -c < "${SCRIPT_DIR}/quickjs_guest.wasm" | tr -d ' ')"
echo "Built ${SCRIPT_DIR}/quickjs_guest.wasm (${SIZE} bytes, sha256=${SHA})"
