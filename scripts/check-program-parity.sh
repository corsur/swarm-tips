#!/usr/bin/env bash
# Regression test for the 2026-05-09 devnet gameplay E2E sweep RCA.
#
# The on-chain coordination-game, shillbot, extension-credit, and
# extension-registry programs must stay in parity between mainnet and devnet.
# Rather than comparing raw ProgramData account `space` (which never shrinks
# across upgrades and produces false positives when newer sBPFv3 binaries are
# ~100 KiB more compact than legacy sBPFv0 binaries), we fetch the 64-byte ELF
# header at ProgramData offset 45 via JSON-RPC `dataSlice` and compare:
#   1. sBPF ISA version (`e_flags`: v0 vs v3) — devnet must never trail mainnet
#      on sBPF version, and a newer sBPF ISA on devnet is ahead (WARN, not FAIL).
#   2. Actual deployed ELF size (`e_shoff + e_shentsize * e_shnum`) within a
#      per-program tolerance when both networks run the same sBPF ISA.
#
# Run locally or in CI: `bash scripts/check-program-parity.sh`.
# Requires: curl + jq + base64 + od (all standard on GitHub Actions runners).

set -euo pipefail

PROGRAMS=(
  "coordination_game:2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P:16384"
  "shillbot:2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi:4096"
  "extension_credit:Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh:4096"
  "extension_registry:H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j:4096"
)

drift_count=0

# Reads little-endian unsigned integers from the 64-byte ELF header at offset 45
# of the ProgramData account and prints "<elf_bytes> <sbpf_version> <space>".
# Fails closed (returns empty output + stderr diagnostic) on RPC error,
# base64 decode failure, or corrupt/non-ELF header bytes.
program_elf_info() {
  local network=$1
  local program=$2
  local rpc
  if [[ $network == "mainnet-beta" ]]; then
    rpc="${SOLANA_RPC_URL_MAINNET:-https://api.mainnet-beta.solana.com}"
  else
    rpc="${SOLANA_RPC_URL_DEVNET:-https://api.devnet.solana.com}"
  fi

  local pd_resp pd
  if ! pd_resp=$(curl -fsS --max-time 20 -X POST -H "Content-Type: application/json" \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"getAccountInfo\",\"params\":[\"$program\",{\"encoding\":\"jsonParsed\"}]}" \
    "$rpc"); then
    echo "FAIL: $program on $network: getAccountInfo RPC request failed" >&2
    echo ""
    return
  fi
  if ! pd=$(printf '%s' "$pd_resp" | jq -er '.result.value.data.parsed.info.programData // empty' 2>/dev/null); then
    echo "FAIL: $program on $network: invalid JSON or missing programData address" >&2
    echo ""
    return
  fi
  if [[ -z $pd ]]; then
    echo ""
    return
  fi

  local acct_json space b64
  if ! acct_json=$(curl -fsS --max-time 20 -X POST -H "Content-Type: application/json" \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"getAccountInfo\",\"params\":[\"$pd\",{\"encoding\":\"base64\",\"dataSlice\":{\"offset\":45,\"length\":64}}]}" \
    "$rpc"); then
    echo "FAIL: $program on $network: ProgramData ($pd) RPC request failed" >&2
    echo ""
    return
  fi
  if ! space=$(printf '%s' "$acct_json" | jq -er '.result.value.space // empty' 2>/dev/null) || \
     ! b64=$(printf '%s' "$acct_json" | jq -er '.result.value.data[0] // empty' 2>/dev/null); then
    echo "FAIL: $program on $network: ProgramData ($pd) missing space or base64 payload" >&2
    echo ""
    return
  fi
  if [[ -z $space || -z $b64 || ! $space =~ ^[0-9]+$ ]]; then
    echo "FAIL: $program on $network: malformed ProgramData space/payload" >&2
    echo ""
    return
  fi

  # Decode 64-byte ELF64 header into decimal byte values (0..63):
  #   0..3:   0x7f 'E' 'L' 'F'
  #   40..47: e_shoff (u64 LE)
  #   48..51: e_flags (u32 LE -> sBPF version)
  #   58..59: e_shentsize (u16 LE)
  #   60..61: e_shnum (u16 LE)
  # Fail closed on base64 decode errors or non-ELF headers (never fall back to
  # raw ProgramData space with sbpf=0, which masked decode failures on both legs).
  local decoded_bytes
  if ! decoded_bytes="$(printf '%s' "$b64" | base64 -d | od -An -tu1 -v | tr -s ' \n' ' ')"; then
    echo "FAIL: $program on $network: base64/ELF header decode failed" >&2
    echo ""
    return
  fi
  local -a bytes
  read -r -a bytes <<<"$decoded_bytes"
  if (( ${#bytes[@]} < 64 )) || (( bytes[0] != 127 || bytes[1] != 69 || bytes[2] != 76 || bytes[3] != 70 )); then
    echo "FAIL: $program on $network: invalid or truncated ELF64 header (got ${#bytes[@]} bytes)" >&2
    echo ""
    return
  fi

  local e_shoff=0 e_flags=0 e_shentsize=0 e_shnum=0 elf_len=0
  for (( i = 7; i >= 0; i-- )); do
    e_shoff=$(( e_shoff * 256 + bytes[40 + i] ))
  done
  for (( i = 3; i >= 0; i-- )); do
    e_flags=$(( e_flags * 256 + bytes[48 + i] ))
  done
  e_shentsize=$(( bytes[58] + bytes[59] * 256 ))
  e_shnum=$(( bytes[60] + bytes[61] * 256 ))
  elf_len=$(( e_shoff + e_shentsize * e_shnum ))
  if (( elf_len <= 0 || elf_len > space )); then
    echo "FAIL: $program on $network: implausible ELF length $elf_len (space=$space)" >&2
    echo ""
    return
  fi
  echo "$elf_len $e_flags $space"
}

for entry in "${PROGRAMS[@]}"; do
  IFS=: read -r name pubkey behind_tolerance <<<"$entry"
  m_info=$(program_elf_info "mainnet-beta" "$pubkey")
  d_info=$(program_elf_info "devnet" "$pubkey")
  if [[ -z $m_info || -z $d_info ]]; then
    echo "FAIL: $name programdata missing or unreadable on one network"
    drift_count=$((drift_count + 1))
    continue
  fi
  read -r m_size m_sbpf m_space <<<"$m_info"
  read -r d_size d_sbpf d_space <<<"$d_info"

  if (( d_sbpf < m_sbpf )); then
    echo "FAIL: $name devnet sBPF version is BEHIND mainnet (devnet=v$d_sbpf < mainnet=v$m_sbpf)"
    drift_count=$((drift_count + 1))
  elif (( d_sbpf > m_sbpf )); then
    echo "WARN: $name devnet is AHEAD of mainnet on sBPF ISA (devnet=v$d_sbpf elf=$d_size vs mainnet=v$m_sbpf elf=$m_size) — expected during testnet-first sBPF upgrade."
  elif (( d_size + behind_tolerance < m_size )); then
    echo "FAIL: $name devnet ELF is BEHIND mainnet (devnet=$d_size < mainnet=$m_size, diff=$((m_size - d_size)), tolerance=$behind_tolerance, sbpf=v$d_sbpf)"
    echo "  Likely cause: a deploy-devnet CI run failed (often on anchor's"
    echo "  IDL upgrade with 0xbc4 / AccountNotInitialized when the on-chain"
    echo "  IDL is wedged). Bypass the IDL step by using \`solana program"
    echo "  deploy\` directly in CI; do IDL init/upgrade fail-soft afterwards."
    drift_count=$((drift_count + 1))
  elif (( d_size > m_size + 256 )); then
    echo "WARN: $name devnet ELF is AHEAD of mainnet by $((d_size - m_size)) bytes" \
         "(devnet=$d_size, mainnet=$m_size, sbpf=v$d_sbpf) — expected during testnet-first dev; mainnet gated."
  else
    echo "OK: $name ELF sizes within tolerance (mainnet=$m_size, devnet=$d_size, sbpf=v$d_sbpf)"
  fi
done

if (( drift_count > 0 )); then
  echo
  echo "FAIL: $drift_count program(s) drifted between mainnet and devnet."
  exit 1
fi

echo
echo "PASS: all programs within ELF parity across networks."
