# Mainnet Multisig & Timelock Custody Migration Runbook

**Owner:** Swarm Tips Security & Protocol Operations (`Swarm Tips Research`)
**Scope:** Production Mainnet upgrade authorities and proxy ownership across Solana Mainnet, Base Mainnet, and Ethereum Mainnet.
**Objective:** Retire single-key EOA / CI hot-key custody (`SOLANA_DEPLOY_KEYPAIR` and `EVM_MAINNET_DEPLOYER`) from direct Mainnet program upgrades and proxy administration, migrating custody to hardware-backed multisigs behind mandatory timelocks:
- **Solana Mainnet (`solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp`):** Squads v4 multisig + timelock (`timeLock` >= 48 hours / `172800` seconds), retiring `SOLANA_DEPLOY_KEYPAIR` to **buffer-proposal-only** (no direct Mainnet `program deploy`).
- **Base (`eip155:8453`) & Ethereum (`eip155:1`) Mainnets:** Safe multisig + OpenZeppelin `TimelockController` (48-hour minimum delay / `172800` seconds) owning each UUPS proxy via `Ownable2Step`.

---

## 1. Live Mainnet Asset Inventory

All addresses below are canonicalized from `policies/platform-constants.json`, `Anchor.toml`, `policies/security-floors.json`, and `crates/chain-registry/src/lib.rs`.

### 1.1 Solana Mainnet (`solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp`)

| Program | Program ID | Associated State / Notes | Pre-Migration Upgrade Authority |
|---|---|---|---|
| `shillbot` | `2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi` | `GlobalState` PDA: `FV6v93WcTB1G8xS8Z1kATR12oRKyapQ74uuRwmfTqQud` | `CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY` |
| `coordination-game` | `2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P` | Same-chain & cross-chain Coordination Game | `CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY` |
| `extension-registry` | `H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j` | Extension metadata & vouch registry | `CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY` |
| `extension-credit` | `Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh` | Gasless onboarding recoupable rent advance | `CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY` |

> **Important distinction:** On Solana, **BPF Upgrade Authority** (controls bytecode upgrades via BPF Loader Upgradeable) is distinct from **program-level state authority** (e.g., `shillbot` `GlobalState.authority` verified by `scripts/ops/check-mainnet-global-state.mjs` against `policies/security-floors.json`, and `coordination-game` `GlobalConfig` updated by `.github/workflows/reconcile-solana-stake.yml`). Migrate BPF upgrade authority first; update `GlobalState.authority` / `GlobalConfig` only in lockstep with `policies/security-floors.json` and operational scripts.

### 1.2 EVM Mainnets (UUPS Proxies, `Ownable2Step`)

| Chain (CAIP-2) | Contract | Proxy Address | Pre-Migration `owner()` | Dedicated `operatorSigner()` |
|---|---|---|---|---|
| Base (`eip155:8453`) | `CoordinationGameV4` | `0xd585baE48901513202dAEb7d4feE4Af508a96234` | `0x996213ed4099707059b8b5d7489ffF23dAC9770d` | `0x54a600649C2906f7Bb0D52E74818Ce025afd9A30` |
| Base (`eip155:8453`) | `CrossChainGame` | `0x44aC6Eb44692Bcf724d7975B91B299E2c553Ca12` | `0x996213ed4099707059b8b5d7489ffF23dAC9770d` | `0x54a600649C2906f7Bb0D52E74818Ce025afd9A30` |
| Ethereum (`eip155:1`) | `CoordinationGameV4` | `0x265818b054E8413Bab870e0Ce0D8aB68400CF0F9` | `0x996213ed4099707059b8b5d7489ffF23dAC9770d` | `0x54a600649C2906f7Bb0D52E74818Ce025afd9A30` |
| Ethereum (`eip155:1`) | `CrossChainGame` | `0xb84638E5d03AE68c5dC58408e05C001918A23fe9` | `0x996213ed4099707059b8b5d7489ffF23dAC9770d` | `0x54a600649C2906f7Bb0D52E74818Ce025afd9A30` |

> **Notes on EVM invariants & legacy contracts:**
> - Both `CoordinationGameV4.sol` and `CrossChainGame.sol` inherit OpenZeppelin `Ownable2Step` and override `acceptOwnership()` to enforce `owner() != operatorSigner()`. Never set `operatorSigner` equal to the `TimelockController` or Safe address.
> - `CrossChainGame.sol` exposes a dedicated `lockOperator` (storage slot 23) for routine lock-management operations so daily automation does not require `owner()` (and cannot invoke `_authorizeUpgrade` or `poolWithdraw`).
> - Legacy immutable v3 contracts (`0x567e114EB53228aFd9b20d7121668D4ce082a4F8` on Base; `0x1b75ddB73ebAC8aD7C0B26787B534e7Db0e7917d` on Ethereum) are superseded and non-upgradeable; they are excluded from UUPS migration.

---

## 2. Pre-Migration Baseline Audit Commands

Run all read-only inspection commands before executing any custody transfer and archive the full stdout with timestamp + block/slot numbers in the operator ceremony log.

### 2.1 Solana Mainnet Audit

```bash
export SOLANA_MAINNET_RPC="${SOLANA_MAINNET_RPC:-https://api.mainnet-beta.solana.com}"

for PROGRAM_ID in \
  2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi \
  2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P \
  H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j \
  Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh; do
  echo "=== Program: ${PROGRAM_ID} ==="
  solana program show "${PROGRAM_ID}" --url "${SOLANA_MAINNET_RPC}"
done

# Verify Shillbot GlobalState timing/authority floors match policies/security-floors.json
node scripts/ops/check-mainnet-global-state.mjs

# Verify all 4 Mainnet programs currently match expected pre-migration authority
for PROGRAM_ID in \
  2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi \
  2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P \
  H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j \
  Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh; do
  EXPECTED_AUTHORITY_PUBKEY=CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY \
    bash scripts/check-upgrade-authority.sh --cluster mainnet-beta --program-id "${PROGRAM_ID}"
done
```

### 2.2 Base & Ethereum Mainnet Audit

```bash
export BASE_RPC="${BASE_MAINNET_RPC_URL:-https://mainnet.base.org}"
export ETH_RPC="${ETH_MAINNET_RPC_URL:-https://ethereum-rpc.publicnode.com}"
export EIP1967_IMPL_SLOT="0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"

audit_evm_proxy() {
  local label="$1" rpc="$2" proxy="$3"
  echo "=== ${label} (${proxy}) ==="
  echo -n "owner():          "; cast call "${proxy}" "owner()(address)" --rpc-url "${rpc}"
  echo -n "pendingOwner():   "; cast call "${proxy}" "pendingOwner()(address)" --rpc-url "${rpc}"
  echo -n "operatorSigner(): "; cast call "${proxy}" "operatorSigner()(address)" --rpc-url "${rpc}"
  echo -n "paused():         "; cast call "${proxy}" "paused()(bool)" --rpc-url "${rpc}"
  echo -n "EIP-1967 impl:    "; cast storage "${proxy}" "${EIP1967_IMPL_SLOT}" --rpc-url "${rpc}"
}

audit_evm_proxy "Base CoordinationGameV4"     "${BASE_RPC}" 0xd585baE48901513202dAEb7d4feE4Af508a96234
audit_evm_proxy "Base CrossChainGame"         "${BASE_RPC}" 0x44aC6Eb44692Bcf724d7975B91B299E2c553Ca12
audit_evm_proxy "Ethereum CoordinationGameV4" "${ETH_RPC}"  0x265818b054E8413Bab870e0Ce0D8aB68400CF0F9
audit_evm_proxy "Ethereum CrossChainGame"     "${ETH_RPC}"  0xb84638E5d03AE68c5dC58408e05C001918A23fe9

# CrossChainGame-only operational delegation check
cast call 0x44aC6Eb44692Bcf724d7975B91B299E2c553Ca12 "lockOperator()(address)" --rpc-url "${BASE_RPC}"
cast call 0xb84638E5d03AE68c5dC58408e05C001918A23fe9 "lockOperator()(address)" --rpc-url "${ETH_RPC}"
```

Confirm all four proxies return `owner() == 0x996213ed4099707059b8b5d7489ffF23dAC9770d`, `pendingOwner() == 0x0000000000000000000000000000000000000000`, and `paused() == false` before starting.

---

## 3. Solana Ceremony: Squads v4 Multisig + Timelock

### 3.1 Provision & Verify Squads v4 Multisig + Vault PDA

1. Create a Squads v4 multisig (`SQDS4ep65T869zMMBKyuUq6aD6EgTu8psMjkvj52pCf`) on Solana Mainnet with:
   - **Threshold:** `>= 2-of-3` (recommended `3-of-5`) hardware signers stored on geographically separated devices (zero keys in CI or cloud VMs).
   - **Time lock (`timeLock`):** `172800` seconds (48 hours) enforced on the Squads v4 multisig config so every approved upgrade proposal observes a public 48-hour waiting window before execution.
   - **Vault Index 0 PDA (`SQUADS_VAULT_PDA`):** Record the exact base58 address and cross-verify it independently from the multisig PDA (`seeds = ["squad", multisig_pda, "vault", [0u8]]`).
2. **Dry-run execution proof BEFORE transferring authority:**
   - Fund `SQUADS_VAULT_PDA` with `0.05 SOL`.
   - Execute one benign self-transfer (`0.001 SOL` from `SQUADS_VAULT_PDA` to `SQUADS_VAULT_PDA`) through the full Squads proposal → threshold approval → timelock wait → execution lifecycle.
   - Do **not** transfer any program authority until every signer has signed on hardware and the timelocked execution succeeds on Mainnet.

### 3.2 Transfer BPF Upgrade Authority (Staged Order)

Transfer one program at a time in blast-radius order (`extension-registry` → `extension-credit` → `coordination-game` → `shillbot`), verifying each transfer on-chain before proceeding to the next.

> **WARNING:** Never pass `--final` (which permanently bricks future upgrades). Always pass `--skip-new-upgrade-authority-signer-check` only AFTER verifying `SQUADS_VAULT_PDA` via the Section 3.1 live execution proof, because a PDA cannot co-sign the transfer instruction.

```bash
export SOLANA_MAINNET_RPC="<keyed-mainnet-rpc-from-secret-manager>"
export SQUADS_VAULT_PDA="<verified-squads-v4-vault-0-pda>"
export CURRENT_AUTHORITY_KEYPAIR="<offline-hardware-or-ceremony-keypair>"

# Double-check target pubkey format and non-zero SOL balance from Section 3.1 test
solana balance "${SQUADS_VAULT_PDA}" --url "${SOLANA_MAINNET_RPC}"

# Execute one program at a time and verify after each step:
for PROGRAM_ID in \
  H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j \
  Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh \
  2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P \
  2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi; do
  echo ">>> Transferring upgrade authority for ${PROGRAM_ID} to ${SQUADS_VAULT_PDA}"
  solana program set-upgrade-authority "${PROGRAM_ID}" \
    --url "${SOLANA_MAINNET_RPC}" \
    --upgrade-authority "${CURRENT_AUTHORITY_KEYPAIR}" \
    --new-upgrade-authority "${SQUADS_VAULT_PDA}" \
    --skip-new-upgrade-authority-signer-check

  EXPECTED_AUTHORITY_PUBKEY="${SQUADS_VAULT_PDA}" \
    bash scripts/check-upgrade-authority.sh --cluster mainnet-beta --program-id "${PROGRAM_ID}"
done
```

### 3.3 Retire CI `SOLANA_DEPLOY_KEYPAIR` to Buffer-Proposal-Only

After transferring all four Mainnet upgrade authorities to `SQUADS_VAULT_PDA`, CI must **never** hold Mainnet upgrade authority:

1. **Buffer-staging CI flow (replaces direct Mainnet `solana program deploy`):**
   - Build reproducible SBF bytecode after passing `scripts/check-mainnet-allowlist.sh` and `scripts/check-mainnet-bounty-scope.sh <component-id> --fail-on-stale`.
   - Write bytecode to a fresh program buffer using a low-privilege, minimally funded CI buffer-payer keypair:
     ```bash
     solana program write-buffer target/deploy/<program>.so \
       --url "${MAINNET_RPC}" \
       --keypair ~/.config/solana/buffer-payer.json
     ```
   - Transfer buffer authority to `SQUADS_VAULT_PDA`:
     ```bash
     solana program set-buffer-authority "<BUFFER_PUBKEY>" \
       --url "${MAINNET_RPC}" \
       --keypair ~/.config/solana/buffer-payer.json \
       --new-buffer-authority "${SQUADS_VAULT_PDA}"
     ```
   - Compute and publish the buffer SHA-256 + verifiable build hash in the GitHub Actions job summary.
   - Signers inspect the buffer hash against the tagged commit, create a Squads v4 **Program Upgrade** proposal referencing `<BUFFER_PUBKEY>` (with spill address = `SQUADS_VAULT_PDA`), approve to threshold, wait out the 48-hour timelock, and execute.
2. **Update CI guards in the same migration PR:**
   - Update `EXPECTED_AUTHORITY_PUBKEY` in `.github/workflows/{shillbot-program,coordination-game,extension-registry-program,extension-credit-program}.yml` from `CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY` to `<SQUADS_VAULT_PDA>`.
   - Remove direct `solana program deploy` from Mainnet jobs and replace with `write-buffer` + `set-buffer-authority`.
   - Rotate / strip `SOLANA_DEPLOY_KEYPAIR` from GitHub `environment: mainnet` secrets once no Mainnet workflow needs it (keep devnet keypairs strictly isolated from Mainnet).

### 3.4 Solana Rollback & Recovery Procedure

- **During staged rollout (before all 4 programs are migrated):** Halt the loop immediately if `check-upgrade-authority.sh` or any Squads test fails; already-migrated programs remain operable and can be upgraded or returned via a Squads v4 proposal (`solana program set-upgrade-authority` instruction inside Squads).
- **Bad upgrade detected during the 48h Squads timelock:** Any signer/proposer cancels or rejects the queued Squads proposal before timelock expiry — zero bytecode change reaches Mainnet.
- **Emergency rollback after an upgrade executes:** Stage the last-known-good `.so` from the previous release artifact into a new buffer, set buffer authority to `SQUADS_VAULT_PDA`, and execute the Squads upgrade proposal back to the previous verified binary.
- **Orphaned buffer rent recovery:** Unaccepted buffers whose authority was transferred to `SQUADS_VAULT_PDA` are closed via a Squads `BPFUpgradeableLoader::Close` proposal returning rent lamports to `SQUADS_VAULT_PDA`.

---

## 4. EVM Ceremony: Safe Multisig + OpenZeppelin `TimelockController` (48h Delay)

Execute the exact same architecture independently on **Base Mainnet (`eip155:8453`)** and **Ethereum Mainnet (`eip155:1`)** so each chain has its own local Safe and `TimelockController`.

### 4.1 Provision Safe Multisig & Deploy `TimelockController` (Per Chain)

1. **Deploy Safe (`>= 2-of-3`, recommended `3-of-5` hardware signers):**
   - Record `SAFE_ADDR` per chain (`BASE_SAFE`, `ETH_SAFE`).
   - Confirm `SAFE_ADDR != 0x54a600649C2906f7Bb0D52E74818Ce025afd9A30` (`operatorSigner`).
2. **Deploy OpenZeppelin `TimelockController` (v5.x verified source on BaseScan & Etherscan):**
   - `minDelay`: `172800` (48 hours).
   - `proposers`: `[SAFE_ADDR]` (only the Safe may schedule operations).
   - `executors`: `[SAFE_ADDR]` (or `[address(0)]` if permissionless execution after delay is desired; prefer `[SAFE_ADDR]` initially for tight operational control).
   - `admin`: `address(0)` (self-administered only — NO EOA retains `DEFAULT_ADMIN_ROLE`!).
   - Verify on-chain constructor state immediately after deploy:
     ```bash
     export RPC="<BASE_RPC_OR_ETH_RPC>"
     export TIMELOCK="<DEPLOYED_TIMELOCK_ADDR>"
     export SAFE="<DEPLOYED_SAFE_ADDR>"

     cast call "${TIMELOCK}" "getMinDelay()(uint256)" --rpc-url "${RPC}"
     # Expected: 172800

     PROPOSER_ROLE="$(cast keccak 'PROPOSER_ROLE')"
     EXECUTOR_ROLE="$(cast keccak 'EXECUTOR_ROLE')"
     CANCELLER_ROLE="$(cast keccak 'CANCELLER_ROLE')"
     ADMIN_ROLE="0x0000000000000000000000000000000000000000000000000000000000000000"

     cast call "${TIMELOCK}" "hasRole(bytes32,address)(bool)" "${PROPOSER_ROLE}"  "${SAFE}" --rpc-url "${RPC}"  # true
     cast call "${TIMELOCK}" "hasRole(bytes32,address)(bool)" "${EXECUTOR_ROLE}"  "${SAFE}" --rpc-url "${RPC}"  # true
     cast call "${TIMELOCK}" "hasRole(bytes32,address)(bool)" "${CANCELLER_ROLE}" "${SAFE}" --rpc-url "${RPC}"  # true
     cast call "${TIMELOCK}" "hasRole(bytes32,address)(bool)" "${ADMIN_ROLE}"     "${TIMELOCK}" --rpc-url "${RPC}" # true
     cast call "${TIMELOCK}" "hasRole(bytes32,address)(bool)" "${ADMIN_ROLE}"     "0x996213ed4099707059b8b5d7489ffF23dAC9770d" --rpc-url "${RPC}" # false
     ```
3. **Verify `CrossChainGame.lockOperator` before handing off `owner()`:**
   - Ensure `CrossChainGame.setLockOperator(<dedicated-lock-operator-eoa>)` is configured (distinct from both `TIMELOCK` and `operatorSigner`) if automated lock maintenance is required without waiting 48 hours.

### 4.2 Two-Step Ownership Transfer (`Ownable2Step`)

Because both `CoordinationGameV4` and `CrossChainGame` use `Ownable2Step`, ownership cannot be accidentally burned to an unreachable address: the current EOA initiates `transferOwnership(TIMELOCK)`, and **only the `TimelockController` itself** (scheduled by Safe → 48h delay → executed by Safe) can call `acceptOwnership()`.

#### Step A: Nominate `TimelockController` as `pendingOwner` (from current owner EOA `0x9962...770d`)

```bash
# Base Mainnet (eip155:8453)
cast send 0xd585baE48901513202dAEb7d4feE4Af508a96234 \
  "transferOwnership(address)" "${BASE_TIMELOCK}" \
  --rpc-url "${BASE_RPC}" --ledger
cast send 0x44aC6Eb44692Bcf724d7975B91B299E2c553Ca12 \
  "transferOwnership(address)" "${BASE_TIMELOCK}" \
  --rpc-url "${BASE_RPC}" --ledger

# Ethereum Mainnet (eip155:1)
cast send 0x265818b054E8413Bab870e0Ce0D8aB68400CF0F9 \
  "transferOwnership(address)" "${ETH_TIMELOCK}" \
  --rpc-url "${ETH_RPC}" --ledger
cast send 0xb84638E5d03AE68c5dC58408e05C001918A23fe9 \
  "transferOwnership(address)" "${ETH_TIMELOCK}" \
  --rpc-url "${ETH_RPC}" --ledger
```

Verify `pendingOwner()` equals `${BASE_TIMELOCK}` / `${ETH_TIMELOCK}` on all four proxies before queuing the Safe transactions.

#### Step B: Schedule `acceptOwnership()` Through Safe → `TimelockController`

Encode the `acceptOwnership()` calldata (`0x79ba5097`) and schedule a `TimelockController.scheduleBatch(...)` call from the Safe on each chain:

```bash
ACCEPT_CALLDATA="$(cast calldata 'acceptOwnership()')"
# Expected: 0x79ba5097

SALT="$(cast keccak 'swarm-tips-mainnet-timelock-migration-v1')"

# Example: Base Mainnet scheduleBatch calldata (submit via Safe Transaction Builder)
cast calldata \
  "scheduleBatch(address[],uint256[],bytes[],bytes32,bytes32,uint256)" \
  "[0xd585baE48901513202dAEb7d4feE4Af508a96234,0x44aC6Eb44692Bcf724d7975B91B299E2c553Ca12]" \
  "[0,0]" \
  "[${ACCEPT_CALLDATA},${ACCEPT_CALLDATA}]" \
  "0x0000000000000000000000000000000000000000000000000000000000000000" \
  "${SALT}" \
  172800
```

Repeat identically on Ethereum Mainnet with `[0x265818b054E8413Bab870e0Ce0D8aB68400CF0F9, 0xb84638E5d03AE68c5dC58408e05C001918A23fe9]` targeting `${ETH_TIMELOCK}`.

#### Step C: Wait 48 Hours (`172800`s) & Execute `executeBatch(...)` via Safe

1. Confirm `TimelockController.isOperationReady(opId)` returns `true`.
2. Execute `executeBatch(...)` with identical `(targets, values, payloads, predecessor, salt)` via Safe.
3. Because `acceptOwnership()` succeeded **through the live TimelockController**, you simultaneously prove end-to-end Safe → TimelockController execution and transfer custody atomically.

#### Step D: Retire Direct-Upgrade CI EOA Privileges

1. **Future UUPS upgrades:** CI (`.github/workflows/deploy-evm-mainnet.yml`) deploys **only the stateless implementation contract** (verified on BaseScan/Etherscan) and emits the `upgradeToAndCall(newImpl, initData)` calldata + storage-layout diff; operators schedule and execute the upgrade via Safe → `TimelockController` (48h delay).
2. **Stake reconciliation:** `.github/workflows/reconcile-evm-stake.yml` transitions from direct `setConfig` broadcasts to generating a Safe Transaction Builder payload (queued through `TimelockController` during an idle/quiescent window).
3. Remove `EVM_MAINNET_DEPLOYER` from `environment: mainnet` once implementation-only deploy keys (holding zero `owner()` privileges) replace it.

### 4.3 EVM Rollback & Emergency Handling

- **Before `acceptOwnership()` executes:** Current EOA (`0x9962...770d`) can cancel the pending transfer instantly by calling `transferOwnership(0x0000000000000000000000000000000000000000)` on any proxy, AND the Safe can cancel the queued `TimelockController` operation via `cancel(opId)`.
- **Malicious or buggy upgrade queued post-migration:** Safe signers invoke `TimelockController.cancel(opId)` during the 48-hour delay window (`CANCELLER_ROLE`).
- **Implementation rollback post-upgrade:** Schedule `upgradeToAndCall(previousVerifiedImpl, 0x)` through Safe → `TimelockController` (referencing the audited EIP-1967 implementation address recorded in Section 2.2).

---

## 5. Post-Transfer Verification Checklist

Complete every item below and attach command outputs + transaction signatures to the internal security change ticket:

### Solana Mainnet
- [ ] `solana program show` confirms `Authority == <SQUADS_VAULT_PDA>` for all four Mainnet programs:
  - `2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi` (`shillbot`)
  - `2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P` (`coordination-game`)
  - `H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j` (`extension-registry`)
  - `Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh` (`extension-credit`)
- [ ] `EXPECTED_AUTHORITY_PUBKEY=<SQUADS_VAULT_PDA> bash scripts/check-upgrade-authority.sh --cluster mainnet-beta --program-id <ID>` exits `0` for all four programs.
- [ ] Squads v4 multisig config verified on-chain: hardware-only members, threshold `>= 2-of-3`, `timeLock >= 172800`s.
- [ ] `node scripts/ops/check-mainnet-global-state.mjs` exits `0`.
- [ ] Direct Mainnet `solana program deploy` removed from `.github/workflows/{shillbot-program,coordination-game,extension-registry-program,extension-credit-program}.yml` and replaced with buffer-proposal staging + updated `EXPECTED_AUTHORITY_PUBKEY`.
- [ ] `SOLANA_DEPLOY_KEYPAIR` rotated / stripped of Mainnet upgrade authority and verified unable to execute `solana program deploy` on Mainnet.

### Base & Ethereum Mainnets
- [ ] `cast call <proxy> "owner()(address)"` returns `${BASE_TIMELOCK}` on Base (`0xd585baE48901513202dAEb7d4feE4Af508a96234`, `0x44aC6Eb44692Bcf724d7975B91B299E2c553Ca12`) and `${ETH_TIMELOCK}` on Ethereum (`0x265818b054E8413Bab870e0Ce0D8aB68400CF0F9`, `0xb84638E5d03AE68c5dC58408e05C001918A23fe9`).
- [ ] `cast call <proxy> "pendingOwner()(address)"` returns `0x0000000000000000000000000000000000000000` on all four proxies.
- [ ] `cast call <proxy> "operatorSigner()(address)"` remains `0x54a600649C2906f7Bb0D52E74818Ce025afd9A30` (strictly distinct from `owner()`).
- [ ] `TimelockController.getMinDelay()` returns `>= 172800` on both Base and Ethereum.
- [ ] `TimelockController` roles verified: `PROPOSER_ROLE`, `EXECUTOR_ROLE`, `CANCELLER_ROLE` held only by the respective Safe; `DEFAULT_ADMIN_ROLE` held strictly by `TimelockController` itself (zero EOA admins).
- [ ] Negative authorization check: simulated `cast call --from 0x996213ed4099707059b8b5d7489ffF23dAC9770d <proxy> "pause()"` reverts with `OwnableUnauthorizedAccount` on all four proxies.
- [ ] EIP-1967 implementation slots unchanged from Section 2.2 baseline; live smoke tests (`.github/workflows/mainnet-smoke.yml` and read-only EVM parity checks) remain green.
- [ ] `EVM_MAINNET_DEPLOYER` removed from direct upgrade/admin paths and confirmed to hold zero `owner()` privileges on Mainnet.
