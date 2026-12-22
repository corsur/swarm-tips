# Mainnet deploy policy & allowlist

**All four workspace Solana programs (`coordination_game`, `shillbot`, `extension_registry`, `extension_credit`) run the same staged CI/CD pipeline:** on merges to `main` that touch a program's sources, CI runs `test → deploy-devnet → deploy-mainnet` automatically — safe specifically because Solana programs are upgradeable in place (`solana program deploy` swaps bytecode and preserves every PDA's state). Manual `workflow_dispatch` (`target=devnet` or `target=mainnet`) is also restricted strictly to `refs/heads/main`.

The trigger for each program lives in its workflow's `deploy-devnet` / `deploy-mainnet` job `if:` conditions and is gated by `.github/mainnet-auto-deploy.yml` via `scripts/check-mainnet-allowlist.sh`; this table mirrors those workflows:

| Program | Workflow | `deploy-devnet` trigger | `deploy-mainnet` trigger |
|---|---|---|---|
| `coordination_game` | `coordination-game.yml` | **Auto on push to `main`** (path-filtered) after `test` passes; also `workflow_dispatch` on `main` (`target=devnet`). Runs `reconcile-solana-stake.ts` + `check-program-parity.sh`. | **Auto on push to `main`**, staged `test → deploy-devnet → deploy-mainnet`; also `workflow_dispatch` on `main` (`target=mainnet`, devnet skipped). Uses `environment: mainnet` + `.github/mainnet-auto-deploy.yml`. |
| `shillbot` | `shillbot-program.yml` | **Auto on push to `main`** (path-filtered) after `test` passes; also `workflow_dispatch` on `main` (`target=devnet`). | **Auto on push to `main`**, staged `test → deploy-devnet → deploy-mainnet`; also `workflow_dispatch` on `main` (`target=mainnet`, devnet skipped). Uses `environment: mainnet` + `.github/mainnet-auto-deploy.yml`. |
| `extension_registry` | `extension-registry-program.yml` | **Auto on push to `main`** (path-filtered) after `test` passes; also `workflow_dispatch` on `main` (`target=devnet`). | **Auto on push to `main`**, staged `test → deploy-devnet → deploy-mainnet`; also `workflow_dispatch` on `main` (`target=mainnet`, devnet skipped). Runs idempotent `GlobalState` initialize. Uses `environment: mainnet` + `.github/mainnet-auto-deploy.yml`. |
| `extension_credit` | `extension-credit-program.yml` | **Auto on push to `main`** (path-filtered) after `test` passes; also `workflow_dispatch` on `main` (`target=devnet`). | **Auto on push to `main`**, staged `test → deploy-devnet → deploy-mainnet`; also `workflow_dispatch` on `main` (`target=mainnet`, devnet skipped). Uses `environment: mainnet` + `.github/mainnet-auto-deploy.yml`. |

For EVM contracts:
- Fresh deployments (`deploy-evm-testnet.yml`, `deploy-evm-mainnet.yml`) are **manual `workflow_dispatch` on `main` only** (`deploy-evm-mainnet.yml` additionally requires `confirm=DEPLOY-MAINNET`, `environment: mainnet`, and `policies/bounty-scope.json` `in_scope` promotion for fresh deploys).
- UUPS implementation upgrades (`auto-upgrade-evm-testnet.yml`) auto-upgrade **Base Sepolia testnet** (`CoordinationGameV4` and `CrossChainGame`) after a green `EVM Contracts` push run on `main`; **Mainnet UUPS upgrades** (`upgrade-mainnet`, `upgrade-xchain-mainnet`) are **manual `workflow_dispatch` on `main` only** (staged behind the Base Sepolia upgrade, gated by `environment: mainnet`, `.github/mainnet-auto-deploy.yml`, and dedicated `EVM_MAINNET_DEPLOYER`).

Auto-deploy on push means a red test suite (`needs: test`) or a failed devnet deploy blocks the mainnet upgrade. Mainnet deploy steps read the premium RPC from GCP Secret Manager via main-only Workload Identity Federation and fail loud (red CI) if the RPC read or deploy fails — they never silently fall back to the flaky public endpoint (the a685cdf lesson).

If you change any `deploy-devnet` or `deploy-mainnet` trigger, update this table and `README.md` in the same commit.

## Cleared for mainnet

**The canonical allowlists are `Anchor.toml`'s `[programs.mainnet]` section and `.github/mainnet-auto-deploy.yml`.**
Every mainnet deploy job runs `scripts/check-mainnet-allowlist.sh` against `.github/mainnet-auto-deploy.yml` before deploying, and `Anchor.toml` pins the exact program IDs. To make a new program mainnet-eligible you must add it to both files (a reviewable diff). This table mirrors that list and adds status:

| Program | Program ID | Status |
|---|---|---|
| `coordination_game` | `2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P` | ✅ Live. Auto-upgrades on merge to `main` (staged behind devnet). |
| `shillbot` | `2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi` | ✅ Live. Auto-upgrades on merge to `main` (staged behind devnet). LeanProof bounties have paid out on mainnet; the daily `mainnet-smoke.yml` preflight checks the earn→verify→pay invariants. The client-nonce `create_task` change (a685cdf) is deployed. **Open item:** the C2 `Task.payout_to` extension (315 → 347-byte Task layout, realloc path) shipped without the originally-planned external settlement audit — the freeze that used to gate this was overtaken by the mainnet launch. If a settlement audit happens, C2 is in scope. |
| `extension_registry` | `H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j` | ✅ Live. Allowlisted in `.github/mainnet-auto-deploy.yml` and auto-upgrades on merge to `main` (staged behind `cargo test --locked -p extension-registry`, Bankrun tests, and devnet deploy); its `deploy-mainnet` job also runs the idempotent `GlobalState` initialize (authority = treasury = root wallet). |
| `extension_credit` | `Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh` | ✅ Live on mainnet and devnet (powers zero-extraction proof-gated `$0`-SOL onboarding: atomically advances exact `561,350`-lamport `AgentState` rent inside `POST /tasks/{id}/build-verify` for passing M2 Open-Competition winners, recouped at `finalize`; legacy upfront liquid-SOL `POST /agent/onboard` is retired). Allowlisted in `.github/mainnet-auto-deploy.yml` and auto-upgrades on merge to `main` (staged behind `cargo test --locked -p extension-credit -p extension-credit-core`, Bankrun tests, and devnet deploy). |

## Devnet-only (in development — never mainnet)

_None currently — all four workspace programs in `Anchor.toml` are cleared and live on mainnet._

## Manual dispatch (out-of-band deploys or recovery)

Only for a program in the **Cleared** table, strictly on `--ref main`, after its changes are reviewed:

```
gh workflow run extension-registry-program.yml --ref main -f target=mainnet
```

or trigger `deploy-mainnet` / `deploy-devnet` from the Actions UI on `main` (selecting `target=mainnet` or `target=devnet`).
Dispatch works for all four programs when you need a deploy without a code change (e.g. re-running after a transient RPC failure). Non-`main` dispatches are blocked by job-level `github.ref == 'refs/heads/main'` guards so deployer keys are never exposed outside `main`.

### `coordination_game` builds mainnet WITH `--features mainnet`

A Solana program binary can't observe its own cluster at runtime, but the cross-chain leg-A chain tag (`solana_chain_tag`) must be this cluster's genesis. So the cluster is a **build-time** feature: the `deploy-mainnet` job builds `cargo build-sbf --manifest-path programs/coordination-game/Cargo.toml --sbf-out-dir target/deploy --arch v3 -- --features mainnet` (mainnet Solana genesis); every other build (test job, devnet job, local) omits it (devnet genesis). **If a mainnet build ever ships without `--features mainnet`, all cross-chain settlement breaks with `XCertMismatch`** — the same-chain game is unaffected (the tag is cross-chain-only). This is enforced only by the workflow step; keep the flag on that step.

## Devnet SOL & parity

All four Solana programs auto-run `deploy-devnet` on push to `main` when their sources change so devnet never drifts behind auto-deployed mainnet, deploying in place via `solana program deploy` (buffer rent only, auto-reclaimed). `scripts/check-program-parity.sh` checks ELF size and sBPF ISA parity across mainnet and devnet for all four programs (`coordination_game`, `shillbot`, `extension_credit`, `extension_registry`).
