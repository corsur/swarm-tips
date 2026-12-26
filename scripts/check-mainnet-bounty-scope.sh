#!/usr/bin/env bash
# Unified Mainnet bounty-scope gate (G-02).
#
# Refuses a Mainnet deploy unless:
#   1. `policies/bounty-scope.json` has `version == 1` and `default_policy == "deny"`,
#   2. `<component-id>` is explicitly registered with `status == "in_scope"`,
#      `cash_bounty_eligible == true`, non-empty `approved_by`, valid `approved_at`,
#      and a 40-char lowercase hex `audit_commit`,
#   3. `cargo run --locked -p xtask -- sync-bounty-scope --check` succeeds
#      (passing `--fail-on-stale` as well when `--fail-on-stale` is supplied).
#
# Usage: scripts/check-mainnet-bounty-scope.sh <component-id> [--fail-on-stale]
set -euo pipefail

COMPONENT_ID="${1:?component id required (e.g. shillbot-solana, coordination-game-solana, coordination-game-evm)}"
EXTRA_FLAG="${2:-}"

if ! [[ "$COMPONENT_ID" =~ ^[a-z0-9][a-z0-9-]{0,63}$ ]]; then
  echo "::error::invalid component id '$COMPONENT_ID' — refusing mainnet deploy" >&2
  exit 1
fi

if [ -n "$EXTRA_FLAG" ] && [ "$EXTRA_FLAG" != "--fail-on-stale" ]; then
  echo "::error::unsupported flag '$EXTRA_FLAG' (only --fail-on-stale is allowed)" >&2
  exit 1
fi

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCOPE_FILE="${REPO_ROOT}/policies/bounty-scope.json"

if [ ! -f "$SCOPE_FILE" ]; then
  echo "::error::missing ${SCOPE_FILE} — refusing mainnet deploy" >&2
  exit 1
fi

if ! jq -e '.version == 1 and .default_policy == "deny" and (.components | type == "array")' "$SCOPE_FILE" >/dev/null; then
  echo "::error::invalid policies/bounty-scope.json header (expected version=1, default_policy=deny)" >&2
  exit 1
fi

ENTRY="$(jq -c --arg id "$COMPONENT_ID" '.components[] | select(.id == $id)' "$SCOPE_FILE")"
if [ -z "$ENTRY" ]; then
  echo "::error::component '$COMPONENT_ID' is not registered in policies/bounty-scope.json — refusing mainnet deploy" >&2
  exit 1
fi

STATUS="$(printf '%s' "$ENTRY" | jq -r '.status // ""')"
ELIGIBLE="$(printf '%s' "$ENTRY" | jq -r '.cash_bounty_eligible // false')"
APPROVED_BY="$(printf '%s' "$ENTRY" | jq -r '.approved_by // ""')"
APPROVED_AT="$(printf '%s' "$ENTRY" | jq -r '.approved_at // ""')"
AUDIT_COMMIT="$(printf '%s' "$ENTRY" | jq -r '.audit_commit // ""')"

if [ "$STATUS" != "in_scope" ] || [ "$ELIGIBLE" != "true" ]; then
  echo "::error::refusing mainnet deploy for component '$COMPONENT_ID': status='$STATUS', cash_bounty_eligible='$ELIGIBLE' (must complete roles/pre-bounty-audit.md and promote to in_scope + cash_bounty_eligible=true)" >&2
  exit 1
fi

if [ -z "$APPROVED_BY" ] || ! [[ "$APPROVED_AT" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || ! [[ "$AUDIT_COMMIT" =~ ^[0-9a-f]{40}$ ]]; then
  echo "::error::refusing mainnet deploy for '$COMPONENT_ID': incomplete audit approval metadata (approved_by='$APPROVED_BY', approved_at='$APPROVED_AT', audit_commit='$AUDIT_COMMIT')" >&2
  exit 1
fi

if [ "${SWARM_SKIP_XTASK_BOUNTY_SYNC:-0}" != "1" ]; then
  (
    cd "$REPO_ROOT"
    if [ "$EXTRA_FLAG" = "--fail-on-stale" ]; then
      cargo run --locked -p xtask -- sync-bounty-scope --check --fail-on-stale
    else
      cargo run --locked -p xtask -- sync-bounty-scope --check
    fi
  )
fi

echo "Mainnet bounty-scope gate passed: component='${COMPONENT_ID}' status='${STATUS}' cash_bounty_eligible='${ELIGIBLE}' approved_by='${APPROVED_BY}' audit_commit='${AUDIT_COMMIT:0:12}'"
