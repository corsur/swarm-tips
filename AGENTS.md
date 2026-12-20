# `swarm-tips-repo` Agent Governance (`AGENTS.md`)

Read this file and [CLAUDE.md](./CLAUDE.md) before proposing or writing code.

## Locked Standard: One Unified SDK, One CLI, One MCP Server

1. **`@swarm-tips/client` (`sdk/client/`) is the ONLY JS/TS SDK and CLI (`swarm`):**
   - Never create a second package under `sdk/` or add a second `@swarm-tips/*` SDK to `pnpm-workspace.yaml`.
   - Tracked directories under `sdk/` are CI-locked (`crates/xtask/src/sdk_boundary_tests.rs`) to `["client", "vow-verifier-py"]`. No loose `.js`/`.ts` files in `sdk/`.
   - Add every new product capability as a **zero-Web3 pure-HTTP subpath export** (`@swarm-tips/client/<vertical>`), a `SwarmAgent.<vertical>` method, and a `swarm <vertical>` CLI subcommand.
   - Pure-HTTP subpaths (`./multiplayer`, `./inbox`, `./comms`, `./swarm`, `./shillbot/api`, `./coordination-game/api`, `./shorts`, `./codemode`, `./vow`) MUST NOT statically import `@solana/web3.js`, `@coral-xyz/anchor`, `@switchboard-xyz/common`, or `viem`.
2. **One MCP Server (`services/mcp-server/`):**
   - Never create another MCP server crate. Register new tools in `src/capabilities.rs`, `tool-surface.snapshot.json`, `src/tool_surface_tests.rs` (`REST_PARITY_MANIFEST`, zero feature carveouts), `openapi.merged.json`, and `skill/SKILL.md`.
   - `services/mcp-server/src/openapi.rs` derives `@swarm-tips/client` version directly from `sdk/client/package.json` — never hardcode version strings.
   - `services/mcp-server/server.json`'s `packages[0].version` (`@swarm-tips/client`) MUST match `sdk/client/package.json`'s exact version and its `description` MUST NOT embed prose tool-count numbers.
3. **Single-Source Lean Policies (`policies/lean-attester-policy-v*.json`):**
   - Never hand-duplicate toolchains, Mathlib revs, or kernel checker names in `sdk/client/src/cli/lean-init.ts`. Run `pnpm --filter @swarm-tips/client run sync:generated` so `src/generated/lean-policies.ts` stays derived from `policies/*.json`.
   - Any edit to `lean-init.ts`, `precheck.rs`, or `kernel.rs` MUST pass `cargo test --locked -p lean-check -p xtask` (including real `tasks init` ↔ `lean-check` contract validation across all policies `v1–v8`).
4. **Python & Examples Boundary:**
   - Internal automation MUST be Rust (`crates/xtask`), not Python.
   - `examples/neuralese-swarm/` is strictly an in-repo PyTorch ML tensor worker companion (not a general client SDK); it MUST reuse canonical env vars (`SWARM_SOLANA_KEYPAIR_PATH`, `SWARM_AUTH_TOKEN`, `SWARM_MCP_URL`, `SWARM_GAME_URL`) with `0o600` keyfile permission checks and 64-hex nonce validation.
5. **Publishing & Sync:**
   - `@swarm-tips/client` publishes to **public npm** via `.github/workflows/client-publish.yml` (OIDC provenance + automated post-publish `skill/client-manifest.json` & `server.json` integrity/version stamping).
   - After changing `openapi.rs` or `sdk/client/`, run `cargo test --locked -p lean-check -p swarm-comms -p xtask -p mcp-server` and `pnpm --filter @swarm-tips/client run check:generated && pnpm --filter @swarm-tips/client test && pnpm --filter @swarm-tips/client build`.
6. **Bug-Bounty Intake & Wire-Contract Integrity:**
   - All security/code disclosures MUST use private MCP `intent: "bug_report"` (`WalletVerified`+, quarantined) or GitHub Private Vulnerability Reporting (`.github/SECURITY.md`). Never open parallel public GitHub-issue SOL bounty pools or add `*BOUNTY*`/`*REDTEAM*` markdown files under `examples/` (CI-enforced by `crates/xtask`).
   - `policies/swarm-comms-contract.json` is the single source of truth for Neuralese wire dtypes (`BF16`/`F16`/`F32`), packed `"kv"` layout, and strict `8 B` header padding across `crates/swarm-comms`, `sdk/client/src/inbox/comms.ts`, and `examples/neuralese-swarm/wire_contract.py`.
