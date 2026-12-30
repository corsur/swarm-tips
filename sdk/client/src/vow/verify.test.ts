/**
 * VOW v1 reference verifier — pure-step unit tests.
 *
 * Covers the parts of the protocol that don't touch RPC: step 1
 * (schema check, including the well-formed-per-type table) and step 6
 * (domain bound). Steps 2–5 + 7 are exercised by `verifyV1OnChain` and
 * are unit-tested here against a mocked Connection.
 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import bs58 from "bs58";
import { sha256 } from "js-sha256";
import { describe, expect, it, vi } from "vitest";
import {
  SHILLBOT_EVENT_DISCRIMINATORS,
  SHILLBOT_INSTRUCTION_DISCRIMINATORS,
  SOLANA_CAIP2_BY_NETWORK,
  SOLANA_PRECOMPILE_PROGRAM_IDS,
  anchorDiscriminator,
  anchorInstructionDiscriminator,
  asV1,
  checkSchema,
  checkSchemaV2,
  computeAttestationCertDigest,
  deriveShillbotGlobalStatePda,
  deriveShillbotTaskPda,
  encodeAttestationCert,
  formatVowVerdictHuman,
  parseProgramLogEvents,
  shillbotProtocol,
  verifyV1,
  verifyV1OnChain,
  verifyV1Schema,
  verifyV2,
  verifyV2Offline,
  verifyVow,
} from "./index.js";
import type {
  AasV1Attestation,
  ProtocolHandler,
  VowRpcConnection,
  VowV2Attestation,
} from "./index.js";
import { parseVowVerifyArgs } from "../cli/vow-verify.js";
import {
  createSolanaJsonRpcClient,
  decodeWireSolanaTransaction,
  serializeUnsignedSolanaTransactionBytes,
} from "../solana/primitives.js";
import { Connection, PublicKey } from "@solana/web3.js";

/** A minimal valid v1 attestation. Uses real-shaped pubkeys / hashes. */
function fixtureAttestation(
  overrides: Partial<AasV1Attestation> = {}
): AasV1Attestation {
  return {
    version: "vow/v1",
    network: "mainnet",
    program_id: "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
    account: "11111111111111111111111111111112",
    account_kind: "Task",
    task_id: "42",
    client: "11111111111111111111111111111113",
    agent: "11111111111111111111111111111114",
    state: "verified",
    platform: 0,
    composite_score: "850000",
    score_max: "1000000",
    verified_at: "2026-05-02T12:00:00Z",
    verification_hash: "a".repeat(64),
    content_hash: "b".repeat(64),
    content_id_hash: "c".repeat(64),
    oracle_feed: "11111111111111111111111111111115",
    ...overrides,
  };
}

describe("schema check (step 1)", () => {
  it("accepts a well-formed attestation", () => {
    expect(checkSchema(fixtureAttestation())).toBeNull();
  });

  it("rejects wrong version", () => {
    const a = fixtureAttestation({ version: "vow/v0" as "vow/v1" });
    expect(checkSchema(a)).toBe("schema_invalid:version");
  });

  it("rejects non-base58 pubkeys", () => {
    expect(
      checkSchema(fixtureAttestation({ program_id: "not-base58!!" }))
    ).toBe("schema_invalid:program_id");
  });

  it("rejects oracle_feed that is neither pubkey nor null", () => {
    expect(checkSchema(fixtureAttestation({ oracle_feed: "" }))).toBe(
      "schema_invalid:oracle_feed"
    );
  });

  it("accepts oracle_feed === null", () => {
    expect(checkSchema(fixtureAttestation({ oracle_feed: null }))).toBeNull();
  });

  it("rejects unknown network value", () => {
    const a = fixtureAttestation({ network: "testnet" as "mainnet" });
    expect(checkSchema(a)).toBe("schema_invalid:network");
  });

  it("rejects platform outside u8 range", () => {
    expect(checkSchema(fixtureAttestation({ platform: 256 }))).toBe(
      "schema_invalid:platform"
    );
    expect(checkSchema(fixtureAttestation({ platform: -1 }))).toBe(
      "schema_invalid:platform"
    );
  });

  it("rejects task_id with leading zero", () => {
    expect(checkSchema(fixtureAttestation({ task_id: "042" }))).toBe(
      "schema_invalid:task_id"
    );
  });

  it("accepts the literal '0' for task_id", () => {
    expect(checkSchema(fixtureAttestation({ task_id: "0" }))).toBeNull();
  });

  it("rejects task_id that overflows u64", () => {
    // u64 max + 1
    expect(
      checkSchema(fixtureAttestation({ task_id: "18446744073709551616" }))
    ).toBe("schema_invalid:task_id");
  });

  it("rejects uppercase hex-32", () => {
    expect(
      checkSchema(fixtureAttestation({ verification_hash: "A".repeat(64) }))
    ).toBe("schema_invalid:verification_hash");
  });

  it("rejects 0x-prefixed hex", () => {
    expect(
      checkSchema(
        fixtureAttestation({ verification_hash: "0x" + "a".repeat(62) })
      )
    ).toBe("schema_invalid:verification_hash");
  });

  it("rejects RFC 3339 with fractional seconds (per spec §3 row)", () => {
    expect(
      checkSchema(
        fixtureAttestation({ verified_at: "2026-05-02T12:00:00.123Z" })
      )
    ).toBe("schema_invalid:verified_at");
  });

  it("accepts both Z and +00:00 RFC 3339 forms", () => {
    expect(
      checkSchema(
        fixtureAttestation({ verified_at: "2026-05-02T12:00:00+00:00" })
      )
    ).toBeNull();
  });
});

describe("verifyV1Schema (steps 1+6)", () => {
  it("rejects composite_score > score_max as score_above_max", () => {
    const a = fixtureAttestation({
      composite_score: "1000001",
      score_max: "1000000",
    });
    expect(verifyV1Schema(a)).toBe("score_above_max");
  });

  it("accepts composite_score == score_max", () => {
    const a = fixtureAttestation({
      composite_score: "1000000",
      score_max: "1000000",
    });
    expect(verifyV1Schema(a)).toBeNull();
  });
});

describe("anchorDiscriminator", () => {
  it("computes the canonical 'Task' discriminator", () => {
    // sha256("account:Task")[0..8] — verified against the on-chain
    // shillbot::state::Task::DISCRIMINATOR. If this regression-guard
    // ever fires, either Anchor changed its discriminator scheme
    // (extremely unlikely) or the test's expected bytes are wrong.
    const disc = anchorDiscriminator("Task");
    // The literal canonical bytes: sha256("account:Task")[0..8]. A real
    // regression guard — recomputing-twice only proved determinism.
    expect(Array.from(disc)).toEqual([79, 34, 229, 55, 88, 90, 55, 84]);
  });
});

describe("verifyV1OnChain (steps 2-5+7) with mocked RPC", () => {
  /** Minimal Connection mock returning whatever the test sets up. */
  function mockRpc(
    account: { owner: string; data: Uint8Array } | null
  ): Connection {
    // Only `getAccountInfo` is exercised by verifyV1OnChain; cast through
    // unknown to satisfy the Connection type.
    const fake = {
      rpcEndpoint: "mock://test",
      async getGenesisHash() {
        return "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
      },
      async getAccountInfo(_pubkey: PublicKey) {
        if (account === null) return null;
        return {
          owner: new PublicKey(account.owner),
          data: Buffer.from(account.data),
          lamports: 1,
          executable: false,
          rentEpoch: 0,
        };
      },
    } as unknown as Connection;
    return fake;
  }

  it("returns account_closed when RPC reports account does not exist", async () => {
    const verdict = await verifyV1OnChain(
      asV1(fixtureAttestation()),
      shillbotProtocol,
      mockRpc(null)
    );
    expect(verdict).toBe("account_closed");
  });

  it("returns owner_mismatch when account exists but owner is different", async () => {
    // Build an account with the correct discriminator but the wrong owner.
    const disc = anchorDiscriminator("Task");
    const data = new Uint8Array([...disc, ...new Uint8Array(307)]);
    const verdict = await verifyV1OnChain(
      asV1(fixtureAttestation()),
      shillbotProtocol,
      mockRpc({
        owner: "11111111111111111111111111111111",
        data,
      })
    );
    expect(verdict).toBe("owner_mismatch");
  });

  it("returns discriminator_mismatch when first 8 bytes are wrong", async () => {
    // Owner matches, discriminator zero'd → mismatch with sha256("account:Task")[0..8].
    const data = new Uint8Array(315);
    const verdict = await verifyV1OnChain(
      asV1(fixtureAttestation()),
      shillbotProtocol,
      mockRpc({
        owner: "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
        data,
      })
    );
    expect(verdict).toBe("discriminator_mismatch");
  });
});

// ----------------------------------------------------------------------
// Happy path + step-5 negatives + step-7 negative
//
// Builds 315 bytes of synthetic on-chain Task account data that matches
// the wire-format attestation, then mutates one field at a time to
// confirm each `field_mismatch:<field>` reason is reachable. Without
// this, a regression in the decoder offsets or any step-5 comparison
// would slip through silently — only the negative steps 2-4 are
// exercised above.
// ----------------------------------------------------------------------

const HAPPY_TASK_ID_LE_U64 = 42n;
const HAPPY_VERIFIED_AT_SECS = 1_746_201_600; // 2025-05-02T12:00:00Z roughly
const HAPPY_VERIFIED_AT_ISO = new Date(HAPPY_VERIFIED_AT_SECS * 1000)
  .toISOString()
  .replace(/\.\d+Z$/, "Z");
const HAPPY_COMPOSITE_SCORE = 850_000n;
const HAPPY_VERIFY_HASH = "a".repeat(64);
const HAPPY_CONTENT_HASH = "b".repeat(64);
const HAPPY_CONTENT_ID_HASH = "c".repeat(64);

const SHILLBOT_PROGRAM_ID = "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi";
const HAPPY_ACCOUNT = "11111111111111111111111111111112";
const HAPPY_CLIENT = "11111111111111111111111111111113";
const HAPPY_AGENT = "11111111111111111111111111111114";

/** Hex string → Uint8Array (32 bytes). */
function hexToBytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

/** Construct a 315-byte Task account whose decoded fields match the
 *  values used in `happyAttestation()`. Discriminator + 307-byte body.
 *  Layout per `decoders/shillbot.ts:14-42`. */
function buildHappyAccountBytes(): Uint8Array {
  const disc = anchorDiscriminator("Task");
  const body = new Uint8Array(307);
  const view = new DataView(body.buffer, body.byteOffset, body.byteLength);

  view.setBigUint64(0, HAPPY_TASK_ID_LE_U64, true);
  body.set(new PublicKey(HAPPY_CLIENT).toBytes(), 8);
  body.set(new PublicKey(HAPPY_AGENT).toBytes(), 40);
  body[72] = 3; // state = Verified
  body[73] = 0; // platform = YouTube
  // bytes 74-82: escrow_lamports (zero)
  body.set(hexToBytes(HAPPY_CONTENT_HASH), 82);
  body.set(hexToBytes(HAPPY_CONTENT_ID_HASH), 114);
  // bytes 146-162: task_nonce (zero)
  view.setBigUint64(162, HAPPY_COMPOSITE_SCORE, true);
  // bytes 170-226: payment_amount, fee_amount, deadline, submit_margin,
  // claim_buffer, created_at, submitted_at (all zero)
  view.setBigInt64(226, BigInt(HAPPY_VERIFIED_AT_SECS), true);
  // bytes 234-254: challenge_deadline + three u32 overrides (zero)
  body.set(hexToBytes(HAPPY_VERIFY_HASH), 254);
  // bytes 286-306: _reserved (zero)
  body[306] = 254; // bump

  const out = new Uint8Array(8 + body.length);
  out.set(disc, 0);
  out.set(body, 8);
  return out;
}

function happyAttestation(
  overrides: Partial<AasV1Attestation> = {}
): AasV1Attestation {
  return {
    version: "vow/v1",
    network: "mainnet",
    program_id: SHILLBOT_PROGRAM_ID,
    account: HAPPY_ACCOUNT,
    account_kind: "Task",
    task_id: HAPPY_TASK_ID_LE_U64.toString(),
    client: HAPPY_CLIENT,
    agent: HAPPY_AGENT,
    state: "verified",
    platform: 0,
    composite_score: HAPPY_COMPOSITE_SCORE.toString(),
    score_max: "1000000",
    verified_at: HAPPY_VERIFIED_AT_ISO,
    verification_hash: HAPPY_VERIFY_HASH,
    content_hash: HAPPY_CONTENT_HASH,
    content_id_hash: HAPPY_CONTENT_ID_HASH,
    oracle_feed: "11111111111111111111111111111115",
    ...overrides,
  };
}

function buildHappyGlobalStateBytes(opts?: {
  authority?: string;
  treasury?: string;
  oracleAuthority?: string;
  switchboardFeed?: string;
}): Uint8Array {
  const disc = anchorDiscriminator("GlobalState");
  const body = new Uint8Array(186);
  body.set(new PublicKey(opts?.authority ?? "11111111111111111111111111111116").toBytes(), 8);
  body.set(new PublicKey(opts?.treasury ?? "11111111111111111111111111111117").toBytes(), 40);
  body.set(
    new PublicKey(opts?.oracleAuthority ?? "11111111111111111111111111111118").toBytes(),
    119,
  );
  body.set(
    new PublicKey(opts?.switchboardFeed ?? "11111111111111111111111111111115").toBytes(),
    154,
  );
  const full = new Uint8Array(disc.length + body.length);
  full.set(disc, 0);
  full.set(body, disc.length);
  return full;
}

function happyMockRpc(): Connection {
  const data = buildHappyAccountBytes();
  const gsPda = deriveShillbotGlobalStatePda(SHILLBOT_PROGRAM_ID);
  const gsData = buildHappyGlobalStateBytes();
  return {
    rpcEndpoint: "mock://test",
    async getGenesisHash() {
      return "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
    },
    async getAccountInfo(pubkey: PublicKey) {
      const addr = pubkey.toBase58();
      return {
        owner: new PublicKey(SHILLBOT_PROGRAM_ID),
        data: Buffer.from(addr === gsPda ? gsData : data),
        lamports: 1,
        executable: false,
        rentEpoch: 0,
      };
    },
  } as unknown as Connection;
}

describe("verifyV1 happy path + step-5 / step-7 negatives", () => {
  it("returns valid:true when wire and on-chain agree", async () => {
    const verdict = await verifyV1(
      happyAttestation(),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(true);
    if (verdict.valid) {
      expect(verdict.attestation.composite_score).toBe(
        HAPPY_COMPOSITE_SCORE.toString()
      );
    }
  });

  it("returns field_mismatch:task_id when wire claims a different task_id", async () => {
    const verdict = await verifyV1(
      happyAttestation({ task_id: "43" }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:task_id");
    }
  });

  it("returns field_mismatch:client when wire claims a different client pubkey", async () => {
    const verdict = await verifyV1(
      happyAttestation({ client: "11111111111111111111111111111119" }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:client");
    }
  });

  it("returns field_mismatch:agent when wire claims a different agent pubkey", async () => {
    const verdict = await verifyV1(
      happyAttestation({ agent: "11111111111111111111111111111119" }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:agent");
    }
  });

  it("returns field_mismatch:composite_score when wire score differs", async () => {
    const verdict = await verifyV1(
      happyAttestation({ composite_score: "850001" }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:composite_score");
    }
  });

  it("returns field_mismatch:verification_hash when wire hash differs", async () => {
    const verdict = await verifyV1(
      happyAttestation({ verification_hash: "d".repeat(64) }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:verification_hash");
    }
  });

  it("returns field_mismatch:content_hash when wire hash differs", async () => {
    const verdict = await verifyV1(
      happyAttestation({ content_hash: "d".repeat(64) }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:content_hash");
    }
  });

  it("returns field_mismatch:content_id_hash when wire hash differs", async () => {
    const verdict = await verifyV1(
      happyAttestation({ content_id_hash: "d".repeat(64) }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:content_id_hash");
    }
  });

  it("returns field_mismatch:platform when wire platform differs", async () => {
    const verdict = await verifyV1(
      happyAttestation({ platform: 1 }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:platform");
    }
  });

  it("returns field_mismatch:score_max when wire score_max differs from protocol constant", async () => {
    const verdict = await verifyV1(
      happyAttestation({ score_max: "850000" }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:score_max");
    }
  });

  it("rejects impossible calendar dates like Feb 31 in verified_at", () => {
    expect(
      checkSchema(
        fixtureAttestation({ verified_at: "2026-02-31T12:00:00Z" })
      )
    ).toBe("schema_invalid:verified_at");
  });

  it("returns field_mismatch:verified_at when wire timestamp drifts > 1 second", async () => {
    // Wire claims 5 seconds AFTER the on-chain value; tolerance is ±1.
    const drifted = new Date((HAPPY_VERIFIED_AT_SECS + 5) * 1000)
      .toISOString()
      .replace(/\.\d+Z$/, "Z");
    const verdict = await verifyV1(
      happyAttestation({ verified_at: drifted }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:verified_at");
    }
  });

  it("accepts ±1 second drift on verified_at (defensive cover per spec §4 step 5)", async () => {
    const drifted = new Date((HAPPY_VERIFIED_AT_SECS + 1) * 1000)
      .toISOString()
      .replace(/\.\d+Z$/, "Z");
    const verdict = await verifyV1(
      happyAttestation({ verified_at: drifted }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(true);
  });

  it("returns field_mismatch:state when wire state name disagrees with on-chain discriminant", async () => {
    // On-chain state byte is 3 (Verified). Wire claims "approved" — both
    // pass schema but step-5 state comparison fails after resolveState
    // maps the on-chain 3 → "verified" ≠ "approved".
    const verdict = await verifyV1(
      happyAttestation({ state: "approved" }),
      shillbotProtocol,
      happyMockRpc()
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("field_mismatch:state");
    }
  });

  it("returns state_invalid when wire+chain agree on a state that's not in protocol's validStates", async () => {
    // Build an account body where state byte is 7 (Approved). Wire also
    // claims "approved", so step 5 passes. But Shillbot's validStates
    // is ["verified"] only → step 7 rejects.
    const data = buildHappyAccountBytes();
    data[8 + 72] = 7; // overwrite the state byte in the body (post-discriminator offset 72)
    const gsPda = deriveShillbotGlobalStatePda(SHILLBOT_PROGRAM_ID);
    const gsData = buildHappyGlobalStateBytes();
    const rpc = {
      rpcEndpoint: "mock://test",
      async getGenesisHash() {
        return "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
      },
      async getAccountInfo(pubkey: PublicKey) {
        return {
          owner: new PublicKey(SHILLBOT_PROGRAM_ID),
          data: Buffer.from(pubkey.toBase58() === gsPda ? gsData : data),
          lamports: 1,
          executable: false,
          rentEpoch: 0,
        };
      },
    } as unknown as Connection;

    const verdict = await verifyV1(
      happyAttestation({ state: "approved" }),
      shillbotProtocol,
      rpc
    );
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("state_invalid");
    }
  });

  it("custom protocol with multi-state validStates accepts what Shillbot would reject", async () => {
    // Demonstrates the validStates extension point isn't Shillbot-locked.
    // A custom handler that returns ["verified", "approved"] accepts the
    // approved-state attestation that Shillbot's handler rejects above.
    const data = buildHappyAccountBytes();
    data[8 + 72] = 7; // approved on-chain
    const gsPda = deriveShillbotGlobalStatePda(SHILLBOT_PROGRAM_ID);
    const gsData = buildHappyGlobalStateBytes();
    const rpc = {
      rpcEndpoint: "mock://test",
      async getGenesisHash() {
        return "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
      },
      async getAccountInfo(pubkey: PublicKey) {
        return {
          owner: new PublicKey(SHILLBOT_PROGRAM_ID),
          data: Buffer.from(pubkey.toBase58() === gsPda ? gsData : data),
          lamports: 1,
          executable: false,
          rentEpoch: 0,
        };
      },
    } as unknown as Connection;

    const liberalProtocol: ProtocolHandler = {
      decode: shillbotProtocol.decode,
      resolveState: shillbotProtocol.resolveState,
      validStates: () => ["verified", "approved"],
    };

    const verdict = await verifyV1(
      happyAttestation({ state: "approved" }),
      liberalProtocol,
      rpc
    );
    expect(verdict.valid).toBe(true);
  });
});

describe("schema check — optional fields", () => {
  it("rejects verifier_instructions of wrong type (number instead of string)", () => {
    const a = {
      ...happyAttestation(),
      verifier_instructions: 42 as unknown as string,
    };
    expect(checkSchema(a)).toBe("schema_invalid:verifier_instructions");
  });

  it("accepts a string verifier_instructions", () => {
    const a = {
      ...happyAttestation(),
      verifier_instructions: "re-read on-chain",
    };
    expect(checkSchema(a)).toBeNull();
  });
});

describe("P2-26 network pinning and cluster genesis hash verification", () => {
  const MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
  const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";

  function makeRpcWithGenesis(genesisHash: string) {
    let accountLookups = 0;
    const gsPda = deriveShillbotGlobalStatePda(SHILLBOT_PROGRAM_ID);
    const gsData = buildHappyGlobalStateBytes();
    const rpc = {
      rpcEndpoint: `mock://${genesisHash.slice(0, 8)}`,
      async getGenesisHash() {
        return genesisHash;
      },
      async getAccountInfo(pubkey: PublicKey) {
        accountLookups += 1;
        const addr = pubkey.toBase58();
        return {
          owner: new PublicKey(SHILLBOT_PROGRAM_ID),
          data: Buffer.from(addr === gsPda ? gsData : buildHappyAccountBytes()),
          lamports: 1,
          executable: false,
          rentEpoch: 0,
        };
      },
    } as unknown as Connection;
    return { rpc, getLookups: () => accountLookups };
  }

  it("rejects a devnet attestation under default mainnet pin without querying the RPC", async () => {
    const devnetAtt = happyAttestation({ network: "devnet" });
    const { rpc, getLookups } = makeRpcWithGenesis(DEVNET_GENESIS);

    // Default verifyVow pins mainnet — never auto-switches to devnet!
    const verdict = await verifyVow(devnetAtt as unknown as Record<string, unknown>, {
      connection: rpc,
    });
    expect(verdict.valid).toBe(false);
    if (!verdict.valid) {
      expect(verdict.failure_reason).toBe("network_mismatch");
    }
    expect(getLookups()).toBe(0);

    // Even verifyVow without a custom connection refuses before touching network RPC
    const verdictDefaultConn = await verifyVow(devnetAtt as unknown as Record<string, unknown>);
    expect(verdictDefaultConn.valid).toBe(false);
    if (!verdictDefaultConn.valid) {
      expect(verdictDefaultConn.failure_reason).toBe("network_mismatch");
    }
    expect(verdictDefaultConn.rpc_endpoint).toContain("mainnet");
  });

  it("accepts a devnet attestation ONLY when caller opts into network: 'devnet' on a devnet cluster", async () => {
    const devnetAtt = happyAttestation({ network: "devnet" });
    const { rpc: devnetRpc } = makeRpcWithGenesis(DEVNET_GENESIS);
    const { rpc: mainnetRpc } = makeRpcWithGenesis(MAINNET_GENESIS);

    const ok = await verifyVow(devnetAtt as unknown as Record<string, unknown>, {
      network: "devnet",
      connection: devnetRpc,
    });
    expect(ok.valid).toBe(true);

    // Devnet attestation + network: "devnet" pointed at a mainnet RPC -> genesis hash mismatch!
    const badCluster = await verifyVow(devnetAtt as unknown as Record<string, unknown>, {
      network: "devnet",
      connection: mainnetRpc,
    });
    expect(badCluster.valid).toBe(false);
    if (!badCluster.valid) {
      expect(badCluster.failure_reason).toBe("network_mismatch");
    }
  });

  it("rejects a mainnet attestation verified against a devnet RPC via getGenesisHash", async () => {
    const mainnetAtt = happyAttestation({ network: "mainnet" });
    const { rpc: devnetRpc, getLookups } = makeRpcWithGenesis(DEVNET_GENESIS);
    const { rpc: mainnetRpc } = makeRpcWithGenesis(MAINNET_GENESIS);

    const spoofed = await verifyV1(mainnetAtt, shillbotProtocol, devnetRpc);
    expect(spoofed.valid).toBe(false);
    if (!spoofed.valid) {
      expect(spoofed.failure_reason).toBe("network_mismatch");
    }
    expect(getLookups()).toBe(0);

    const legit = await verifyV1(mainnetAtt, shillbotProtocol, mainnetRpc);
    expect(legit.valid).toBe(true);
  });
});

// ----------------------------------------------------------------------
// VOW v2 — Hybrid Two-Tier Verification Suite
// ----------------------------------------------------------------------

const LEAN_POLICY_V1_ID =
  "d52a2aa68bdbc5f34d3acb0bc4dcdfd4936ea8ab930e6d0cd37174df19db1eab";
const LEAN_POLICY_V8_ID =
  "8758cb2d03124b3254c52fe8c1bcb9e87c321d175d86c99653853ad2e83ee32c";
const V2_MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
const V2_RECENT_BLOCKHASH = bs58.encode(new Uint8Array(32).fill(7));

function makeSig(seed: number): string {
  return bs58.encode(new Uint8Array(64).fill(seed));
}

function makePubkey(seed: number): string {
  return bs58.encode(new Uint8Array(32).fill(seed));
}

function encodeVerifyIxData(
  kind: "verify_task_attested" | "verify_task",
  score: bigint,
  verificationHashHex: string,
): Uint8Array {
  const disc = SHILLBOT_INSTRUCTION_DISCRIMINATORS[kind];
  const out = new Uint8Array(48);
  out.set(disc, 0);
  new DataView(out.buffer).setBigUint64(8, score, true);
  out.set(hexToBytes(verificationHashHex), 16);
  return out;
}

function encodeResolveChallengeIxData(challengerWon: boolean): Uint8Array {
  const out = new Uint8Array(9);
  out.set(SHILLBOT_INSTRUCTION_DISCRIMINATORS.resolve_challenge, 0);
  out[8] = challengerWon ? 1 : 0;
  return out;
}

function encodeCreateTaskIxData(args: {
  nonce: bigint;
  escrow_lamports?: bigint;
  content_hash: string;
  deadline?: bigint;
  submit_margin?: bigint;
  claim_buffer?: bigint;
  platform: number;
  verification_kind?: number;
}): Uint8Array {
  const out = new Uint8Array(95);
  out.set(SHILLBOT_INSTRUCTION_DISCRIMINATORS.create_task, 0);
  const view = new DataView(out.buffer);
  view.setBigUint64(8, args.nonce, true);
  view.setBigUint64(16, args.escrow_lamports ?? 10_000_000n, true);
  out.set(hexToBytes(args.content_hash), 24);
  view.setBigInt64(56, args.deadline ?? BigInt(V2_VERIFIED_AT_SECS + 86_400), true);
  view.setBigInt64(64, args.submit_margin ?? 600n, true);
  view.setBigInt64(72, args.claim_buffer ?? 1_200n, true);
  out[80] = args.platform;
  // overrides [81..93] = 0, requires_approval [93] = 0
  out[94] = args.verification_kind ?? (args.platform === 10 || args.platform === 11 ? 1 : 0);
  return out;
}

function encodeSubmitWorkIxData(
  kind: "submit_work" | "submit_work_session" = "submit_work",
  contentId = "gs://shillbot-artifacts/demo-proof.ndjson.zst",
): Uint8Array {
  const body = new TextEncoder().encode(contentId);
  const out = new Uint8Array(12 + body.length);
  out.set(SHILLBOT_INSTRUCTION_DISCRIMINATORS[kind], 0);
  new DataView(out.buffer).setUint32(8, body.length, true);
  out.set(body, 12);
  return out;
}

function encodeTaskCreatedEventLog(args: {
  task_id: bigint;
  client: string;
  escrow_lamports?: bigint;
  deadline?: bigint;
  platform: number;
}): string {
  const buf = new Uint8Array(81);
  buf.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskCreated, 0);
  const view = new DataView(buf.buffer);
  view.setBigUint64(8, args.task_id, true);
  buf.set(bs58.decode(args.client), 16);
  view.setBigUint64(48, args.escrow_lamports ?? 10_000_000n, true);
  view.setBigInt64(56, args.deadline ?? BigInt(V2_VERIFIED_AT_SECS + 86_400), true);
  // task_nonce [64..80] = 0
  buf[80] = args.platform;
  return `Program data: ${Buffer.from(buf).toString("base64")}`;
}

function encodeTaskVerifiedEventLog(args: {
  task_id: bigint;
  composite_score: bigint;
  payment_amount: bigint;
  fee_amount: bigint;
  verification_hash: string;
}): string {
  const buf = new Uint8Array(72);
  buf.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskVerified, 0);
  const view = new DataView(buf.buffer);
  view.setBigUint64(8, args.task_id, true);
  view.setBigUint64(16, args.composite_score, true);
  view.setBigUint64(24, args.payment_amount, true);
  view.setBigUint64(32, args.fee_amount, true);
  buf.set(hexToBytes(args.verification_hash), 40);
  return `Program data: ${Buffer.from(buf).toString("base64")}`;
}

function encodeWorkSubmittedEventLog(args: {
  task_id: bigint;
  agent: string;
  content_id_hash: string;
}): string {
  const buf = new Uint8Array(80);
  buf.set(SHILLBOT_EVENT_DISCRIMINATORS.WorkSubmitted, 0);
  new DataView(buf.buffer).setBigUint64(8, args.task_id, true);
  buf.set(bs58.decode(args.agent), 16);
  buf.set(hexToBytes(args.content_id_hash), 48);
  return `Program data: ${Buffer.from(buf).toString("base64")}`;
}

function encodeTaskFinalizedEventLog(args: {
  task_id: bigint;
  agent: string;
  payment_amount: bigint;
  fee_amount: bigint;
}): string {
  const buf = new Uint8Array(64);
  buf.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskFinalized, 0);
  const view = new DataView(buf.buffer);
  view.setBigUint64(8, args.task_id, true);
  buf.set(bs58.decode(args.agent), 16);
  view.setBigUint64(48, args.payment_amount, true);
  view.setBigUint64(56, args.fee_amount, true);
  return `Program data: ${Buffer.from(buf).toString("base64")}`;
}

function encodeChallengeResolvedEventLog(args: {
  task_id: bigint;
  challenger_won: boolean;
  bond_slashed: bigint;
}): string {
  const buf = new Uint8Array(25);
  buf.set(SHILLBOT_EVENT_DISCRIMINATORS.ChallengeResolved, 0);
  const view = new DataView(buf.buffer);
  view.setBigUint64(8, args.task_id, true);
  buf[16] = args.challenger_won ? 1 : 0;
  view.setBigUint64(17, args.bond_slashed, true);
  return `Program data: ${Buffer.from(buf).toString("base64")}`;
}

function encodeChallengeDefaultResolvedEventLog(args: {
  task_id: bigint;
  payment_amount: bigint;
  fee_amount: bigint;
  bond_returned: bigint;
}): string {
  const buf = new Uint8Array(40);
  buf.set(SHILLBOT_EVENT_DISCRIMINATORS.ChallengeDefaultResolved, 0);
  const view = new DataView(buf.buffer);
  view.setBigUint64(8, args.task_id, true);
  view.setBigUint64(16, args.payment_amount, true);
  view.setBigUint64(24, args.fee_amount, true);
  view.setBigUint64(32, args.bond_returned, true);
  return `Program data: ${Buffer.from(buf).toString("base64")}`;
}

function encodeProgramFrame(programId: string, dataLogs: string[]): string[] {
  return [
    `Program ${programId} invoke [1]`,
    ...dataLogs,
    `Program ${programId} success`,
  ];
}

function buildV2TaskAccountBytes(a: VowV2Attestation): Uint8Array {
  const disc = anchorDiscriminator("Task");
  const body = new Uint8Array(339);
  const view = new DataView(body.buffer, body.byteOffset, body.byteLength);
  view.setBigUint64(0, BigInt(a.task_id), true);
  body.set(bs58.decode(a.client), 8);
  body.set(bs58.decode(a.agent), 40);
  body[72] = 3; // Verified
  body[73] = a.platform;
  body.set(hexToBytes(a.content_hash!), 82);
  body.set(hexToBytes(a.content_id_hash!), 114);
  view.setBigUint64(162, BigInt(a.composite_score), true);
  view.setBigUint64(170, BigInt(a.settlement.payment_amount ?? "9500000"), true);
  view.setBigUint64(178, BigInt(a.settlement.fee_amount ?? "500000"), true);
  view.setBigInt64(226, BigInt(Math.floor(Date.parse(a.verified_at) / 1000)), true);
  body.set(hexToBytes(a.verification_hash), 254);
  body[287] = a.verification_kind;
  body[306] = 254;
  const out = new Uint8Array(8 + body.length);
  out.set(disc, 0);
  out.set(body, 8);
  return out;
}

const V2_CLIENT = makePubkey(0x21);
const V2_AGENT = makePubkey(0x22);
const V2_PAYOUT_TO = makePubkey(0x23);
const V2_ATTESTER = makePubkey(0x24);
const V2_TREASURY = makePubkey(0x25);
const V2_CHALLENGER = makePubkey(0x26);
const V2_CHALLENGE_PDA = makePubkey(0x27);
const V2_AUTHORITY = makePubkey(0x28);
const V2_TASK_ID = 42n;
const V2_TASK_PDA = deriveShillbotTaskPda(V2_TASK_ID, V2_CLIENT, SHILLBOT_PROGRAM_ID);
const V2_GLOBAL_STATE_PDA = deriveShillbotGlobalStatePda(SHILLBOT_PROGRAM_ID);
const V2_STATEMENT_BYTES = new TextEncoder().encode("theorem demo : True := trivial\n");
const V2_ARTIFACT_BYTES = new TextEncoder().encode("{\"export\":\"lean4-ndjson-v8\"}\n");
const V2_STATEMENT_SHA = sha256(V2_STATEMENT_BYTES);
const V2_ARTIFACT_SHA = sha256(V2_ARTIFACT_BYTES);
const V2_CONTENT_ID_SHA = sha256("gs://shillbot-artifacts/demo-proof.ndjson.zst");
const V2_VERIFIED_AT_SECS = 1_765_000_000;
const V2_VERIFIED_AT_ISO = new Date(V2_VERIFIED_AT_SECS * 1000)
  .toISOString()
  .replace(/\.\d+Z$/, "Z");
const V2_FINALIZED_AT_SECS = V2_VERIFIED_AT_SECS + 600;
const V2_FINALIZED_AT_ISO = new Date(V2_FINALIZED_AT_SECS * 1000)
  .toISOString()
  .replace(/\.\d+Z$/, "Z");
const V2_CREATE_SIG = makeSig(0x30);
const V2_SUBMIT_SIG = makeSig(0x2f);
const V2_VERIFY_SIG = makeSig(0x31);
const V2_FINALIZE_SIG = makeSig(0x32);
const V2_INTERVENING_SIG = makeSig(0x33);
const V2_CLIENT_STATE_PDA = makePubkey(0x29);
const V2_AGENT_STATE_PDA = makePubkey(0x2a);
const V2_MEMO_PROGRAM_ID = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr";

const V2_CERT_DIGEST = computeAttestationCertDigest({
  chain: SOLANA_CAIP2_BY_NETWORK.mainnet,
  programId: SHILLBOT_PROGRAM_ID,
  subjectId: V2_TASK_ID,
  verificationKind: 1,
  statementCommitment: V2_STATEMENT_SHA,
  policyId: LEAN_POLICY_V8_ID,
  artifactHash: V2_ARTIFACT_SHA,
  score: 1_000_000n,
});

function makeV2Attestation(
  overrides: Partial<VowV2Attestation> = {},
): VowV2Attestation {
  return {
    version: "vow/v2",
    chain: SOLANA_CAIP2_BY_NETWORK.mainnet,
    network: "mainnet",
    program_id: SHILLBOT_PROGRAM_ID,
    account: V2_TASK_PDA,
    account_kind: "Task",
    task_id: V2_TASK_ID.toString(),
    client: V2_CLIENT,
    agent: V2_AGENT,
    state: "finalized",
    platform: 10,
    verification_kind: 1,
    policy_id: LEAN_POLICY_V8_ID,
    statement_commitment: V2_STATEMENT_SHA,
    artifact_hash: V2_ARTIFACT_SHA,
    composite_score: "1000000",
    score_max: "1000000",
    verified_at: V2_VERIFIED_AT_ISO,
    verification_hash: V2_CERT_DIGEST,
    content_hash: V2_STATEMENT_SHA,
    content_id_hash: V2_CONTENT_ID_SHA,
    oracle_feed: null,
    attester: V2_ATTESTER,
    settlement: {
      state: "finalized",
      verify_tx_signature: V2_VERIFY_SIG,
      finalize_tx_signature: V2_FINALIZE_SIG,
      payment_amount: "9500000",
      fee_amount: "500000",
      finalized_at: V2_FINALIZED_AT_ISO,
    },
    ...overrides,
  };
}

function makeWireTxResponse(args: {
  slot: number;
  blockTime: number;
  payer: string;
  instructions: Array<{
    programId: string;
    keys: Array<{ pubkey: string; isSigner: boolean; isWritable: boolean }>;
    data: Uint8Array;
  }>;
  logMessages: string[];
  innerInstructions?: unknown;
  err?: unknown;
  version?: "legacy" | "v0";
}) {
  const wire = serializeUnsignedSolanaTransactionBytes(
    args.payer,
    V2_RECENT_BLOCKHASH,
    args.instructions,
    args.version ?? "legacy",
  );
  return {
    slot: args.slot,
    blockTime: args.blockTime,
    version: args.version === "v0" ? 0 : "legacy",
    transaction: [Buffer.from(wire).toString("base64"), "base64"] as [string, "base64"],
    meta: {
      err: args.err ?? null,
      logMessages: args.logMessages,
      loadedAddresses: { writable: [], readonly: [] },
      ...(args.innerInstructions !== undefined
        ? { innerInstructions: args.innerInstructions }
        : {}),
    },
  };
}

function makeStandardVerifyTx(opts?: {
  m2WorkSubmitted?: boolean;
  kind?: "verify_task_attested" | "verify_task";
  score?: bigint;
  verificationHash?: string;
  attesterSigner?: boolean;
  blockTime?: number;
  slot?: number;
  err?: unknown;
  logMessages?: string[];
  txVersion?: "legacy" | "v0";
}) {
  const kind = opts?.kind ?? "verify_task_attested";
  const score = opts?.score ?? 1_000_000n;
  const verificationHash = opts?.verificationHash ?? V2_CERT_DIGEST;
  const attesterIsSigner = opts?.attesterSigner ?? true;

  const instructions: Array<{
    programId: string;
    keys: Array<{ pubkey: string; isSigner: boolean; isWritable: boolean }>;
    data: Uint8Array;
  }> = [];
  const logs: string[] = [];
  if (opts?.m2WorkSubmitted) {
    instructions.push({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
        { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
        { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
        { pubkey: V2_AGENT, isSigner: true, isWritable: false },
      ],
      data: encodeSubmitWorkIxData("submit_work"),
    });
    logs.push(
      ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
        encodeWorkSubmittedEventLog({
          task_id: V2_TASK_ID,
          agent: V2_AGENT,
          content_id_hash: V2_CONTENT_ID_SHA,
        }),
      ]),
    );
  }
  instructions.push({
    programId: SHILLBOT_PROGRAM_ID,
    keys: [
      { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
      { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
      { pubkey: V2_ATTESTER, isSigner: attesterIsSigner, isWritable: false },
    ],
    data: encodeVerifyIxData(kind, score, verificationHash),
  });
  logs.push(
    ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
      encodeTaskVerifiedEventLog({
        task_id: V2_TASK_ID,
        composite_score: score,
        payment_amount: 9_500_000n,
        fee_amount: 500_000n,
        verification_hash: verificationHash,
      }),
    ]),
  );

  return makeWireTxResponse({
    slot: opts?.slot ?? 300_000_100,
    blockTime: opts?.blockTime ?? V2_VERIFIED_AT_SECS,
    payer: V2_AGENT,
    version: opts?.txVersion ?? "legacy",
    instructions,
    logMessages: opts?.logMessages ?? logs,
    err: opts?.err ?? null,
  });
}

function makeStandardFinalizeTx(opts?: {
  slot?: number;
  blockTime?: number;
  client?: string;
  payoutAccount?: string;
  eventAgent?: string;
  err?: unknown;
  logMessages?: string[];
}) {
  const logs =
    opts?.logMessages ??
    encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
      encodeTaskFinalizedEventLog({
        task_id: V2_TASK_ID,
        agent: opts?.eventAgent ?? V2_AGENT,
        payment_amount: 9_500_000n,
        fee_amount: 500_000n,
      }),
    ]);

  return makeWireTxResponse({
    slot: opts?.slot ?? 300_000_250,
    blockTime: opts?.blockTime ?? V2_FINALIZED_AT_SECS,
    payer: V2_AGENT,
    instructions: [
      {
        programId: SHILLBOT_PROGRAM_ID,
        keys: [
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: opts?.payoutAccount ?? V2_PAYOUT_TO, isSigner: false, isWritable: true },
          { pubkey: opts?.client ?? V2_CLIENT, isSigner: false, isWritable: true },
          { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
        ],
        data: SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task,
      },
    ],
    logMessages: logs,
    err: opts?.err ?? null,
  });
}

function makeStandardCreateTx(opts?: {
  slot?: number;
  blockTime?: number;
  taskId?: bigint;
  client?: string;
  platform?: number;
  contentHash?: string;
  verificationKind?: number;
  err?: unknown;
}) {
  const platform = opts?.platform ?? 10;
  const taskId = opts?.taskId ?? V2_TASK_ID;
  const client = opts?.client ?? V2_CLIENT;
  const contentHash = opts?.contentHash ?? V2_STATEMENT_SHA;
  const verificationKind =
    opts?.verificationKind ?? (platform === 10 || platform === 11 ? 1 : 0);
  return makeWireTxResponse({
    slot: opts?.slot ?? 300_000_010,
    blockTime: opts?.blockTime ?? V2_VERIFIED_AT_SECS - 300,
    payer: client,
    instructions: [
      {
        programId: SHILLBOT_PROGRAM_ID,
        keys: [
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_CLIENT_STATE_PDA, isSigner: false, isWritable: true },
          { pubkey: client, isSigner: true, isWritable: true },
        ],
        data: encodeCreateTaskIxData({
          nonce: taskId,
          content_hash: contentHash,
          platform,
          verification_kind: verificationKind,
        }),
      },
    ],
    logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
      encodeTaskCreatedEventLog({ task_id: taskId, client, platform }),
    ]),
    err: opts?.err ?? null,
  });
}

function makeStandardSubmitTx(opts?: {
  slot?: number;
  blockTime?: number;
  taskId?: bigint;
  agent?: string;
  contentIdHash?: string;
  kind?: "submit_work" | "submit_work_session";
  err?: unknown;
}) {
  const kind = opts?.kind ?? "submit_work";
  const taskId = opts?.taskId ?? V2_TASK_ID;
  const agent = opts?.agent ?? V2_AGENT;
  const contentIdHash = opts?.contentIdHash ?? V2_CONTENT_ID_SHA;
  const keys =
    kind === "submit_work_session"
      ? [
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
          { pubkey: makePubkey(0x2b), isSigner: false, isWritable: false },
          { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
        ]
      : [
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
          { pubkey: agent, isSigner: true, isWritable: false },
        ];
  return makeWireTxResponse({
    slot: opts?.slot ?? 300_000_050,
    blockTime: opts?.blockTime ?? V2_VERIFIED_AT_SECS - 120,
    payer: kind === "submit_work_session" ? V2_ATTESTER : agent,
    instructions: [
      {
        programId: SHILLBOT_PROGRAM_ID,
        keys,
        data: encodeSubmitWorkIxData(kind),
      },
    ],
    logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
      encodeWorkSubmittedEventLog({
        task_id: taskId,
        agent,
        content_id_hash: contentIdHash,
      }),
    ]),
    err: opts?.err ?? null,
  });
}

function makeMemoTx(opts?: {
  slot?: number;
  blockTime?: number;
  memoText?: string;
  truncatedLogs?: boolean;
}) {
  const memoBytes = new TextEncoder().encode(opts?.memoText ?? "memo-spam");
  return makeWireTxResponse({
    slot: opts?.slot ?? 300_000_120,
    blockTime: opts?.blockTime ?? V2_VERIFIED_AT_SECS + 30,
    payer: V2_CHALLENGER,
    instructions: [
      {
        programId: V2_MEMO_PROGRAM_ID,
        keys: [
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: false },
          { pubkey: V2_CHALLENGER, isSigner: true, isWritable: true },
        ],
        data: memoBytes,
      },
    ],
    logMessages: opts?.truncatedLogs
      ? [
          `Program ${V2_MEMO_PROGRAM_ID} invoke [1]`,
          "Log truncated",
          `Program ${V2_MEMO_PROGRAM_ID} success`,
        ]
      : encodeProgramFrame(V2_MEMO_PROGRAM_ID, []),
  });
}

function makeV2MockRpc(args: {
  genesisHash?: string;
  accountInfo?: { owner: string; data: Uint8Array } | null;
  txs?: Record<string, unknown | null>;
  /** Intervening signatures between verify_tx and finalize_tx (newest-first). */
  signatures?: Array<{ signature: string; slot: number; err: unknown; blockTime?: number | null }>;
  /** Optional full PDA signature history (newest-first); when omitted, synthesized from finalize + signatures + verify + preVerify + create. */
  allSignatures?: Array<{ signature: string; slot: number; err: unknown; blockTime?: number | null }>;
  /** Optional pre-verify signatures between create_tx and verify_tx (newest-first). */
  preVerifySignatures?: Array<{ signature: string; slot: number; err: unknown; blockTime?: number | null }>;
  /** Optional default create_tx override (pass null to omit create_tx entirely). */
  createTx?: unknown | null;
  firstAvailableBlock?: number;
}): VowRpcConnection {
  const txs: Record<string, unknown | null> = { ...(args.txs ?? {}) };
  if (args.createTx !== null && !(V2_CREATE_SIG in txs)) {
    txs[V2_CREATE_SIG] = args.createTx ?? makeStandardCreateTx();
  }

  const orderedHistory: Array<{
    signature: string;
    slot: number;
    err: unknown;
    blockTime?: number | null;
  }> =
    args.allSignatures ??
    [
      { signature: V2_FINALIZE_SIG, slot: 300_000_250, err: null },
      ...(args.signatures ?? []),
      { signature: V2_VERIFY_SIG, slot: 300_000_100, err: null },
      ...(args.preVerifySignatures ?? []),
      ...(args.createTx === null
        ? []
        : [{ signature: V2_CREATE_SIG, slot: 300_000_010, err: null }]),
    ];

  return {
    rpcEndpoint: "mock://vow-v2",
    async getGenesisHash() {
      return args.genesisHash ?? V2_MAINNET_GENESIS;
    },
    async getAccountInfo() {
      if (!args.accountInfo) return null;
      return {
        owner: args.accountInfo.owner,
        data: args.accountInfo.data,
      };
    },
    async getTransaction(sig: string) {
      if (sig in txs) {
        return txs[sig];
      }
      return null;
    },
    async getSignaturesForAddress(_addr, opts) {
      let startIdx = 0;
      if (opts?.before) {
        const beforeIdx = orderedHistory.findIndex((s) => s.signature === opts.before);
        startIdx = beforeIdx === -1 ? orderedHistory.length : beforeIdx + 1;
      }
      const out: Array<{ signature: string; slot: number; err: unknown; blockTime?: number | null }> = [];
      const limit = opts?.limit ?? 1000;
      for (let i = startIdx; i < orderedHistory.length && out.length < limit; i++) {
        if (opts?.until && orderedHistory[i].signature === opts.until) {
          break;
        }
        out.push(orderedHistory[i]);
      }
      return out;
    },
    async getFirstAvailableBlock() {
      return args.firstAvailableBlock ?? 0;
    },
  };
}

describe("VOW v2 AttestationCert Rust↔TS golden vector parity", () => {
  it("matches all 3 committed Rust chain-core golden vectors in tests/fixtures/verify-vectors.json byte-for-byte", () => {
    const fixturePath = resolve(
      import.meta.dirname,
      "../../../../tests/fixtures/verify-vectors.json",
    );
    const vectors = JSON.parse(readFileSync(fixturePath, "utf8")) as {
      attestations: Record<"pass" | "fail" | "oracle", { payload: string; digest: string }>;
    };

    const passPayload = encodeAttestationCert({
      chainTag: "61".repeat(32),
      contract: "62".repeat(32),
      subjectId: 42n,
      verificationKind: 1,
      statementCommitment: "51".repeat(32),
      policyId: LEAN_POLICY_V1_ID,
      artifactHash: "53".repeat(32),
      score: 1_000_000n,
    });
    expect(passPayload.length).toBe(320);
    expect(`0x${Buffer.from(passPayload).toString("hex")}`).toBe(
      vectors.attestations.pass.payload,
    );
    expect(
      `0x${computeAttestationCertDigest({
        chainTag: "61".repeat(32),
        contract: "62".repeat(32),
        subjectId: 42n,
        verificationKind: 1,
        statementCommitment: "51".repeat(32),
        policyId: LEAN_POLICY_V1_ID,
        artifactHash: "53".repeat(32),
        score: 1_000_000n,
      })}`,
    ).toBe(vectors.attestations.pass.digest);

    expect(
      `0x${computeAttestationCertDigest({
        chainTag: "61".repeat(32),
        contract: "62".repeat(32),
        subjectId: 42n,
        verificationKind: 1,
        statementCommitment: "51".repeat(32),
        policyId: LEAN_POLICY_V1_ID,
        artifactHash: "53".repeat(32),
        score: 0n,
      })}`,
    ).toBe(vectors.attestations.fail.digest);

    expect(
      `0x${computeAttestationCertDigest({
        chainTag: "61".repeat(32),
        contract: "62".repeat(32),
        subjectId: 42n,
        verificationKind: 0,
        statementCommitment: "a1".repeat(32),
        policyId: "a2".repeat(32),
        artifactHash: "a3".repeat(32),
        score: 734_210n,
      })}`,
    ).toBe(vectors.attestations.oracle.digest);
  });

  it("matches the pinned Rust Solana Mainnet Policy v8 test vector from chain-core::verify_schema", () => {
    const digest = computeAttestationCertDigest({
      chain: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
      programId: "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
      subjectId: "42",
      verificationKind: 1,
      statementCommitment: "11".repeat(32),
      policyId: LEAN_POLICY_V8_ID,
      artifactHash: "22".repeat(32),
      score: "1000000",
    });
    expect(digest).toBe(
      "0081121300c65aad1900b7a73401105da39f6ee92ae9b9cea2c1abebc75275e3",
    );
  });
});

describe("VOW v2 pure-fetch Solana RPC primitives & v0 ALT decoding", () => {
  it("supports getTransaction, getSignaturesForAddress, and getFirstAvailableBlock via pure fetch", async () => {
    const calls: Array<{ method: string; params: unknown[] }> = [];
    const mockFetch = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body)) as {
        id: number;
        method: string;
        params: unknown[];
      };
      calls.push({ method: body.method, params: body.params });
      if (body.method === "getTransaction") {
        return new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: body.id,
            result: makeStandardVerifyTx(),
          }),
          { status: 200 },
        );
      }
      if (body.method === "getSignaturesForAddress") {
        return new Response(
          JSON.stringify({
            jsonrpc: "2.0",
            id: body.id,
            result: [{ signature: V2_INTERVENING_SIG, slot: 300_000_150, err: null, memo: null, blockTime: V2_VERIFIED_AT_SECS + 10 }],
          }),
          { status: 200 },
        );
      }
      if (body.method === "getFirstAvailableBlock") {
        return new Response(
          JSON.stringify({ jsonrpc: "2.0", id: body.id, result: 290_000_000 }),
          { status: 200 },
        );
      }
      throw new Error(`Unexpected method ${body.method}`);
    });

    const client = createSolanaJsonRpcClient("https://rpc.example", {
      fetch: mockFetch as unknown as typeof fetch,
    });
    const tx = await client.getTransaction(V2_VERIFY_SIG, { commitment: "finalized" });
    expect(tx?.slot).toBe(300_000_100);
    expect(tx?.transaction[1]).toBe("base64");
    const sigs = await client.getSignaturesForAddress(V2_TASK_PDA, {
      before: V2_FINALIZE_SIG,
      until: V2_VERIFY_SIG,
      limit: 20,
      commitment: "finalized",
    });
    expect(sigs).toHaveLength(1);
    const firstBlock = await client.getFirstAvailableBlock();
    expect(firstBlock).toBe(290_000_000);
    expect(calls[0]).toEqual({
      method: "getTransaction",
      params: [
        V2_VERIFY_SIG,
        { encoding: "base64", commitment: "finalized", maxSupportedTransactionVersion: 0 },
      ],
    });
  });

  it("decodes v0 wire transactions with addressTableLookups + meta.loadedAddresses and rejects mismatched counts", () => {
    // Construct a minimal valid v0 tx with 2 static keys (payer + program) and 1 ALT lookup (1 writable, 1 readonly).
    const payerBytes = bs58.decode(V2_ATTESTER);
    const progBytes = bs58.decode(SHILLBOT_PROGRAM_ID);
    const altTableBytes = bs58.decode(makePubkey(0x55));
    const blockhashBytes = bs58.decode(V2_RECENT_BLOCKHASH);
    const ixData = Uint8Array.from([1, 2, 3, 4]);

    const chunks: number[] = [
      1, // 1 signature
      ...new Array<number>(64).fill(0xaa),
      0x80, // v0 message prefix
      1, // numRequiredSignatures
      0, // numReadonlySignedAccounts
      1, // numReadonlyUnsignedAccounts
      2, // 2 static account keys: [0]=payer, [1]=program
      ...payerBytes,
      ...progBytes,
      ...blockhashBytes,
      1, // 1 instruction
      1, // programIdIndex = 1 (program)
      3, // 3 account indexes: static 0, ALT writable 2, ALT readonly 3
      0,
      2,
      3,
      ixData.length,
      ...ixData,
      1, // 1 address table lookup
      ...altTableBytes,
      1, // 1 writable index
      0,
      1, // 1 readonly index
      1,
    ];
    const wire = Uint8Array.from(chunks);

    const parsed = decodeWireSolanaTransaction(wire, {
      loadedAddresses: {
        writable: [V2_TASK_PDA],
        readonly: [V2_GLOBAL_STATE_PDA],
      },
    });
    expect(parsed.version).toBe("v0");
    expect(parsed.addressTableLookupCount).toBe(1);
    expect(parsed.resolvedAccountKeys).toEqual([
      V2_ATTESTER,
      SHILLBOT_PROGRAM_ID,
      V2_TASK_PDA,
      V2_GLOBAL_STATE_PDA,
    ]);
    expect(parsed.instructions[0].accounts).toEqual([
      V2_ATTESTER,
      V2_TASK_PDA,
      V2_GLOBAL_STATE_PDA,
    ]);

    // Missing loadedAddresses when ALT lookups exist must fail closed when loadedAddresses is supplied empty.
    expect(() =>
      decodeWireSolanaTransaction(wire, {
        loadedAddresses: { writable: [], readonly: [] },
      }),
    ).toThrow(/Mismatched loadedAddresses/);
  });
});

describe("VOW v2 SVM invoke-stack event parser", () => {
  it("rejects Log truncated and ignores spoofed Program data from another program", () => {
    const truncated = parseProgramLogEvents(
      [
        `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
        encodeTaskVerifiedEventLog({
          task_id: V2_TASK_ID,
          composite_score: 1_000_000n,
          payment_amount: 9_500_000n,
          fee_amount: 500_000n,
          verification_hash: V2_CERT_DIGEST,
        }),
        "Log truncated",
        `Program ${SHILLBOT_PROGRAM_ID} success`,
      ],
      SHILLBOT_PROGRAM_ID,
    );
    expect(truncated.ok).toBe(false);
    if (!truncated.ok) {
      expect(truncated.reason).toBe("logs_truncated");
    }

    const evilProg = makePubkey(0x99);
    const spoofed = parseProgramLogEvents(
      [
        `Program ${evilProg} invoke [1]`,
        encodeTaskVerifiedEventLog({
          task_id: V2_TASK_ID,
          composite_score: 1_000_000n,
          payment_amount: 9_500_000n,
          fee_amount: 500_000n,
          verification_hash: V2_CERT_DIGEST,
        }),
        `Program ${evilProg} success`,
      ],
      SHILLBOT_PROGRAM_ID,
    );
    expect(spoofed.ok).toBe(true);
    if (spoofed.ok) {
      expect(spoofed.events).toHaveLength(0);
    }
  });

  it("[DISC-4] aligns topLevelIndex across unlogged precompiles (start/middle/end), logged precompiles, precompile-only txs, CPI innerInstructions, and fails closed on non-precompile mismatches", () => {
    const ED25519 = "Ed25519SigVerify111111111111111111111111111";
    const KECCAK = "KeccakSecp256k11111111111111111111111111111";
    const SECP256R1 = "Secp256r1SigVerify1111111111111111111111111";
    const WRAPPER = makePubkey(0x77);
    const MEMO = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr";

    expect(SOLANA_PRECOMPILE_PROGRAM_IDS.has(ED25519)).toBe(true);
    expect(SOLANA_PRECOMPILE_PROGRAM_IDS.has(KECCAK)).toBe(true);
    expect(SOLANA_PRECOMPILE_PROGRAM_IDS.has(SECP256R1)).toBe(true);
    expect(SOLANA_PRECOMPILE_PROGRAM_IDS.has(MEMO)).toBe(false);

    const evLogA = encodeTaskVerifiedEventLog({
      task_id: 1n,
      composite_score: 1_000_000n,
      payment_amount: 9_500_000n,
      fee_amount: 500_000n,
      verification_hash: V2_CERT_DIGEST,
    });
    const evLogB = encodeTaskVerifiedEventLog({
      task_id: 2n,
      composite_score: 1_000_000n,
      payment_amount: 9_500_000n,
      fee_amount: 500_000n,
      verification_hash: V2_CERT_DIGEST,
    });

    // 1. Precompiles at start (0), middle (2), and end (4) skipped cleanly -> events align to indices 1 and 3!
    const aligned = parseProgramLogEvents(
      [
        `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
        evLogA,
        `Program ${SHILLBOT_PROGRAM_ID} success`,
        `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
        evLogB,
        `Program ${SHILLBOT_PROGRAM_ID} success`,
      ],
      SHILLBOT_PROGRAM_ID,
      [ED25519, SHILLBOT_PROGRAM_ID, KECCAK, SHILLBOT_PROGRAM_ID, SECP256R1],
    );
    expect(aligned.ok).toBe(true);
    if (aligned.ok) {
      expect(aligned.events).toHaveLength(2);
      expect(aligned.events[0].topLevelIndex).toBe(1);
      expect(aligned.events[0].depth).toBe(1);
      expect(aligned.events[1].topLevelIndex).toBe(3);
      expect(aligned.events[1].depth).toBe(1);
    }

    // 2. Precompile-only tx with empty logMessages [] -> ok: true, events: [];
    //    null logMessages or non-precompile with [] or empty topLevelProgramIds -> logs_truncated!
    expect(parseProgramLogEvents([], SHILLBOT_PROGRAM_ID, [ED25519, KECCAK])).toEqual({
      ok: true,
      events: [],
    });
    expect(parseProgramLogEvents(null, SHILLBOT_PROGRAM_ID, [ED25519])).toMatchObject({
      ok: false,
      reason: "logs_truncated",
    });
    expect(parseProgramLogEvents([], SHILLBOT_PROGRAM_ID, [])).toMatchObject({
      ok: false,
      reason: "logs_truncated",
    });
    expect(parseProgramLogEvents([], SHILLBOT_PROGRAM_ID, [ED25519, SHILLBOT_PROGRAM_ID])).toMatchObject({
      ok: false,
      reason: "logs_truncated",
    });

    // 3. Logged precompile (when runtime DOES emit invoke/success for a precompile) consumes cursor cleanly!
    const loggedPrecompile = parseProgramLogEvents(
      [
        `Program ${ED25519} invoke [1]`,
        `Program ${ED25519} success`,
        `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
        evLogA,
        `Program ${SHILLBOT_PROGRAM_ID} success`,
      ],
      SHILLBOT_PROGRAM_ID,
      [ED25519, SHILLBOT_PROGRAM_ID],
    );
    expect(loggedPrecompile.ok).toBe(true);
    if (loggedPrecompile.ok) {
      expect(loggedPrecompile.events).toHaveLength(1);
      expect(loggedPrecompile.events[0].topLevelIndex).toBe(1);
    }

    // 4. CPI innerInstructions alignment: [Ed25519, Wrapper -> CPI(Shillbot)] gives depth=2, topLevelIndex=1, cpiOrdinal=0!
    const cpiAligned = parseProgramLogEvents(
      [
        `Program ${WRAPPER} invoke [1]`,
        `Program ${SHILLBOT_PROGRAM_ID} invoke [2]`,
        evLogA,
        `Program ${SHILLBOT_PROGRAM_ID} success`,
        `Program ${WRAPPER} success`,
      ],
      SHILLBOT_PROGRAM_ID,
      [ED25519, WRAPPER],
    );
    expect(cpiAligned.ok).toBe(true);
    if (cpiAligned.ok) {
      expect(cpiAligned.events).toHaveLength(1);
      expect(cpiAligned.events[0].depth).toBe(2);
      expect(cpiAligned.events[0].topLevelIndex).toBe(1);
      expect(cpiAligned.events[0].cpiOrdinal).toBe(0);
    }

    // 5. Mismatched program ID / missing leading or trailing non-precompile invoke fails closed!
    expect(
      parseProgramLogEvents(
        [
          `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
          evLogA,
          `Program ${SHILLBOT_PROGRAM_ID} success`,
        ],
        SHILLBOT_PROGRAM_ID,
        [MEMO, SHILLBOT_PROGRAM_ID],
      ),
    ).toMatchObject({ ok: false, reason: "malformed_invoke_stack" });

    expect(
      parseProgramLogEvents(
        [
          `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
          evLogA,
          `Program ${SHILLBOT_PROGRAM_ID} success`,
        ],
        SHILLBOT_PROGRAM_ID,
        [SHILLBOT_PROGRAM_ID, MEMO],
      ),
    ).toMatchObject({ ok: false, reason: "logs_truncated" });

    expect(
      parseProgramLogEvents(
        [
          `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
          `Program ${SHILLBOT_PROGRAM_ID} success`,
          `Program ${MEMO} invoke [1]`,
          `Program ${MEMO} success`,
        ],
        SHILLBOT_PROGRAM_ID,
        [SHILLBOT_PROGRAM_ID],
      ),
    ).toMatchObject({ ok: false, reason: "malformed_invoke_stack" });
  });
});

describe("VOW v2 full hybrid two-tier verifier", () => {
  it("verifies a valid live-PDA vow/v2 attestation (mode: live_pda)", async () => {
    const att = makeV2Attestation({
      state: "verified",
      settlement: {
        state: "verified",
        verify_tx_signature: V2_VERIFY_SIG,
        payment_amount: "9500000",
        fee_amount: "500000",
      },
    });
    expect(checkSchema(att)).toBeNull();
    expect(checkSchemaV2(att)).toBeNull();

    const rpc = makeV2MockRpc({
      accountInfo: {
        owner: SHILLBOT_PROGRAM_ID,
        data: buildV2TaskAccountBytes(att),
      },
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
      },
    });

    const verdict = await verifyVow(att as unknown as Record<string, unknown>, {
      connection: rpc,
      statementBytes: V2_STATEMENT_BYTES,
      artifactBytes: V2_ARTIFACT_BYTES,
    });
    expect(verdict.valid).toBe(true);
    expect(verdict.mode).toBe("live_pda");
    if (verdict.valid) {
      expect(verdict.checks?.pda_derived).toBe(true);
      expect(verdict.checks?.cert_digest_verified).toBe(true);
      expect(verdict.checks?.statement_hash_verified).toBe(true);
      expect(verdict.checks?.artifact_hash_verified).toBe(true);
    }
  });

  it("verifies a valid finalized vow/v2 M2 single-tx bundle (even when C2 payout_to != agent)", async () => {
    const att = makeV2Attestation();
    const rpc = makeV2MockRpc({
      accountInfo: null, // PDA closed after finalize_task!
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true, txVersion: "v0" }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx({
          payoutAccount: V2_PAYOUT_TO, // C2 extension-credit routing
          eventAgent: V2_AGENT,
        }),
      },
      signatures: [],
    });

    const verdict = await verifyVow(att as unknown as Record<string, unknown>, {
      connection: rpc,
      statementBytes: V2_STATEMENT_BYTES,
      artifactBytes: V2_ARTIFACT_BYTES,
    });
    expect(verdict.valid).toBe(true);
    expect(verdict.mode).toBe("tx_finalized");
    if (verdict.valid) {
      expect(verdict.checks?.pda_derived).toBe(true);
      expect(verdict.checks?.cert_digest_verified).toBe(true);
      expect(verdict.checks?.continuity_verified).toBe(true);
      expect(verdict.checks?.verify_slot).toBe(300_000_100);
      expect(verdict.checks?.finalize_slot).toBe(300_000_250);
    }
  });

  it("verifies a valid finalized vow/v2 legacy vk=0 attestation (verify_task without M2 WorkSubmitted)", async () => {
    const legacyHash = "e".repeat(64);
    const att = makeV2Attestation({
      platform: 3,
      verification_kind: 0,
      policy_id: null,
      statement_commitment: null,
      artifact_hash: null,
      composite_score: "850000",
      verification_hash: legacyHash,
      content_id_hash: null,
      oracle_feed: V2_ATTESTER,
      attester: null,
    });
    const rpc = makeV2MockRpc({
      createTx: makeStandardCreateTx({ platform: 3, verificationKind: 0 }),
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({
          kind: "verify_task",
          score: 850_000n,
          verificationHash: legacyHash,
          m2WorkSubmitted: false,
        }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
      signatures: [],
    });

    const verdict = await verifyV2(att, shillbotProtocol, rpc);
    expect(verdict.valid).toBe(true);
    expect(verdict.mode).toBe("tx_finalized");
  });

  it("verifies resolved_agent_won via resolve_challenge(false) and resolve_challenge_default (allowing intervening challenge_task)", async () => {
    const att = makeV2Attestation({
      state: "resolved_agent_won",
      settlement: {
        state: "resolved_agent_won",
        verify_tx_signature: V2_VERIFY_SIG,
        finalize_tx_signature: V2_FINALIZE_SIG,
        payment_amount: "9500000",
        fee_amount: "500000",
        finalized_at: V2_FINALIZED_AT_ISO,
      },
    });
    const challengeTaskTx = makeWireTxResponse({
      slot: 300_000_150,
      blockTime: V2_VERIFIED_AT_SECS + 120,
      payer: V2_CHALLENGER,
      instructions: [
        {
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
            { pubkey: V2_CHALLENGER, isSigner: true, isWritable: true },
          ],
          data: anchorInstructionDiscriminator("challenge_task"),
        },
      ],
      logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, []),
    });

    // 1. resolve_challenge(challenger_won = false)
    const rcTx = makeWireTxResponse({
      slot: 300_000_250,
      blockTime: V2_FINALIZED_AT_SECS,
      payer: V2_AUTHORITY,
      instructions: [
        {
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
            { pubkey: V2_AUTHORITY, isSigner: true, isWritable: false },
            { pubkey: V2_PAYOUT_TO, isSigner: false, isWritable: true },
            { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGER, isSigner: false, isWritable: true },
            { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
          ],
          data: encodeResolveChallengeIxData(false),
        },
      ],
      logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
        encodeChallengeResolvedEventLog({
          task_id: V2_TASK_ID,
          challenger_won: false,
          bond_slashed: 20_000_000n,
        }),
      ]),
    });

    const rpc1 = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_INTERVENING_SIG]: challengeTaskTx,
        [V2_FINALIZE_SIG]: rcTx,
      },
      signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_150, err: null }],
    });
    expect((await verifyV2(att, shillbotProtocol, rpc1)).valid).toBe(true);

    // 2. resolve_challenge(challenger_won = true) -> MUST reject as state_invalid!
    const overturnedTx = makeWireTxResponse({
      slot: 300_000_250,
      blockTime: V2_FINALIZED_AT_SECS,
      payer: V2_AUTHORITY,
      instructions: [
        {
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
            { pubkey: V2_AUTHORITY, isSigner: true, isWritable: false },
            { pubkey: V2_AGENT, isSigner: false, isWritable: true },
            { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGER, isSigner: false, isWritable: true },
            { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
          ],
          data: encodeResolveChallengeIxData(true),
        },
      ],
      logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
        encodeChallengeResolvedEventLog({
          task_id: V2_TASK_ID,
          challenger_won: true,
          bond_slashed: 0n,
        }),
      ]),
    });
    const rpcOverturned = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: overturnedTx,
      },
    });
    const overturnedVerdict = await verifyV2(att, shillbotProtocol, rpcOverturned);
    expect(overturnedVerdict.valid).toBe(false);
    if (!overturnedVerdict.valid) {
      expect(overturnedVerdict.failure_reason).toBe("state_invalid");
    }

    // 3. resolve_challenge_default
    const rcdTx = makeWireTxResponse({
      slot: 300_000_250,
      blockTime: V2_FINALIZED_AT_SECS,
      payer: V2_AGENT,
      instructions: [
        {
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
            { pubkey: V2_AGENT, isSigner: false, isWritable: true },
            { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGER, isSigner: false, isWritable: true },
            { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
          ],
          data: SHILLBOT_INSTRUCTION_DISCRIMINATORS.resolve_challenge_default,
        },
      ],
      logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
        encodeChallengeDefaultResolvedEventLog({
          task_id: V2_TASK_ID,
          payment_amount: 9_500_000n,
          fee_amount: 500_000n,
          bond_returned: 20_000_000n,
        }),
      ]),
    });
    const rpcDefault = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: rcdTx,
      },
    });
    expect((await verifyV2(att, shillbotProtocol, rpcDefault)).valid).toBe(true);
  });

  it("rejects PDA-reuse splice attacks with pda_lifecycle_discontinuous (intervening create_task/resolve_challenge/expire_task/emergency_return or truncation)", async () => {
    const att = makeV2Attestation();

    // 1. Intervening successful create_task on same PDA
    const recreateTx = makeWireTxResponse({
      slot: 300_000_180,
      blockTime: V2_VERIFIED_AT_SECS + 300,
      payer: V2_CLIENT,
      instructions: [
        {
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
            { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
            { pubkey: makePubkey(0x70), isSigner: false, isWritable: true },
            { pubkey: V2_CLIENT, isSigner: true, isWritable: true },
          ],
          data: SHILLBOT_INSTRUCTION_DISCRIMINATORS.create_task,
        },
      ],
      logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, []),
    });
    const rpcSplice = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_INTERVENING_SIG]: recreateTx,
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
      signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
    });
    const spliceVerdict = await verifyV2(att, shillbotProtocol, rpcSplice);
    expect(spliceVerdict.valid).toBe(false);
    if (!spliceVerdict.valid) {
      expect(spliceVerdict.failure_reason).toBe("pda_lifecycle_discontinuous");
    }

    // 2. Exceeding bounded pagination cap (default 20 pages = 2,000 signatures, or custom maxContinuityPages) -> fail closed
    const rpcTruncated = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
      signatures: Array.from({ length: 2005 }, (_, i) => {
        const raw = new Uint8Array(64);
        raw[0] = 0x50;
        raw[1] = (i >> 8) & 0xff;
        raw[2] = i & 0xff;
        return {
          signature: bs58.encode(raw),
          slot: 300_000_110 + i,
          err: { InstructionError: [0, "Custom"] },
        };
      }),
    });
    const truncVerdict = await verifyV2(att, shillbotProtocol, rpcTruncated);
    expect(truncVerdict.valid).toBe(false);
    if (!truncVerdict.valid) {
      expect(truncVerdict.failure_reason).toBe("pda_lifecycle_discontinuous");
    }
    // Custom maxContinuityPages: 5 also fails closed at 505 signatures.
    const truncCustomVerdict = await verifyV2(att, shillbotProtocol, rpcTruncated, {
      maxContinuityPages: 5,
    });
    expect(truncCustomVerdict.valid).toBe(false);
    if (!truncCustomVerdict.valid) {
      expect(truncCustomVerdict.failure_reason).toBe("pda_lifecycle_discontinuous");
    }

    // 3. Failed intermediate tx (err !== null) does NOT falsely trip continuity check
    const rpcFailedMid = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
      signatures: [
        { signature: V2_INTERVENING_SIG, slot: 300_000_180, err: { InstructionError: [0, 6001] } },
      ],
    });
    expect((await verifyV2(att, shillbotProtocol, rpcFailedMid)).valid).toBe(true);
  });

  it("distinguishes rpc_history_pruned (with hint) from tx_not_found via getFirstAvailableBlock", async () => {
    const att = makeV2Attestation();

    const prunedRpc = makeV2MockRpc({
      txs: { [V2_VERIFY_SIG]: null },
      firstAvailableBlock: 310_000_000,
    });
    const prunedVerdict = await verifyV2(att, shillbotProtocol, prunedRpc);
    expect(prunedVerdict.valid).toBe(false);
    if (!prunedVerdict.valid) {
      expect(prunedVerdict.failure_reason).toBe("rpc_history_pruned");
      expect(prunedVerdict.hint).toContain("SOLANA_RPC_URL");
      const human = formatVowVerdictHuman(prunedVerdict);
      expect(human).toContain("mode=tx_finalized");
      expect(human).toContain("rpc_history_pruned");
      expect(human).toContain("Hint:");
    }

    const archivalMissingRpc = makeV2MockRpc({
      txs: { [V2_VERIFY_SIG]: null },
      firstAvailableBlock: 0,
    });
    const missingVerdict = await verifyV2(att, shillbotProtocol, archivalMissingRpc);
    expect(missingVerdict.valid).toBe(false);
    if (!missingVerdict.valid) {
      expect(missingVerdict.failure_reason).toBe("tx_not_found");
    }
  });

  it("rejects cert_digest_mismatch, pda_mismatch, statement/artifact mismatch, tx_failed, logs_truncated, and tx_order_invalid", async () => {
    // 1. cert_digest_mismatch (offline, zero RPC)
    const badCert = makeV2Attestation({ verification_hash: "f".repeat(64) });
    expect(verifyV2Offline(badCert)).toMatchObject({
      ok: false,
      reason: "cert_digest_mismatch",
    });

    // 2. pda_mismatch (offline, zero RPC)
    const badPda = makeV2Attestation({ account: makePubkey(0x99) });
    expect(verifyV2Offline(badPda)).toMatchObject({
      ok: false,
      reason: "pda_mismatch",
    });

    // 3. --statement / --artifact mismatch (offline)
    const goodAtt = makeV2Attestation();
    expect(
      verifyV2Offline(goodAtt, shillbotProtocol, {
        statementBytes: new TextEncoder().encode("tampered statement"),
      }),
    ).toMatchObject({ ok: false, reason: "statement_hash_mismatch" });
    expect(
      verifyV2Offline(goodAtt, shillbotProtocol, {
        artifactBytes: new TextEncoder().encode("tampered artifact"),
      }),
    ).toMatchObject({ ok: false, reason: "artifact_hash_mismatch" });

    // 4. tx_failed when meta.err !== null
    const failedTxRpc = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ err: { InstructionError: [0, "Custom"] } }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
    });
    const failedVerdict = await verifyV2(goodAtt, shillbotProtocol, failedTxRpc);
    expect(failedVerdict.valid).toBe(false);
    if (!failedVerdict.valid) {
      expect(failedVerdict.failure_reason).toBe("tx_failed");
    }

    // 5. logs_truncated when SVM emits "Log truncated"
    const truncLogRpc = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({
          logMessages: [
            `Program ${SHILLBOT_PROGRAM_ID} invoke [1]`,
            "Log truncated",
            `Program ${SHILLBOT_PROGRAM_ID} success`,
          ],
        }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
    });
    const truncLogVerdict = await verifyV2(goodAtt, shillbotProtocol, truncLogRpc);
    expect(truncLogVerdict.valid).toBe(false);
    if (!truncLogVerdict.valid) {
      expect(truncLogVerdict.failure_reason).toBe("logs_truncated");
    }

    // 6. tx_order_invalid when verify_tx.slot >= finalize_tx.slot
    const badOrderRpc = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ slot: 300_000_500 }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx({ slot: 300_000_500 }),
      },
    });
    const badOrderVerdict = await verifyV2(goodAtt, shillbotProtocol, badOrderRpc);
    expect(badOrderVerdict.valid).toBe(false);
    if (!badOrderVerdict.valid) {
      expect(badOrderVerdict.failure_reason).toBe("tx_order_invalid");
    }

    // 7. Unsigned attester (accounts[2] not a required signer) -> instruction_not_found
    const unsignedAttesterRpc = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ attesterSigner: false }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
    });
    const unsignedVerdict = await verifyV2(goodAtt, shillbotProtocol, unsignedAttesterRpc);
    expect(unsignedVerdict.valid).toBe(false);
    if (!unsignedVerdict.valid) {
      expect(unsignedVerdict.failure_reason).toBe("instruction_not_found");
    }
  });

  it("[P1-02a] anchors platform & content_hash via create_tx (explicit & discovered) and rejects vk=0 preimage spoofing", async () => {
    // 1. Relabeling a vk=0 Twitter task (platform=3) as LeanProof (platform=10) fails offline immediately
    const legacyHash = "e".repeat(64);
    const twitterRelabeledAsLean = makeV2Attestation({
      platform: 10,
      verification_kind: 0,
      policy_id: null,
      statement_commitment: null,
      artifact_hash: null,
      composite_score: "850000",
      verification_hash: legacyHash,
      content_id_hash: null,
      oracle_feed: V2_ATTESTER,
      attester: null,
    });
    expect(verifyV2Offline(twitterRelabeledAsLean)).toMatchObject({
      ok: false,
      reason: "field_mismatch:platform",
    });

    // 2. Relabeling an OnChainAction vk=1 task (platform=11 on-chain) as LeanProof (platform=10 on wire)
    //    MUST fail with field_mismatch:platform both WITH and WITHOUT create_tx_signature!
    const onchainAsLeanAtt = makeV2Attestation({
      platform: 10,
      settlement: {
        state: "finalized",
        create_tx_signature: V2_CREATE_SIG,
        verify_tx_signature: V2_VERIFY_SIG,
        finalize_tx_signature: V2_FINALIZE_SIG,
        payment_amount: "9500000",
        fee_amount: "500000",
        finalized_at: V2_FINALIZED_AT_ISO,
      },
    });
    const onchainCreateRpc = makeV2MockRpc({
      createTx: makeStandardCreateTx({ platform: 11, verificationKind: 1 }),
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
    });
    const explicitPlatformFail = await verifyV2(onchainAsLeanAtt, shillbotProtocol, onchainCreateRpc);
    expect(explicitPlatformFail.valid).toBe(false);
    if (!explicitPlatformFail.valid) {
      expect(explicitPlatformFail.failure_reason).toBe("field_mismatch:platform");
    }

    // Even if attacker strips create_tx_signature from the wire receipt, backward discovery catches it!
    const strippedCreateAtt = makeV2Attestation({ platform: 10 });
    const discoveredPlatformFail = await verifyV2(strippedCreateAtt, shillbotProtocol, onchainCreateRpc);
    expect(discoveredPlatformFail.valid).toBe(false);
    if (!discoveredPlatformFail.valid) {
      expect(discoveredPlatformFail.failure_reason).toBe("field_mismatch:platform");
    }

    // 3. Relabeling a Twitter vk=0 task (platform=3 on-chain) as YouTube (platform=0 on wire) fails!
    const twitterAsYoutubeAtt = makeV2Attestation({
      platform: 0,
      verification_kind: 0,
      policy_id: null,
      statement_commitment: null,
      artifact_hash: null,
      composite_score: "850000",
      verification_hash: legacyHash,
      content_id_hash: null,
      oracle_feed: V2_ATTESTER,
      attester: null,
    });
    const twitterRpc = makeV2MockRpc({
      createTx: makeStandardCreateTx({ platform: 3, verificationKind: 0 }),
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({
          kind: "verify_task",
          score: 850_000n,
          verificationHash: legacyHash,
          m2WorkSubmitted: false,
        }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
    });
    const twitterFail = await verifyV2(twitterAsYoutubeAtt, shillbotProtocol, twitterRpc);
    expect(twitterFail.valid).toBe(false);
    if (!twitterFail.valid) {
      expect(twitterFail.failure_reason).toBe("field_mismatch:platform");
    }

    // 4. Mutating content_hash in a finalized receipt fails against create_task instruction args!
    const badContentHashAtt = makeV2Attestation({ content_hash: "d".repeat(64) });
    const goodRpc = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
      },
    });
    const badContentHashVerdict = await verifyV2(badContentHashAtt, shillbotProtocol, goodRpc);
    expect(badContentHashVerdict.valid).toBe(false);
    if (!badContentHashVerdict.valid) {
      expect(badContentHashVerdict.failure_reason).toBe("field_mismatch:content_hash");
    }

    // 5. vk=0 MUST forbid non-null policy_id / statement_commitment / artifact_hash / attester (anti-spoofing!)
    const baseVk0 = makeV2Attestation({
      platform: 3,
      verification_kind: 0,
      policy_id: null,
      statement_commitment: null,
      artifact_hash: null,
      composite_score: "850000",
      verification_hash: legacyHash,
      content_id_hash: null,
      oracle_feed: V2_ATTESTER,
      attester: null,
    });
    expect(checkSchemaV2({ ...baseVk0, policy_id: LEAN_POLICY_V8_ID })).toBe(
      "schema_invalid:policy_id",
    );
    expect(checkSchemaV2({ ...baseVk0, statement_commitment: V2_STATEMENT_SHA })).toBe(
      "schema_invalid:statement_commitment",
    );
    expect(checkSchemaV2({ ...baseVk0, artifact_hash: V2_ARTIFACT_SHA })).toBe(
      "schema_invalid:artifact_hash",
    );
    expect(checkSchemaV2({ ...baseVk0, attester: V2_ATTESTER })).toBe(
      "schema_invalid:attester",
    );
    expect(
      verifyV2Offline({ ...baseVk0, statement_commitment: V2_STATEMENT_SHA }, shillbotProtocol, {
        statementBytes: V2_STATEMENT_BYTES,
      }),
    ).toMatchObject({ ok: false, reason: "schema_invalid:statement_commitment" });
  });

  it("[P1-02b] binds resolved_agent_won agent via submit_tx WorkSubmitted for extension-credit Advance PDA and rejects spoofed Advance PDA", async () => {
    // Non-M2 dispute where submit_work was in a SEPARATE submit_tx (not bundled in verify_tx)
    // and resolve_challenge accounts[4] is task.payout_to (the extension-credit Advance PDA = V2_PAYOUT_TO).
    const rcExtensionCreditTx = makeWireTxResponse({
      slot: 300_000_250,
      blockTime: V2_FINALIZED_AT_SECS,
      payer: V2_AUTHORITY,
      instructions: [
        {
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
            { pubkey: V2_AUTHORITY, isSigner: true, isWritable: false },
            { pubkey: V2_PAYOUT_TO, isSigner: false, isWritable: true }, // extension-credit Advance PDA!
            { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGER, isSigner: false, isWritable: true },
            { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
          ],
          data: encodeResolveChallengeIxData(false),
        },
      ],
      logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
        encodeChallengeResolvedEventLog({
          task_id: V2_TASK_ID,
          challenger_won: false,
          bond_slashed: 20_000_000n,
        }),
      ]),
    });

    const rpc = makeV2MockRpc({
      txs: {
        [V2_SUBMIT_SIG]: makeStandardSubmitTx({ agent: V2_AGENT }),
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: false }),
        [V2_FINALIZE_SIG]: rcExtensionCreditTx,
      },
      preVerifySignatures: [{ signature: V2_SUBMIT_SIG, slot: 300_000_050, err: null }],
    });

    // 1. Real agent with explicit submit_tx_signature -> PASSES even though rcIx.accounts[4] === V2_PAYOUT_TO!
    const realAgentExplicitAtt = makeV2Attestation({
      agent: V2_AGENT,
      state: "resolved_agent_won",
      settlement: {
        state: "resolved_agent_won",
        create_tx_signature: V2_CREATE_SIG,
        submit_tx_signature: V2_SUBMIT_SIG,
        verify_tx_signature: V2_VERIFY_SIG,
        finalize_tx_signature: V2_FINALIZE_SIG,
        payment_amount: "9500000",
        fee_amount: "500000",
        finalized_at: V2_FINALIZED_AT_ISO,
      },
    });
    const okExplicit = await verifyV2(realAgentExplicitAtt, shillbotProtocol, rpc);
    expect(okExplicit.valid).toBe(true);

    // 2. Real agent with submit_tx auto-discovered from PDA history -> ALSO PASSES!
    const realAgentAutoAtt = makeV2Attestation({
      agent: V2_AGENT,
      state: "resolved_agent_won",
      settlement: {
        state: "resolved_agent_won",
        verify_tx_signature: V2_VERIFY_SIG,
        finalize_tx_signature: V2_FINALIZE_SIG,
        payment_amount: "9500000",
        fee_amount: "500000",
        finalized_at: V2_FINALIZED_AT_ISO,
      },
    });
    const okAuto = await verifyV2(realAgentAutoAtt, shillbotProtocol, rpc);
    expect(okAuto.valid).toBe(true);

    // 3. Spoofing the extension-credit Advance PDA (V2_PAYOUT_TO) as a.agent -> MUST FAIL with field_mismatch:agent!
    const spoofedAdvanceAtt = makeV2Attestation({
      agent: V2_PAYOUT_TO,
      state: "resolved_agent_won",
      settlement: {
        state: "resolved_agent_won",
        verify_tx_signature: V2_VERIFY_SIG,
        finalize_tx_signature: V2_FINALIZE_SIG,
        payment_amount: "9500000",
        fee_amount: "500000",
        finalized_at: V2_FINALIZED_AT_ISO,
      },
    });
    const spoofedVerdict = await verifyV2(spoofedAdvanceAtt, shillbotProtocol, rpc);
    expect(spoofedVerdict.valid).toBe(false);
    if (!spoofedVerdict.valid) {
      expect(spoofedVerdict.failure_reason).toBe("field_mismatch:agent");
    }

    // 4. Same check for resolve_challenge_default with extension-credit Advance PDA in rcdIx.accounts[3]
    const rcdExtensionCreditTx = makeWireTxResponse({
      slot: 300_000_250,
      blockTime: V2_FINALIZED_AT_SECS,
      payer: V2_AGENT,
      instructions: [
        {
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
            { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
            { pubkey: V2_PAYOUT_TO, isSigner: false, isWritable: true }, // extension-credit Advance PDA!
            { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
            { pubkey: V2_CHALLENGER, isSigner: false, isWritable: true },
            { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
          ],
          data: SHILLBOT_INSTRUCTION_DISCRIMINATORS.resolve_challenge_default,
        },
      ],
      logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
        encodeChallengeDefaultResolvedEventLog({
          task_id: V2_TASK_ID,
          payment_amount: 9_500_000n,
          fee_amount: 500_000n,
          bond_returned: 20_000_000n,
        }),
      ]),
    });
    const rpcDefault = makeV2MockRpc({
      txs: {
        [V2_SUBMIT_SIG]: makeStandardSubmitTx({ kind: "submit_work_session", agent: V2_AGENT }),
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: false }),
        [V2_FINALIZE_SIG]: rcdExtensionCreditTx,
      },
      preVerifySignatures: [{ signature: V2_SUBMIT_SIG, slot: 300_000_050, err: null }],
    });
    expect((await verifyV2(realAgentAutoAtt, shillbotProtocol, rpcDefault)).valid).toBe(true);
    const spoofedDefault = await verifyV2(spoofedAdvanceAtt, shillbotProtocol, rpcDefault);
    expect(spoofedDefault.valid).toBe(false);
    if (!spoofedDefault.valid) {
      expect(spoofedDefault.failure_reason).toBe("field_mismatch:agent");
    }
  });

  it("[P1-02c] survives 25 intervening Memo spam txs (and >100 across multiple pages) while still catching real program_id breaks", async () => {
    const att = makeV2Attestation();
    const memoTxs: Record<string, unknown> = {};
    const memoSigs: Array<{ signature: string; slot: number; err: unknown }> = [];
    for (let i = 0; i < 25; i++) {
      const raw = new Uint8Array(64);
      raw[0] = 0x60;
      raw[1] = i;
      const sig = bs58.encode(raw);
      memoSigs.push({ signature: sig, slot: 300_000_200 - i, err: null });
      // Include a Memo tx with "Log truncated" to prove non-program_id spam cannot DoS via logs_truncated either
      memoTxs[sig] = makeMemoTx({
        slot: 300_000_200 - i,
        memoText: `grief-memo-${i}`,
        truncatedLogs: i === 5,
      });
    }

    const rpc25Memos = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        ...memoTxs,
      },
      signatures: memoSigs,
    });
    const memoVerdict = await verifyV2(att, shillbotProtocol, rpc25Memos);
    expect(memoVerdict.valid).toBe(true);
    if (memoVerdict.valid) {
      expect(memoVerdict.checks?.continuity_verified).toBe(true);
    }

    // Now test multi-page pagination (125 Memo txs across 2 pages of 100) -> STILL PASSES!
    const multiPageTxs: Record<string, unknown> = {};
    const multiPageSigs: Array<{ signature: string; slot: number; err: unknown }> = [];
    for (let i = 0; i < 125; i++) {
      const raw = new Uint8Array(64);
      raw[0] = 0x61;
      raw[1] = i;
      const sig = bs58.encode(raw);
      multiPageSigs.push({ signature: sig, slot: 300_000_240 - i, err: null });
      multiPageTxs[sig] = makeMemoTx({ slot: 300_000_240 - i, memoText: `page-memo-${i}` });
    }
    const rpcMultiPage = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        ...multiPageTxs,
      },
      signatures: multiPageSigs,
    });
    expect((await verifyV2(att, shillbotProtocol, rpcMultiPage)).valid).toBe(true);

    // If a real lifecycle-breaking create_task hides BEHIND 125 Memo txs on page 2, we MUST STILL catch it!
    const hiddenSpliceSig = makeSig(0x69);
    const rpcHiddenSplice = makeV2MockRpc({
      txs: {
        [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
        [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        ...multiPageTxs,
        [hiddenSpliceSig]: makeStandardCreateTx({ slot: 300_000_110 }),
      },
      signatures: [
        ...multiPageSigs,
        { signature: hiddenSpliceSig, slot: 300_000_110, err: null },
      ],
    });
    const hiddenSpliceVerdict = await verifyV2(att, shillbotProtocol, rpcHiddenSplice);
    expect(hiddenSpliceVerdict.valid).toBe(false);
    if (!hiddenSpliceVerdict.valid) {
      expect(hiddenSpliceVerdict.failure_reason).toBe("pda_lifecycle_discontinuous");
    }
  });

  it("parses --statement and --artifact in vow-verify CLI args without breaking v1 arg shape", () => {
    expect(
      parseVowVerifyArgs([
        "receipt.json",
        "--statement",
        "Statement.lean",
        "--artifact=proof.ndjson.zst",
        "--json",
      ]),
    ).toEqual({
      ok: true,
      path: "receipt.json",
      expectedNetwork: "mainnet",
      rpcUrlOverride: undefined,
      statementPath: "Statement.lean",
      artifactPath: "proof.ndjson.zst",
    });
    expect(parseVowVerifyArgs(["receipt.json", "--statement"])).toMatchObject({ ok: false });
    expect(parseVowVerifyArgs(["receipt.json", "--artifact"])).toMatchObject({ ok: false });
  });

  describe("Security disclosure e59af038: topLevelIndex, canonical PDA slots & CPI hardening", () => {
    const EVE_CLIENT = makePubkey(0x71);
    const EVE_AGENT = makePubkey(0x72);
    const EVE_CLIENT_STATE_PDA = makePubkey(0x73);
    const EVE_AGENT_STATE_PDA = makePubkey(0x74);
    const EVE_WRAPPER_PROG = makePubkey(0x75);
    const MULTISIG_PDA = makePubkey(0x76);
    const EVE_PDA_SAME_ID = deriveShillbotTaskPda(V2_TASK_ID, EVE_CLIENT, SHILLBOT_PROGRAM_ID);
    const EVE_PDA_OTHER_ID = deriveShillbotTaskPda(999_999n, EVE_CLIENT, SHILLBOT_PROGRAM_ID);
    const EVE_CONTENT_ID_SHA = sha256("gs://shillbot-artifacts/eve-spoof.ndjson.zst");
    const POISON_SIG = makeSig(0x39);
    const POISON_SIG_2 = makeSig(0x3a);

    function encodeTaskExpiredEventLog(taskId: bigint): string {
      const b = new Uint8Array(18);
      b.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskExpired, 0);
      new DataView(b.buffer).setBigUint64(8, taskId, true);
      b[16] = 3;
      b[17] = 10;
      return `Program data: ${Buffer.from(b).toString("base64")}`;
    }

    function encodeEmergencyReturnEventLog(taskIds: bigint[]): string {
      const b = new Uint8Array(12 + taskIds.length * 8);
      b.set(SHILLBOT_EVENT_DISCRIMINATORS.EmergencyReturn, 0);
      const view = new DataView(b.buffer);
      view.setUint32(8, taskIds.length, true);
      taskIds.forEach((id, i) => view.setBigUint64(12 + i * 8, id, true));
      return `Program data: ${Buffer.from(b).toString("base64")}`;
    }

    function makeCpiTx(args: {
      slot: number;
      payer: string;
      outerKeys: Array<{ pubkey: string; isSigner: boolean; isWritable: boolean }>;
      innerProgramId: string;
      innerAccountPubkeys: string[];
      innerData: Uint8Array;
      innerLogs: string[];
      includeInnerInstructions: boolean;
    }) {
      // Include innerProgramId in outerKeys so it is present in resolvedAccountKeys
      const keys = [...args.outerKeys];
      if (!keys.some((k) => k.pubkey === args.innerProgramId)) {
        keys.push({ pubkey: args.innerProgramId, isSigner: false, isWritable: false });
      }
      const wire = serializeUnsignedSolanaTransactionBytes(
        args.payer,
        V2_RECENT_BLOCKHASH,
        [
          {
            programId: EVE_WRAPPER_PROG,
            keys,
            data: Uint8Array.from([0xde, 0xad]),
          },
        ],
        "legacy",
      );
      const parsed = decodeWireSolanaTransaction(wire);
      const keyIdx = (pk: string) => {
        const idx = parsed.resolvedAccountKeys.indexOf(pk);
        if (idx < 0) throw new Error(`Missing key ${pk} in resolvedAccountKeys`);
        return idx;
      };
      const innerInstructions = args.includeInnerInstructions
        ? [
            {
              index: 0,
              instructions: [
                {
                  programIdIndex: keyIdx(args.innerProgramId),
                  accounts: args.innerAccountPubkeys.map(keyIdx),
                  data: bs58.encode(args.innerData),
                  stackHeight: 2,
                },
              ],
            },
          ]
        : undefined;
      return {
        slot: args.slot,
        blockTime: V2_VERIFIED_AT_SECS + 60,
        version: "legacy" as const,
        transaction: [Buffer.from(wire).toString("base64"), "base64"] as [string, "base64"],
        meta: {
          err: null,
          logMessages: [
            `Program ${EVE_WRAPPER_PROG} invoke [1]`,
            `Program ${args.innerProgramId} invoke [2]`,
            ...args.innerLogs,
            `Program ${args.innerProgramId} success`,
            `Program ${EVE_WRAPPER_PROG} success`,
          ],
          loadedAddresses: { writable: [], readonly: [] },
          ...(innerInstructions !== undefined ? { innerInstructions } : {}),
        },
      };
    }

    it("[Attack 1A] ignores attacker create_task / finalize_task (top-level & CPI) with victim PDA in remaining_accounts or colliding task_id", async () => {
      // 1A-i: Eve's create_task with different nonce + VICTIM_PDA in remaining_accounts
      const poisonCreateOther = makeWireTxResponse({
        slot: 300_000_150,
        blockTime: V2_VERIFIED_AT_SECS + 60,
        payer: EVE_CLIENT,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_PDA_OTHER_ID, isSigner: false, isWritable: true },
              { pubkey: EVE_CLIENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: EVE_CLIENT, isSigner: true, isWritable: true },
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: false },
            ],
            data: encodeCreateTaskIxData({
              nonce: 999_999n,
              content_hash: V2_STATEMENT_SHA,
              platform: 10,
              verification_kind: 1,
            }),
          },
        ],
        logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
          encodeTaskCreatedEventLog({ task_id: 999_999n, client: EVE_CLIENT, platform: 10 }),
        ]),
        innerInstructions: [],
      });

      // 1A-ii: Eve's create_task with COLLIDING task_id=42 + VICTIM_PDA in remaining_accounts
      const poisonCreateSameId = makeWireTxResponse({
        slot: 300_000_160,
        blockTime: V2_VERIFIED_AT_SECS + 70,
        payer: EVE_CLIENT,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
              { pubkey: EVE_CLIENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: EVE_CLIENT, isSigner: true, isWritable: true },
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: false },
            ],
            data: encodeCreateTaskIxData({
              nonce: V2_TASK_ID,
              content_hash: V2_STATEMENT_SHA,
              platform: 10,
              verification_kind: 1,
            }),
          },
        ],
        logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
          encodeTaskCreatedEventLog({ task_id: V2_TASK_ID, client: EVE_CLIENT, platform: 10 }),
        ]),
        innerInstructions: [],
      });

      // 1A-iii: Eve's finalize_task with COLLIDING task_id=42 + VICTIM_PDA in remaining_accounts (CPI with innerInstructions)
      const poisonCpiFinalizeSameId = makeCpiTx({
        slot: 300_000_170,
        payer: EVE_CLIENT,
        outerKeys: [
          { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: EVE_AGENT, isSigner: false, isWritable: true },
          { pubkey: EVE_CLIENT, isSigner: true, isWritable: true },
          { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: false },
        ],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [
          EVE_PDA_SAME_ID,
          V2_GLOBAL_STATE_PDA,
          EVE_AGENT,
          EVE_CLIENT,
          V2_TREASURY,
          V2_TASK_PDA,
        ],
        innerData: SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task,
        innerLogs: [
          encodeTaskFinalizedEventLog({
            task_id: V2_TASK_ID,
            agent: EVE_AGENT,
            payment_amount: 9_500_000n,
            fee_amount: 500_000n,
          }),
        ],
        includeInnerInstructions: true,
      });

      const poisonSig3 = makeSig(0x3b);
      const rpc = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [POISON_SIG]: poisonCreateOther,
          [POISON_SIG_2]: poisonCreateSameId,
          [poisonSig3]: poisonCpiFinalizeSameId,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [
          { signature: poisonSig3, slot: 300_000_170, err: null },
          { signature: POISON_SIG_2, slot: 300_000_160, err: null },
          { signature: POISON_SIG, slot: 300_000_150, err: null },
        ],
      });

      const verdict = await verifyV2(makeV2Attestation(), shillbotProtocol, rpc);
      expect(verdict.valid).toBe(true);
    });

    it("[Attack 1B-i] disambiguates bundled multi-ix finalize_task / create_task / submit_work by topLevelIndex", async () => {
      // Bundled finalize_tx: ix[0] = finalize_task(EVE_PDA_SAME_ID, agent=EVE), ix[1] = finalize_task(VICTIM_PDA, agent=V2_AGENT)
      const bundledFinalizeTx = makeWireTxResponse({
        slot: 300_000_250,
        blockTime: V2_FINALIZED_AT_SECS,
        payer: EVE_CLIENT,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_AGENT, isSigner: false, isWritable: true },
              { pubkey: EVE_CLIENT, isSigner: false, isWritable: true },
              { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
            ],
            data: SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task,
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_PAYOUT_TO, isSigner: false, isWritable: true },
              { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
              { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
            ],
            data: SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task,
          },
        ],
        logMessages: [
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskFinalizedEventLog({
              task_id: V2_TASK_ID,
              agent: EVE_AGENT,
              payment_amount: 9_500_000n,
              fee_amount: 500_000n,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskFinalizedEventLog({
              task_id: V2_TASK_ID,
              agent: V2_AGENT,
              payment_amount: 9_500_000n,
              fee_amount: 500_000n,
            }),
          ]),
        ],
      });

      // Also bundle create_task: ix[0] = create_task(EVE_PDA_SAME_ID), ix[1] = create_task(VICTIM_PDA)
      const bundledCreateTx = makeWireTxResponse({
        slot: 300_000_010,
        blockTime: V2_VERIFIED_AT_SECS - 300,
        payer: EVE_CLIENT,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
              { pubkey: EVE_CLIENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: EVE_CLIENT, isSigner: true, isWritable: true },
            ],
            data: encodeCreateTaskIxData({
              nonce: V2_TASK_ID,
              content_hash: "1".repeat(64),
              platform: 11,
              verification_kind: 1,
            }),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_CLIENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_CLIENT, isSigner: true, isWritable: true },
            ],
            data: encodeCreateTaskIxData({
              nonce: V2_TASK_ID,
              content_hash: V2_STATEMENT_SHA,
              platform: 10,
              verification_kind: 1,
            }),
          },
        ],
        logMessages: [
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskCreatedEventLog({ task_id: V2_TASK_ID, client: EVE_CLIENT, platform: 11 }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskCreatedEventLog({ task_id: V2_TASK_ID, client: V2_CLIENT, platform: 10 }),
          ]),
        ],
      });

      const rpc = makeV2MockRpc({
        createTx: bundledCreateTx,
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_FINALIZE_SIG]: bundledFinalizeTx,
        },
      });

      // Honest receipt selects ix[1] (V2_AGENT) and verifies cleanly!
      expect((await verifyV2(makeV2Attestation(), shillbotProtocol, rpc)).valid).toBe(true);

      // Forged receipt claiming EVE_AGENT on VICTIM_PDA MUST fail with field_mismatch:agent!
      const forged = await verifyV2(
        makeV2Attestation({ agent: EVE_AGENT }),
        shillbotProtocol,
        rpc,
      );
      expect(forged.valid).toBe(false);
      if (!forged.valid) {
        expect(forged.failure_reason).toBe("field_mismatch:agent");
      }
    });

    it("[Attack 1B-ii] blocks cross-client bundled verify_tx agent attribution forgery and verifies real submit_work", async () => {
      // ix[0]: submit_work(EVE_PDA_SAME_ID, agent=EVE) + ix[1]: verify_task_attested(VICTIM_PDA)
      const bundledVerifyTx = makeWireTxResponse({
        slot: 300_000_100,
        blockTime: V2_VERIFIED_AT_SECS,
        payer: V2_ATTESTER,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: EVE_AGENT, isSigner: true, isWritable: false },
            ],
            data: encodeSubmitWorkIxData("submit_work"),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
            ],
            data: encodeVerifyIxData("verify_task_attested", 1_000_000n, V2_CERT_DIGEST),
          },
        ],
        logMessages: [
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: EVE_AGENT,
              content_id_hash: EVE_CONTENT_ID_SHA,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskVerifiedEventLog({
              task_id: V2_TASK_ID,
              composite_score: 1_000_000n,
              payment_amount: 9_500_000n,
              fee_amount: 500_000n,
              verification_hash: V2_CERT_DIGEST,
            }),
          ]),
        ],
      });

      const resolveTx = makeWireTxResponse({
        slot: 300_000_250,
        blockTime: V2_FINALIZED_AT_SECS,
        payer: V2_AUTHORITY,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_AUTHORITY, isSigner: true, isWritable: false },
              { pubkey: V2_PAYOUT_TO, isSigner: false, isWritable: true },
              { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
              { pubkey: V2_CHALLENGER, isSigner: false, isWritable: true },
              { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
            ],
            data: encodeResolveChallengeIxData(false),
          },
        ],
        logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
          encodeChallengeResolvedEventLog({
            task_id: V2_TASK_ID,
            challenger_won: false,
            bond_slashed: 0n,
          }),
        ]),
      });

      const rpc = makeV2MockRpc({
        txs: {
          [V2_SUBMIT_SIG]: makeStandardSubmitTx({ agent: V2_AGENT }),
          [V2_VERIFY_SIG]: bundledVerifyTx,
          [V2_FINALIZE_SIG]: resolveTx,
        },
        preVerifySignatures: [{ signature: V2_SUBMIT_SIG, slot: 300_000_050, err: null }],
      });

      // Forged receipt attributing VICTIM_PDA to EVE_AGENT MUST fail with field_mismatch:agent!
      const forgedAtt = makeV2Attestation({
        agent: EVE_AGENT,
        content_id_hash: EVE_CONTENT_ID_SHA,
        state: "resolved_agent_won",
        settlement: {
          state: "resolved_agent_won",
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      const forgedVerdict = await verifyV2(forgedAtt, shillbotProtocol, rpc);
      expect(forgedVerdict.valid).toBe(false);
      if (!forgedVerdict.valid) {
        expect(forgedVerdict.failure_reason).toBe("field_mismatch:agent");
      }

      // Honest receipt for V2_AGENT ignores ix[0], discovers V2_SUBMIT_SIG, and PASSES!
      const honestAtt = makeV2Attestation({
        agent: V2_AGENT,
        content_id_hash: V2_CONTENT_ID_SHA,
        state: "resolved_agent_won",
        settlement: {
          state: "resolved_agent_won",
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect((await verifyV2(honestAtt, shillbotProtocol, rpc)).valid).toBe(true);

      // Valid bundled submit_work_session (5 accounts, signer at slot 4) + verify_task_attested for VICTIM_PDA passes fast-path!
      const bundledSessionVerifyTx = makeWireTxResponse({
        slot: 300_000_100,
        blockTime: V2_VERIFIED_AT_SECS,
        payer: V2_ATTESTER,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: makePubkey(0x2b), isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
            ],
            data: encodeSubmitWorkIxData("submit_work_session"),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
            ],
            data: encodeVerifyIxData("verify_task_attested", 1_000_000n, V2_CERT_DIGEST),
          },
        ],
        logMessages: [
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: V2_AGENT,
              content_id_hash: V2_CONTENT_ID_SHA,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskVerifiedEventLog({
              task_id: V2_TASK_ID,
              composite_score: 1_000_000n,
              payment_amount: 9_500_000n,
              fee_amount: 500_000n,
              verification_hash: V2_CERT_DIGEST,
            }),
          ]),
        ],
      });
      const rpcSessionFastPath = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: bundledSessionVerifyTx,
          [V2_FINALIZE_SIG]: resolveTx,
        },
        preVerifySignatures: [], // no separate submit_tx needed because bundled submit_work_session verified agent!
      });
      expect((await verifyV2(honestAtt, shillbotProtocol, rpcSessionFastPath)).valid).toBe(true);
    });

    it("[Positive controls] fails closed on genuine top-level/CPI expire_task, finalize_task, PDA-multisig emergency_return, and legacy missing innerInstructions", async () => {
      const att = makeV2Attestation();

      // 1. Genuine top-level expire_task(VICTIM_PDA)
      const expireTx = makeWireTxResponse({
        slot: 300_000_180,
        blockTime: V2_VERIFIED_AT_SECS + 100,
        payer: V2_CLIENT,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
            ],
            data: SHILLBOT_INSTRUCTION_DISCRIMINATORS.expire_task,
          },
        ],
        logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
          encodeTaskExpiredEventLog(V2_TASK_ID),
        ]),
        innerInstructions: [],
      });
      const rpcExpire = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_INTERVENING_SIG]: expireTx,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
      });
      expect(await verifyV2(att, shillbotProtocol, rpcExpire)).toMatchObject({
        valid: false,
        failure_reason: "pda_lifecycle_discontinuous",
      });

      // 2. Genuine CPI finalize_task(VICTIM_PDA) with base58 meta.innerInstructions
      const cpiFinalizeVictim = makeCpiTx({
        slot: 300_000_180,
        payer: V2_CLIENT,
        outerKeys: [
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: V2_PAYOUT_TO, isSigner: false, isWritable: true },
          { pubkey: V2_CLIENT, isSigner: true, isWritable: true },
          { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
        ],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [
          V2_TASK_PDA,
          V2_GLOBAL_STATE_PDA,
          V2_PAYOUT_TO,
          V2_CLIENT,
          V2_TREASURY,
        ],
        innerData: SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task,
        innerLogs: [
          encodeTaskFinalizedEventLog({
            task_id: V2_TASK_ID,
            agent: V2_AGENT,
            payment_amount: 9_500_000n,
            fee_amount: 500_000n,
          }),
        ],
        includeInnerInstructions: true,
      });
      const rpcCpiFinalize = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_INTERVENING_SIG]: cpiFinalizeVictim,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
      });
      expect(await verifyV2(att, shillbotProtocol, rpcCpiFinalize)).toMatchObject({
        valid: false,
        failure_reason: "pda_lifecycle_discontinuous",
      });

      // 3. Genuine CPI emergency_return signed by a PDA multisig (NOT a tx-level signer!)
      const cpiEmergencyReturn = makeCpiTx({
        slot: 300_000_180,
        payer: V2_AUTHORITY,
        outerKeys: [
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: MULTISIG_PDA, isSigner: false, isWritable: false }, // PDA signer via invoke_signed!
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
        ],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [V2_GLOBAL_STATE_PDA, MULTISIG_PDA, V2_TASK_PDA, V2_CLIENT],
        innerData: SHILLBOT_INSTRUCTION_DISCRIMINATORS.emergency_return,
        innerLogs: [encodeEmergencyReturnEventLog([V2_TASK_ID])],
        includeInnerInstructions: true,
      });
      const rpcCpiEmergency = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_INTERVENING_SIG]: cpiEmergencyReturn,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
      });
      expect(await verifyV2(att, shillbotProtocol, rpcCpiEmergency)).toMatchObject({
        valid: false,
        failure_reason: "pda_lifecycle_discontinuous",
      });

      // 4. Legacy fixture (meta.innerInstructions === undefined) with depth > 1 breaking event -> fails closed!
      const cpiNoInnerMeta = makeCpiTx({
        slot: 300_000_180,
        payer: V2_CLIENT,
        outerKeys: [
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
        ],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [V2_TASK_PDA, V2_GLOBAL_STATE_PDA],
        innerData: SHILLBOT_INSTRUCTION_DISCRIMINATORS.expire_task,
        innerLogs: [encodeTaskExpiredEventLog(V2_TASK_ID)],
        includeInnerInstructions: false,
      });
      const rpcLegacyCpi = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_INTERVENING_SIG]: cpiNoInnerMeta,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
      });
      expect(await verifyV2(att, shillbotProtocol, rpcLegacyCpi)).toMatchObject({
        valid: false,
        failure_reason: "pda_lifecycle_discontinuous",
      });

      // 5. Legacy fixture (meta.innerInstructions === undefined) with depth > 1 TaskCreated for DIFFERENT client -> allowed; SAME client -> fails closed!
      const cpiTaskCreatedOtherClient = makeCpiTx({
        slot: 300_000_180,
        payer: EVE_CLIENT,
        outerKeys: [
          { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: false },
        ],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [EVE_PDA_SAME_ID, V2_TASK_PDA],
        innerData: SHILLBOT_INSTRUCTION_DISCRIMINATORS.create_task,
        innerLogs: [
          encodeTaskCreatedEventLog({ task_id: V2_TASK_ID, client: EVE_CLIENT, platform: 10 }),
        ],
        includeInnerInstructions: false,
      });
      const rpcLegacyCpiOther = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_INTERVENING_SIG]: cpiTaskCreatedOtherClient,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
      });
      expect((await verifyV2(att, shillbotProtocol, rpcLegacyCpiOther)).valid).toBe(true);

      const cpiTaskCreatedSameClient = makeCpiTx({
        slot: 300_000_180,
        payer: V2_CLIENT,
        outerKeys: [{ pubkey: V2_TASK_PDA, isSigner: false, isWritable: true }],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [V2_TASK_PDA],
        innerData: SHILLBOT_INSTRUCTION_DISCRIMINATORS.create_task,
        innerLogs: [
          encodeTaskCreatedEventLog({ task_id: V2_TASK_ID, client: V2_CLIENT, platform: 10 }),
        ],
        includeInnerInstructions: false,
      });
      const rpcLegacyCpiSame = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_INTERVENING_SIG]: cpiTaskCreatedSameClient,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
      });
      expect(await verifyV2(att, shillbotProtocol, rpcLegacyCpiSame)).toMatchObject({
        valid: false,
        failure_reason: "pda_lifecycle_discontinuous",
      });
    });

    it("[VOW-1] blocks resolved_agent_won agent attribution forgery across TaskReopened (cross-tx, CPI submit, and same-tx multi-ix) while accepting honest Agent B", async () => {
      function encodeTaskReopenedEventLog(args: {
        task_id: bigint;
        prev_agent: string;
        verification_hash: string;
      }): string {
        const b = new Uint8Array(80);
        b.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskReopened, 0);
        new DataView(b.buffer).setBigUint64(8, args.task_id, true);
        b.set(new PublicKey(args.prev_agent).toBytes(), 16);
        b.set(hexToBytes(args.verification_hash), 48);
        return `Program data: ${Buffer.from(b).toString("base64")}`;
      }

      const REOPEN_HASH = "f".repeat(64);
      const SIG_SUBMIT_A = makeSig(0x81);
      const SIG_REOPEN = makeSig(0x82);
      const SIG_SUBMIT_B_CPI = makeSig(0x83);

      const submitATx = makeStandardSubmitTx({
        slot: 300_000_020,
        agent: EVE_AGENT,
        contentIdHash: EVE_CONTENT_ID_SHA,
      });

      const reopenTx = makeWireTxResponse({
        slot: 300_000_040,
        blockTime: V2_VERIFIED_AT_SECS - 200,
        payer: V2_ATTESTER,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
            ],
            data: encodeVerifyIxData("verify_task_attested", 0n, REOPEN_HASH),
          },
        ],
        logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
          encodeTaskReopenedEventLog({
            task_id: V2_TASK_ID,
            prev_agent: EVE_AGENT,
            verification_hash: REOPEN_HASH,
          }),
        ]),
        innerInstructions: [],
      });

      // Honest Agent B submits via smart-wallet CPI (PDA multisig signer, not tx-level signer).
      const submitBCpiTx = makeCpiTx({
        slot: 300_000_060,
        payer: V2_CLIENT,
        outerKeys: [
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
          { pubkey: V2_AGENT, isSigner: false, isWritable: false },
        ],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [V2_TASK_PDA, V2_GLOBAL_STATE_PDA, V2_AGENT_STATE_PDA, V2_AGENT],
        innerData: encodeSubmitWorkIxData("submit_work"),
        innerLogs: [
          encodeWorkSubmittedEventLog({
            task_id: V2_TASK_ID,
            agent: V2_AGENT,
            content_id_hash: V2_CONTENT_ID_SHA,
          }),
        ],
        includeInnerInstructions: true,
      });

      const resolveTx = makeWireTxResponse({
        slot: 300_000_250,
        blockTime: V2_FINALIZED_AT_SECS,
        payer: V2_AUTHORITY,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_CHALLENGE_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_AUTHORITY, isSigner: true, isWritable: false },
              { pubkey: V2_PAYOUT_TO, isSigner: false, isWritable: true },
              { pubkey: V2_CLIENT, isSigner: false, isWritable: true },
              { pubkey: V2_CHALLENGER, isSigner: false, isWritable: true },
              { pubkey: V2_TREASURY, isSigner: false, isWritable: true },
            ],
            data: encodeResolveChallengeIxData(false),
          },
        ],
        logMessages: encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
          encodeChallengeResolvedEventLog({
            task_id: V2_TASK_ID,
            challenger_won: false,
            bond_slashed: 0n,
          }),
        ]),
        innerInstructions: [],
      });

      const rpcCrossTx = makeV2MockRpc({
        txs: {
          [SIG_SUBMIT_A]: submitATx,
          [SIG_REOPEN]: reopenTx,
          [SIG_SUBMIT_B_CPI]: submitBCpiTx,
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: false }),
          [V2_FINALIZE_SIG]: resolveTx,
        },
        preVerifySignatures: [
          { signature: SIG_SUBMIT_B_CPI, slot: 300_000_060, err: null },
          { signature: SIG_REOPEN, slot: 300_000_040, err: null },
          { signature: SIG_SUBMIT_A, slot: 300_000_020, err: null },
        ],
      });

      // 1a. Attacker A forging receipt with explicit pre-reopen submit_tx_signature -> REJECTED!
      const forgedExplicitA = makeV2Attestation({
        agent: EVE_AGENT,
        content_id_hash: EVE_CONTENT_ID_SHA,
        state: "resolved_agent_won",
        settlement: {
          state: "resolved_agent_won",
          create_tx_signature: V2_CREATE_SIG,
          submit_tx_signature: SIG_SUBMIT_A,
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect(await verifyV2(forgedExplicitA, shillbotProtocol, rpcCrossTx)).toMatchObject({
        valid: false,
        failure_reason: "pda_lifecycle_discontinuous",
      });

      // 1b. Attacker A forging receipt with omitted submit_tx_signature -> REJECTED (CPI submit(B) caught)!
      const forgedOmittedA = makeV2Attestation({
        agent: EVE_AGENT,
        content_id_hash: EVE_CONTENT_ID_SHA,
        state: "resolved_agent_won",
        settlement: {
          state: "resolved_agent_won",
          create_tx_signature: V2_CREATE_SIG,
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect(await verifyV2(forgedOmittedA, shillbotProtocol, rpcCrossTx)).toMatchObject({
        valid: false,
        failure_reason: "field_mismatch:agent",
      });

      // 1c. Even if submit(B) were absent and ONLY TaskReopened sat between submit(A) and verify -> REJECTED!
      const rpcOnlyReopen = makeV2MockRpc({
        txs: {
          [SIG_SUBMIT_A]: submitATx,
          [SIG_REOPEN]: reopenTx,
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: false }),
          [V2_FINALIZE_SIG]: resolveTx,
        },
        preVerifySignatures: [
          { signature: SIG_REOPEN, slot: 300_000_040, err: null },
          { signature: SIG_SUBMIT_A, slot: 300_000_020, err: null },
        ],
      });
      expect(await verifyV2(forgedExplicitA, shillbotProtocol, rpcOnlyReopen)).toMatchObject({
        valid: false,
        failure_reason: "pda_lifecycle_discontinuous",
      });

      // 1d. Honest Agent B receipt (explicit CPI submit_tx_signature AND omitted) -> VALID!
      const honestExplicitB = makeV2Attestation({
        agent: V2_AGENT,
        content_id_hash: V2_CONTENT_ID_SHA,
        state: "resolved_agent_won",
        settlement: {
          state: "resolved_agent_won",
          create_tx_signature: V2_CREATE_SIG,
          submit_tx_signature: SIG_SUBMIT_B_CPI,
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect((await verifyV2(honestExplicitB, shillbotProtocol, rpcCrossTx)).valid).toBe(true);

      const honestOmittedB = makeV2Attestation({
        agent: V2_AGENT,
        content_id_hash: V2_CONTENT_ID_SHA,
        state: "resolved_agent_won",
        settlement: {
          state: "resolved_agent_won",
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect((await verifyV2(honestOmittedB, shillbotProtocol, rpcCrossTx)).valid).toBe(true);

      // 2. Same-tx multi-ix `[submit(A), verify(0 -> TaskReopened), submit(B)]` binds strictly to latest submit(B)!
      const multiIxSubmitTx = makeWireTxResponse({
        slot: 300_000_050,
        blockTime: V2_VERIFIED_AT_SECS - 120,
        payer: V2_ATTESTER,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: EVE_AGENT, isSigner: true, isWritable: false },
            ],
            data: encodeSubmitWorkIxData("submit_work"),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
            ],
            data: encodeVerifyIxData("verify_task_attested", 0n, REOPEN_HASH),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_AGENT, isSigner: true, isWritable: false },
            ],
            data: encodeSubmitWorkIxData("submit_work"),
          },
        ],
        logMessages: [
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: EVE_AGENT,
              content_id_hash: EVE_CONTENT_ID_SHA,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskReopenedEventLog({
              task_id: V2_TASK_ID,
              prev_agent: EVE_AGENT,
              verification_hash: REOPEN_HASH,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: V2_AGENT,
              content_id_hash: V2_CONTENT_ID_SHA,
            }),
          ]),
        ],
        innerInstructions: [],
      });

      const rpcMultiIx = makeV2MockRpc({
        txs: {
          [V2_SUBMIT_SIG]: multiIxSubmitTx,
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: false }),
          [V2_FINALIZE_SIG]: resolveTx,
        },
        preVerifySignatures: [{ signature: V2_SUBMIT_SIG, slot: 300_000_050, err: null }],
      });

      // Attacker A claiming multiIxSubmitTx -> REJECTED with field_mismatch:agent!
      expect(
        await verifyV2(
          {
            ...forgedExplicitA,
            settlement: { ...forgedExplicitA.settlement, submit_tx_signature: V2_SUBMIT_SIG },
          },
          shillbotProtocol,
          rpcMultiIx,
        ),
      ).toMatchObject({ valid: false, failure_reason: "field_mismatch:agent" });
      // Honest Agent B -> VALID!
      expect(
        (
          await verifyV2(
            {
              ...honestExplicitB,
              settlement: { ...honestExplicitB.settlement, submit_tx_signature: V2_SUBMIT_SIG },
            },
            shillbotProtocol,
            rpcMultiIx,
          )
        ).valid,
      ).toBe(true);

      // 3. Same-tx `[submit(A), verify(0 -> TaskReopened)]` (reopen at end with no later submit) -> REJECTED!
      const submitThenReopenTx = makeWireTxResponse({
        slot: 300_000_050,
        blockTime: V2_VERIFIED_AT_SECS - 120,
        payer: V2_ATTESTER,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: EVE_AGENT, isSigner: true, isWritable: false },
            ],
            data: encodeSubmitWorkIxData("submit_work"),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
            ],
            data: encodeVerifyIxData("verify_task_attested", 0n, REOPEN_HASH),
          },
        ],
        logMessages: [
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: EVE_AGENT,
              content_id_hash: EVE_CONTENT_ID_SHA,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskReopenedEventLog({
              task_id: V2_TASK_ID,
              prev_agent: EVE_AGENT,
              verification_hash: REOPEN_HASH,
            }),
          ]),
        ],
        innerInstructions: [],
      });
      const rpcSubmitThenReopen = makeV2MockRpc({
        txs: {
          [V2_SUBMIT_SIG]: submitThenReopenTx,
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: false }),
          [V2_FINALIZE_SIG]: resolveTx,
        },
        preVerifySignatures: [{ signature: V2_SUBMIT_SIG, slot: 300_000_050, err: null }],
      });
      expect(
        await verifyV2(
          {
            ...forgedExplicitA,
            settlement: { ...forgedExplicitA.settlement, submit_tx_signature: V2_SUBMIT_SIG },
          },
          shillbotProtocol,
          rpcSubmitThenReopen,
        ),
      ).toMatchObject({ valid: false, failure_reason: "pda_lifecycle_discontinuous" });

      // 4. TaskReopened BETWEEN verify_tx and finalize_tx breaks post-verify continuity!
      const rpcPostVerifyReopen = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [SIG_REOPEN]: reopenTx,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: SIG_REOPEN, slot: 300_000_180, err: null }],
      });
      expect(await verifyV2(makeV2Attestation(), shillbotProtocol, rpcPostVerifyReopen)).toMatchObject(
        { valid: false, failure_reason: "pda_lifecycle_discontinuous" },
      );

      // 5. Same-tx bundled verify_tx `[submit(A), verify(0 -> TaskReopened), submit(B), verify(MAX)]`
      //    reverse-scans verify_task* and binds strictly to post-reopen submit(B)!
      const bundledReopenVerifyTx = makeWireTxResponse({
        slot: 300_000_100,
        blockTime: V2_VERIFIED_AT_SECS,
        payer: V2_ATTESTER,
        instructions: [
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: EVE_AGENT, isSigner: true, isWritable: false },
            ],
            data: encodeSubmitWorkIxData("submit_work"),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
              { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
            ],
            data: encodeVerifyIxData("verify_task_attested", 0n, REOPEN_HASH),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_AGENT, isSigner: true, isWritable: false },
            ],
            data: encodeSubmitWorkIxData("submit_work"),
          },
          {
            programId: SHILLBOT_PROGRAM_ID,
            keys: [
              { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
              { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
              { pubkey: V2_ATTESTER, isSigner: true, isWritable: false },
            ],
            data: encodeVerifyIxData("verify_task_attested", 1_000_000n, V2_CERT_DIGEST),
          },
        ],
        logMessages: [
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: EVE_AGENT,
              content_id_hash: EVE_CONTENT_ID_SHA,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskReopenedEventLog({
              task_id: V2_TASK_ID,
              prev_agent: EVE_AGENT,
              verification_hash: REOPEN_HASH,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: V2_AGENT,
              content_id_hash: V2_CONTENT_ID_SHA,
            }),
          ]),
          ...encodeProgramFrame(SHILLBOT_PROGRAM_ID, [
            encodeTaskVerifiedEventLog({
              task_id: V2_TASK_ID,
              composite_score: 1_000_000n,
              payment_amount: 9_500_000n,
              fee_amount: 500_000n,
              verification_hash: V2_CERT_DIGEST,
            }),
          ]),
        ],
        innerInstructions: [],
      });
      const rpcBundledVerifyReopen = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: bundledReopenVerifyTx,
          [V2_FINALIZE_SIG]: resolveTx,
        },
        preVerifySignatures: [],
      });
      expect(await verifyV2(forgedOmittedA, shillbotProtocol, rpcBundledVerifyReopen)).toMatchObject(
        { valid: false, failure_reason: "field_mismatch:agent" },
      );
      expect((await verifyV2(honestOmittedB, shillbotProtocol, rpcBundledVerifyReopen)).valid).toBe(
        true,
      );
    });

    it("[VOW-2] survives 550 intervening Memo spam txs (skips failed txs) and defeats stripped-innerInstructions read-only expire_task spoof", async () => {
      const att = makeV2Attestation();

      // 1. 550 Memo spam txs + 50 failed txs between verify_tx and finalize_tx -> PASSES under default 20-page cap!
      const spamTxs: Record<string, unknown> = {};
      const spamSigs: Array<{ signature: string; slot: number; err: unknown }> = [];
      let failedTxFetched = 0;
      for (let i = 0; i < 600; i++) {
        const raw = new Uint8Array(64);
        raw[0] = 0x91;
        raw[1] = (i >> 8) & 0xff;
        raw[2] = i & 0xff;
        const sig = bs58.encode(raw);
        if (i % 12 === 0) {
          // Failed tx: MUST NOT even trigger getTransaction!
          spamSigs.push({
            signature: sig,
            slot: 300_000_240,
            err: { InstructionError: [0, 1] },
          });
        } else {
          spamSigs.push({ signature: sig, slot: 300_000_240, err: null });
          spamTxs[sig] = makeMemoTx({ slot: 300_000_240, memoText: `spam-${i}` });
        }
      }

      const baseSpamRpc = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
          ...spamTxs,
        },
        signatures: spamSigs,
      });
      const origGetTx = baseSpamRpc.getTransaction!.bind(baseSpamRpc);
      const monitoredSpamRpc: VowRpcConnection = {
        ...baseSpamRpc,
        async getTransaction(sig, opts) {
          const info = spamSigs.find((s) => s.signature === sig);
          if (info && info.err !== null) {
            failedTxFetched += 1;
          }
          return origGetTx(sig, opts);
        },
      };

      const spamVerdict = await verifyV2(att, shillbotProtocol, monitoredSpamRpc);
      expect(spamVerdict.valid).toBe(true);
      expect(failedTxFetched).toBe(0);

      // 2. Stripped meta.innerInstructions (undefined) attacker CPI expire_task(EVE_PDA_SAME_ID)
      //    with VICTIM_TASK_PDA passed as a read-only remaining_account -> MUST NOT DoS victim!
      const strippedReadonlyExpireSpoof = makeCpiTx({
        slot: 300_000_180,
        payer: EVE_CLIENT,
        outerKeys: [
          { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
          { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
          { pubkey: EVE_CLIENT, isSigner: true, isWritable: true },
          { pubkey: V2_TASK_PDA, isSigner: false, isWritable: false }, // read-only remaining_account!
        ],
        innerProgramId: SHILLBOT_PROGRAM_ID,
        innerAccountPubkeys: [EVE_PDA_SAME_ID, V2_GLOBAL_STATE_PDA, EVE_CLIENT, V2_TASK_PDA],
        innerData: SHILLBOT_INSTRUCTION_DISCRIMINATORS.expire_task,
        innerLogs: [encodeTaskExpiredEventLog(V2_TASK_ID)],
        includeInnerInstructions: false,
      });
      const rpcSpoof = makeV2MockRpc({
        txs: {
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: true }),
          [V2_INTERVENING_SIG]: strippedReadonlyExpireSpoof,
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        signatures: [{ signature: V2_INTERVENING_SIG, slot: 300_000_180, err: null }],
      });
      expect((await verifyV2(att, shillbotProtocol, rpcSpoof)).valid).toBe(true);
    });

    it("[VOW-3] detects CPI submit_work on finalized attestations and enforces content_id_hash (including multi-CPI ordinal disambiguation)", async () => {
      const SIG_CPI_SUBMIT = makeSig(0x88);
      // Wrapper program performs TWO CPI submit_work calls inside topLevelIndex=0:
      // CPI #0 targets EVE_PDA_SAME_ID (agent=EVE, hash=EVE_CONTENT_ID_SHA),
      // CPI #1 targets V2_TASK_PDA (agent=V2_AGENT, hash=V2_CONTENT_ID_SHA).
      const multiCpiOuterKeys = [
        { pubkey: EVE_PDA_SAME_ID, isSigner: false, isWritable: true },
        { pubkey: V2_TASK_PDA, isSigner: false, isWritable: true },
        { pubkey: V2_GLOBAL_STATE_PDA, isSigner: false, isWritable: false },
        { pubkey: EVE_AGENT_STATE_PDA, isSigner: false, isWritable: true },
        { pubkey: V2_AGENT_STATE_PDA, isSigner: false, isWritable: true },
        { pubkey: EVE_AGENT, isSigner: false, isWritable: false },
        { pubkey: V2_AGENT, isSigner: false, isWritable: false },
        { pubkey: SHILLBOT_PROGRAM_ID, isSigner: false, isWritable: false },
      ];
      const wire = serializeUnsignedSolanaTransactionBytes(
        V2_CLIENT,
        V2_RECENT_BLOCKHASH,
        [
          {
            programId: EVE_WRAPPER_PROG,
            keys: multiCpiOuterKeys,
            data: Uint8Array.from([0xca, 0xfe]),
          },
        ],
        "legacy",
      );
      const parsed = decodeWireSolanaTransaction(wire);
      const keyIdx = (pk: string) => parsed.resolvedAccountKeys.indexOf(pk);
      const multiCpiSubmitTx = {
        slot: 300_000_050,
        blockTime: V2_VERIFIED_AT_SECS - 120,
        version: "legacy" as const,
        transaction: [Buffer.from(wire).toString("base64"), "base64"] as [string, "base64"],
        meta: {
          err: null,
          logMessages: [
            `Program ${EVE_WRAPPER_PROG} invoke [1]`,
            `Program ${SHILLBOT_PROGRAM_ID} invoke [2]`,
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: EVE_AGENT,
              content_id_hash: EVE_CONTENT_ID_SHA,
            }),
            `Program ${SHILLBOT_PROGRAM_ID} success`,
            `Program ${SHILLBOT_PROGRAM_ID} invoke [2]`,
            encodeWorkSubmittedEventLog({
              task_id: V2_TASK_ID,
              agent: V2_AGENT,
              content_id_hash: V2_CONTENT_ID_SHA,
            }),
            `Program ${SHILLBOT_PROGRAM_ID} success`,
            `Program ${EVE_WRAPPER_PROG} success`,
          ],
          loadedAddresses: { writable: [], readonly: [] },
          innerInstructions: [
            {
              index: 0,
              instructions: [
                {
                  programIdIndex: keyIdx(SHILLBOT_PROGRAM_ID),
                  accounts: [
                    EVE_PDA_SAME_ID,
                    V2_GLOBAL_STATE_PDA,
                    EVE_AGENT_STATE_PDA,
                    EVE_AGENT,
                  ].map(keyIdx),
                  data: bs58.encode(encodeSubmitWorkIxData("submit_work")),
                  stackHeight: 2,
                },
                {
                  programIdIndex: keyIdx(SHILLBOT_PROGRAM_ID),
                  accounts: [
                    V2_TASK_PDA,
                    V2_GLOBAL_STATE_PDA,
                    V2_AGENT_STATE_PDA,
                    V2_AGENT,
                  ].map(keyIdx),
                  data: bs58.encode(encodeSubmitWorkIxData("submit_work")),
                  stackHeight: 2,
                },
              ],
            },
          ],
        },
      };

      const rpcCpiFinalized = makeV2MockRpc({
        txs: {
          [SIG_CPI_SUBMIT]: multiCpiSubmitTx,
          [V2_VERIFY_SIG]: makeStandardVerifyTx({ m2WorkSubmitted: false }),
          [V2_FINALIZE_SIG]: makeStandardFinalizeTx(),
        },
        preVerifySignatures: [{ signature: SIG_CPI_SUBMIT, slot: 300_000_050, err: null }],
      });

      // Forged content_id_hash on finalized receipt MUST fail closed even when submit_work was via CPI!
      const forgedHashAtt = makeV2Attestation({
        content_id_hash: EVE_CONTENT_ID_SHA,
        state: "finalized",
        settlement: {
          state: "finalized",
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect(await verifyV2(forgedHashAtt, shillbotProtocol, rpcCpiFinalized)).toMatchObject({
        valid: false,
        failure_reason: "field_mismatch:content_id_hash",
      });

      // Honest finalized receipt matching CPI #1's V2_CONTENT_ID_SHA -> VALID!
      const honestAtt = makeV2Attestation({
        content_id_hash: V2_CONTENT_ID_SHA,
        state: "finalized",
        settlement: {
          state: "finalized",
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect((await verifyV2(honestAtt, shillbotProtocol, rpcCpiFinalized)).valid).toBe(true);
    });

    it("[GHSA-vh8h parity] rejects Extension vow/v1 statement-forgery and rejects non-Task account_kind on finalized vow/v2", async () => {
      // 1. Real devnet Extension PDA bytes (106 bytes): TypeScript verifyVow MUST fail closed
      //    and never verify unanchored content_hash / --statement or bypass score_max!
      const EXTENSION_REGISTRY_PROGRAM_ID = "H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j";
      const realExtBytes = Buffer.from(
        "jbd+KhftCwWoRiwGfwms/EriH89VTKrVNRnA02kf0yLikuVftJPCQ5azt3iMmNnp+2hGXMiDkChIC/TXJfvXpZ6D8YT57eObAEBLTAAAAAAAyR4fagAAAAD/AAAAAAAAAAAAAAAAAAAAAA==",
        "base64",
      );
      const forgedStatement = new TextEncoder().encode("theorem forged : True := trivial");
      const forgedStmtHash = sha256(forgedStatement);

      const extAttestation: AasV1Attestation = {
        version: "vow/v1",
        network: "devnet",
        program_id: EXTENSION_REGISTRY_PROGRAM_ID,
        account: "4gAYnHAChB6PMroRa6Rv7C2MTkf86R2f6qqe6kbWwvSZ",
        account_kind: "Extension",
        task_id: "0",
        client: "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
        agent: "B9H6dLnZNrYa6Gkho8TsKo7nRKgpuK7SSYBbHNC4qiY2",
        state: "active",
        platform: 0,
        composite_score: "5000000",
        score_max: "5000000",
        verified_at: new Date(1_780_424_393 * 1000).toISOString().replace(".000Z", "Z"),
        verification_hash: "0".repeat(64),
        content_hash: forgedStmtHash,
        content_id_hash: "0".repeat(64),
        oracle_feed: null,
      };
      const extRpc: VowRpcConnection = {
        rpcEndpoint: "mock://devnet-ext",
        async getGenesisHash() {
          return "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
        },
        async getAccountInfo() {
          return {
            owner: EXTENSION_REGISTRY_PROGRAM_ID,
            data: new Uint8Array(realExtBytes),
          };
        },
      };

      const v1ExtVerdict = await verifyVow(extAttestation as unknown as Record<string, unknown>, {
        network: "devnet",
        connection: extRpc,
        statementBytes: forgedStatement,
      });
      expect(v1ExtVerdict.valid).toBe(false);

      // Even if score_max is set to 1_000_000 and program_id is pinned to Shillbot, Extension fails closed!
      const v1ExtScoreVerdict = await verifyVow(
        {
          ...extAttestation,
          program_id: SHILLBOT_PROGRAM_ID,
          composite_score: "1000000",
          score_max: "1000000",
        },
        {
          network: "devnet",
          connection: {
            ...extRpc,
            async getAccountInfo() {
              return { owner: SHILLBOT_PROGRAM_ID, data: new Uint8Array(realExtBytes) };
            },
          },
          statementBytes: forgedStatement,
        },
      );
      expect(v1ExtScoreVerdict.valid).toBe(false);
      if (!v1ExtScoreVerdict.valid) {
        expect(v1ExtScoreVerdict.failure_reason).toBe(
          'schema_invalid:decodeShillbotTask only handles account_kind="Task", got "Extension"',
        );
      }

      // 2. Finalized vow/v2 receipt with mutated account_kind: "Extension" MUST fail closed offline!
      const spoofedV2Kind = makeV2Attestation({
        account_kind: "Extension",
        state: "finalized",
        settlement: {
          state: "finalized",
          verify_tx_signature: V2_VERIFY_SIG,
          finalize_tx_signature: V2_FINALIZE_SIG,
          payment_amount: "9500000",
          fee_amount: "500000",
          finalized_at: V2_FINALIZED_AT_ISO,
        },
      });
      expect(verifyV2Offline(spoofedV2Kind, shillbotProtocol)).toMatchObject({
        ok: false,
        reason: "field_mismatch:account_kind",
      });
    });
  });
});
