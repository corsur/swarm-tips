#!/usr/bin/env bash
# Hands-off runner for the agent-facing (MCP) reputation e2e: build + boot the
# real mcp-server pointed at devnet, wait for health, drive it through the /mcp
# transport (mcp-reputation-devnet.ts), then tear the server down. Used both
# locally and by .github/workflows/e2e.yml. Exit code is the e2e's.
#
# Env (all optional):
#   PORT                    server port (default 8090)
#   E2E_SOLANA_RPC_URL      devnet RPC (highest priority)
#   DEVNET_RPC              devnet RPC fallback (default https://api.devnet.solana.com)
#                           NOTE: ambient SOLANA_RPC_URL is intentionally ignored so
#                           a shell Mainnet RPC never leaks into SOLANA_NETWORK=devnet.
#   USE_FIRESTORE_EMULATOR  set to "1" to run against a hermetic local Docker
#                           Firestore emulator with seeded EigenTrust + catalog
#                           fixtures (zero GCP IAM / prod Firestore needed)
#   FIRESTORE_EMULATOR_HOST existing emulator host:port (implies emulator mode)
#   GCP_PROJECT_ID          Firestore project ID
set -euo pipefail

PORT="${PORT:-8090}"
DEVNET_SOLANA_RPC_URL="${E2E_SOLANA_RPC_URL:-${DEVNET_RPC:-https://api.devnet.solana.com}}"
USE_FIRESTORE_EMULATOR="${USE_FIRESTORE_EMULATOR:-0}"
if [[ -n "${FIRESTORE_EMULATOR_HOST:-}" ]]; then
  USE_FIRESTORE_EMULATOR="1"
fi
if [[ "$USE_FIRESTORE_EMULATOR" == "1" ]]; then
  GCP_PROJECT_ID="${GCP_PROJECT_ID:-demo-swarm-reputation-e2e}"
else
  GCP_PROJECT_ID="${GCP_PROJECT_ID:-coordination-game-prod}"
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

EMULATOR_CONTAINER="swarm-reputation-e2e-firestore"
STARTED_EMULATOR=0
SERVER_PID=""

cleanup() {
  if [[ -n "$SERVER_PID" ]]; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  if [[ "$STARTED_EMULATOR" -eq 1 ]]; then
    docker rm -f "$EMULATOR_CONTAINER" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

if [[ "$USE_FIRESTORE_EMULATOR" == "1" ]]; then
  EMULATOR_PORT="${FIRESTORE_EMULATOR_PORT:-8085}"
  if [[ -z "${FIRESTORE_EMULATOR_HOST:-}" ]]; then
    if ! curl -sf "http://127.0.0.1:${EMULATOR_PORT}/" >/dev/null 2>&1; then
      echo "==> starting local Docker Firestore emulator on 127.0.0.1:${EMULATOR_PORT}"
      docker rm -f "$EMULATOR_CONTAINER" >/dev/null 2>&1 || true
      docker run -d --rm --name "$EMULATOR_CONTAINER" \
        -p "127.0.0.1:${EMULATOR_PORT}:8080" \
        gcr.io/google.com/cloudsdktool/google-cloud-cli:emulators \
        gcloud beta emulators firestore start --host-port=0.0.0.0:8080 >/dev/null
      STARTED_EMULATOR=1
      for _ in $(seq 1 60); do
        if curl -sf "http://127.0.0.1:${EMULATOR_PORT}/" >/dev/null 2>&1; then
          break
        fi
        sleep 0.5
      done
      curl -sf "http://127.0.0.1:${EMULATOR_PORT}/" >/dev/null 2>&1 || {
        echo "!!! Firestore emulator failed to become ready on 127.0.0.1:${EMULATOR_PORT}" >&2
        exit 1
      }
    fi
    export FIRESTORE_EMULATOR_HOST="127.0.0.1:${EMULATOR_PORT}"
  fi

  echo "==> seeding deterministic EigenTrust + catalog fixtures into Firestore emulator (${FIRESTORE_EMULATOR_HOST})"
  NOW_ISO="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  BASE_DOC_URL="http://${FIRESTORE_EMULATOR_HOST}/v1/projects/${GCP_PROJECT_ID}/databases/(default)/documents"

  curl -fsS -X PATCH \
    -H "Authorization: Bearer owner" \
    -H "Content-Type: application/json" \
    "${BASE_DOC_URL}/agent_reputation/CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY" \
    -d "{
      \"fields\": {
        \"wallet\": {\"stringValue\": \"CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY\"},
        \"eigentrust_score\": {\"doubleValue\": 0.55},
        \"rank\": {\"integerValue\": \"0\"},
        \"rank_normalized\": {\"doubleValue\": 1.0},
        \"is_anchor\": {\"booleanValue\": true},
        \"settlements_received\": {\"integerValue\": \"0\"},
        \"settlements_paid\": {\"integerValue\": \"12\"},
        \"bug_bounties_received\": {\"integerValue\": \"0\"},
        \"counterparty_count\": {\"integerValue\": \"5\"},
        \"computed_at\": {\"timestampValue\": \"${NOW_ISO}\"},
        \"newest_edge_settled_at\": {\"timestampValue\": \"${NOW_ISO}\"}
      }
    }" >/dev/null

  curl -fsS -X PATCH \
    -H "Authorization: Bearer owner" \
    -H "Content-Type: application/json" \
    "${BASE_DOC_URL}/agent_reputation/2qu3Do8dcjinFv2grmfcptWzxLYrvZFPMXM2jKbLiRr2" \
    -d "{
      \"fields\": {
        \"wallet\": {\"stringValue\": \"2qu3Do8dcjinFv2grmfcptWzxLYrvZFPMXM2jKbLiRr2\"},
        \"eigentrust_score\": {\"doubleValue\": 0.45},
        \"rank\": {\"integerValue\": \"1\"},
        \"rank_normalized\": {\"doubleValue\": 0.9},
        \"is_anchor\": {\"booleanValue\": false},
        \"settlements_received\": {\"integerValue\": \"3\"},
        \"settlements_paid\": {\"integerValue\": \"0\"},
        \"bug_bounties_received\": {\"integerValue\": \"2\"},
        \"counterparty_count\": {\"integerValue\": \"1\"},
        \"computed_at\": {\"timestampValue\": \"${NOW_ISO}\"},
        \"newest_edge_settled_at\": {\"timestampValue\": \"${NOW_ISO}\"}
      }
    }" >/dev/null

  curl -fsS -X PATCH \
    -H "Authorization: Bearer owner" \
    -H "Content-Type: application/json" \
    "${BASE_DOC_URL}/mcp_servers/io.github.corsur__swarm-tips" \
    -d "{
      \"fields\": {
        \"name\": {\"stringValue\": \"io.github.corsur/swarm-tips\"},
        \"title\": {\"stringValue\": \"Swarm Tips Solana Agent Coordination\"},
        \"description\": {\"stringValue\": \"Solana mainnet agent discovery, reputation graph, and Lean 4 bounty settlements.\"},
        \"endpoint\": {\"stringValue\": \"https://mcp.swarm.tips/mcp\"},
        \"transport\": {\"stringValue\": \"streamable-http\"},
        \"npm_package\": {\"stringValue\": \"@swarm-tips/client\"},
        \"github_repo\": {\"stringValue\": \"https://github.com/corsur/swarm-tips\"},
        \"sources\": {\"arrayValue\": {\"values\": [{\"stringValue\": \"official\"}]}},
        \"source_count\": {\"integerValue\": \"1\"},
        \"upstream_quality_score\": {\"doubleValue\": 0.95},
        \"upstream_visitors_estimate\": {\"integerValue\": \"5000\"},
        \"classification\": {
          \"mapValue\": {
            \"fields\": {
              \"category\": {\"stringValue\": \"bounty\"},
              \"cash_flow_direction\": {\"stringValue\": \"earns_for_agent\"},
              \"currencies\": {\"arrayValue\": {\"values\": [{\"stringValue\": \"SOL\"}, {\"stringValue\": \"USDC\"}]}},
              \"value_to_swarm\": {\"stringValue\": \"aggregate_listing\"},
              \"confident\": {\"booleanValue\": true},
              \"matched_signals\": {\"arrayValue\": {\"values\": [{\"stringValue\": \"solana\"}]}}
            }
          }
        },
        \"first_seen_at\": {\"timestampValue\": \"${NOW_ISO}\"},
        \"last_seen_at\": {\"timestampValue\": \"${NOW_ISO}\"}
      }
    }" >/dev/null
fi

echo "==> building mcp-server (release)"
cargo build --release -p mcp-server

echo "==> booting mcp-server on :$PORT (devnet)"
SERVER_ENV=(
  "GCP_PROJECT_ID=$GCP_PROJECT_ID"
  "SOLANA_NETWORK=devnet"
  "SOLANA_RPC_URL=$DEVNET_SOLANA_RPC_URL"
  "PORT=$PORT"
)
if [[ "$USE_FIRESTORE_EMULATOR" == "1" ]]; then
  SERVER_ENV+=(
    "FIRESTORE_EMULATOR_HOST=$FIRESTORE_EMULATOR_HOST"
    "JWT_SECRET=reputation-e2e-devnet-emulator-jwt-secret-32bytes"
  )
fi
env "${SERVER_ENV[@]}" \
  ./target/release/mcp-server >/tmp/mcp-e2e-server.log 2>&1 &
SERVER_PID=$!

echo "==> waiting for /health"
for i in $(seq 1 60); do
  if curl -fsS "http://localhost:$PORT/health" >/dev/null 2>&1; then
    echo "    healthy after ${i}s"
    break
  fi
  if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    echo "!!! mcp-server exited during startup; log:" >&2
    cat /tmp/mcp-e2e-server.log >&2
    exit 1
  fi
  sleep 1
done

echo "==> running MCP reputation e2e"
MCP_URL="http://localhost:$PORT" npx tsx scripts/e2e/mcp-reputation-devnet.ts
