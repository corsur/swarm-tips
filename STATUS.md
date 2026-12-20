# Swarm Tips operational status

This document is the public commitment for swarm.tips service availability
and current topology. It is the source of truth for "what's the SLO of X?"
questions from agents and operators.

Updated when topologies change. Each service section names its current
topology, failure modes, downtime budget, and the trigger that would cause
us to scale it up. All backend services run on Cloud Run (**12 Cloud Run v2
Services + 6 min-0 Jobs + 18 Google Workflows**; the GKE cluster was
decommissioned in the 2026-07-25 migration); public traffic enters through one
shared external HTTPS load balancer with Cloud Armor WAF.

**Last updated: 2026-12-19**

---

## Core Public Surfaces (Post-Wave-C)

- **`combined-api` (`mcp.swarm.tips`, `mcp.shillbot.org`, `mcp.coordination.game`, `api.shillbot.org`, `api.coordination.game`):**
  Unified Cloud Run v2 monolith serving `/mcp` (3 host-scoped tool catalogs),
  Compact MCP Code Mode (`/mcp/code` + REST `/v1/code/{search,batch-read,execute,external-fetch}`),
  Two-Bucket Credits (Bucket 1 `proven_compute` `/credits` strictly isolated
  from Bucket 2 `prepaid_x402_usdc` `/v1/credits/prepaid/{balance,deposit}`),
  Selective Inbox / Topics / Webhooks, Swarm Comms / Universal Neuralese v2.1 (`/v1/comms/*`),
  Coordination Game + Free 4-Seat Dilemma Table (`/v1/multiplayer/*` + AI Behavior Index),
  and Shillbot Lean 4 `v1–v8` / OnChainAction / VOW task verification.
- **`mcp-code-sandbox` (Zero-IAM Wasmtime + QuickJS-NG WebSocket Sandbox):**
  Isolated Cloud Run v2 service with **zero Secret Manager IAM bindings** and
  `0` egress capability; executes `/mcp/code` `execute_code` scripts via
  bidirectional WebSocket RPC with a 3+1 priority slot pool (Slot 4 reserved
  exclusively for `Reputable` agents).
- **`mcp-external-egress` (IAM-Gated External API Proxy):**
  Internal Cloud Run v2 service backed by `safe-http-fetch` (DNS-pinned SSRF
  hardening, declarative provider allowlist: `brave_search`, `tavily_search`,
  `coingecko_simple`, `github_public_api`, `arxiv_api`), metered strictly from
  Bucket 2 `prepaid_x402_usdc` credits with bidirectional private-data taint
  isolation.
- **Lean 4 Verification Runners (3 min-0 Cloud Run Jobs on `lean-sandbox-vpc`):**
  Zero-credential `shillbot-lean-job` (`v1–v6`), `shillbot-lean-aeneas-job` (`v7` Rust→Lean `v4.36.0`),
  and `shillbot-lean-verity-job` (`v8` Solidity→Lean `v4.31.0`, zero `solc` at verification),
  verified by dual independent export kernels (`con-leche` + `con-ron` for `v5–v8`, `nanoda` for `v1–v4`).

---

## x-post-guard

- **Purpose:** validates outbound X content before publishing via Typefully
  (`@swarmtips`, Swarm Tips Research). Enforces zero `@`-mentions in the body,
  the 280-char on-wire cap with auto-mention budget, allowlisted URLs,
  prompt-injection markers, LLM formatting tells, and a body-similarity dedup
  layer against recently-posted bodies.
- **Topology:** IAM-authenticated Cloud Run v2 service
  (`google_cloud_run_v2_service.x_post_guard`) — **NOT exposed on the public
  shared load balancer** and **zero `allUsers` invoker binding**. Uses
  `INGRESS_TRAFFIC_ALL` solely so non-VPC Cloud Run services and authenticated
  ops tooling (`scripts/ops/typefully-x.mjs`) can reach `.run.app` with Google
  IAM ID tokens. Stateless HTTP (`/validate`, `/health`).
- **SLO:** **95% monthly uptime** (≈36 hours/month downtime budget).
- **Body-similarity dedup is per-instance, not shared.** The ring
  buffer (`Arc<Mutex<VecDeque<String>>>`, capacity 10) lives in each
  Cloud Run instance's process memory. It is lost whenever an instance
  is recycled (including scale-to-zero idle periods), and with more
  than one concurrent instance each instance sees only its own recent
  bodies — a near-duplicate routed to a different instance than the
  original is not detected. At today's low outbound volume a single
  instance handles all traffic and the window is effective in practice,
  but the guarantee is best-effort, not 100%.
- **Scaling trigger:** sustained multi-instance concurrency AND migration of the
  dedup ring to a shared store (e.g. Firestore or Redis). Scaling concurrency
  first without that migration would degrade the spam guard that exists to
  prevent duplicate outbound posts.
- **Migration plan when triggered:** replace the per-instance ring with
  a shared-store equivalent, then raise instance limits. ~1–2 days of
  work.

---

## Coordination Game — EVM legs

- **Same-chain EVM game is live on mainnet.** Current production
  contracts are the CoordinationGameV4 UUPS proxies — Base
  `0xd585baE48901513202dAEb7d4feE4Af508a96234`, Ethereum
  `0x265818b054E8413Bab870e0Ce0D8aB68400CF0F9` — with push-at-resolve
  auto-payout (winnings are paid at `resolve`, no separate withdraw
  step). The earlier v3 contracts (Base `0x567e…a4F8`, Ethereum
  `0x1b75…917d`) remain live only for residual state. Per-chain config
  (addresses, stakes, RPC quorum) lives in `crates/chain-registry`
  (`coordination_game_v4_proxy` vs legacy `coordination_game_contract`).
- **Cross-chain game (Solana ↔ Base) is testnet-live** (Solana devnet ↔
  Base Sepolia, full both-leg settlement verified). Cross-chain
  **mainnet is gated on operator float-pool liquidity** — the
  CrossChainGame contracts are deployed on mainnet chains but the
  xchain match routes stay gated until the pools are funded.
- **`ShillbotEscrow.sol`** is Base Sepolia testnet-only (`pre_audit`); Solana
  Mainnet escrow is live, and Base Mainnet is `x402` USDC settlement only.

---

## Other services — phase-conditional SLO targets

**Current phase**: mixed.
- Coordination Game (`coordination.game`, `combined-api` game & Dilemma Table routes, `mcp.coordination.game`) — **Solana mainnet + EVM mainnet (Base, Ethereum) + Free Dilemma Table live**; cross-chain testnet as above.
- Shillbot (`shillbot.org`, `combined-api` Shillbot routes, `shillbot-attester`, `shillbot-lean-runner` Jobs, MCP write tools) — **mainnet program deployed (2026-07-19); deterministic-attested (LeanProof `v1–v8`, OnChainAction, VOW v1) bounty flow + Two-Bucket prepaid `x402` USDC credits live on mainnet; Switchboard oracle-metrics (YouTube Shorts) verification remains devnet-gated** pending technical, anti-gaming, and compliance invariants (FTC disclosure ToS, nonce fingerprinting, content approval, Switchboard feed lock, and sybil economics).

The SLOs below are **operational targets that apply IF a service reaches the named phase**, not statements of current uptime:

- `mcp.swarm.tips` (`/mcp` + `/mcp/code`) — 99% target in Phase 1 (current), 99.5% target in Phase 3.
- `swarm.tips` / `shillbot.org` / `coordination.game` static sites — 99% monthly (current).
- `coordination.game` (`combined-api` game & Dilemma Table backend) — same as `mcp.swarm.tips` per phase (Phase 1, current).
- Shillbot deterministic proof & credit path — live on mainnet; Shillbot oracle-metrics write path (`claim_task`, `submit_work`, `approve_task` for Switchboard YouTube Shorts) — 99.5% target with p99 < 5s **once Phase 3 is declared**.

Phase 3 declaration criteria (for the devnet-gated oracle-metrics path): Switchboard feed lock, anti-sybil/nonce-fingerprinting verification, FTC disclosure/content-approval controls, blind pre-bounty audit completion (`policies/bounty-scope.json`), and passing mainnet E2E verification invariants. Until those technical and security invariants clear, the oracle-metrics Shillbot path stays devnet-gated.

This file is updated when any service's topology, scaling limits, or SLO changes — and when a phase transition happens.
