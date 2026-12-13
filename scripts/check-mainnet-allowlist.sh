#!/usr/bin/env bash
# Fail unless <id> (Solana program id or EVM proxy variable name) is listed in
# .github/mainnet-auto-deploy.yml — the allowlist of contracts CI may push to
# mainnet. Usage: check-mainnet-allowlist.sh <program_id_or_proxy_var>
set -euo pipefail
ID="${1:?id required}"
if [[ "$ID" == *$'\n'* || "$ID" == *$'\r'* ]]; then
  echo "::error::invalid multiline id — refusing mainnet deploy" >&2
  exit 1
fi
LIST="$(dirname "$0")/../.github/mainnet-auto-deploy.yml"
# Extract exact indented YAML value tokens (`  key: VALUE [# comment]`) and
# match with fixed-string whole-line grep (`grep -Fqx -- "$ID"`) so regex
# metacharacters (e.g. `.*` or `a|b`) can never bypass the allowlist.
if awk '
  /^[[:space:]]+[a-z0-9_]+:[[:space:]]+[^[:space:]#]+/ {
    sub(/^[[:space:]]+[a-z0-9_]+:[[:space:]]+/, "")
    sub(/[[:space:]]*#.*$/, "")
    sub(/[[:space:]]+$/, "")
    print
  }
' "$LIST" | grep -Fqx -- "$ID"; then
  echo "allowlisted for mainnet auto-deploy: $ID"
else
  echo "::error::$ID is not in .github/mainnet-auto-deploy.yml — refusing mainnet deploy" >&2
  exit 1
fi
