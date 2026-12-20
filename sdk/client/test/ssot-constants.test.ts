import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  COORDINATION_GAME_PROGRAM_ID,
  SHILLBOT_PROGRAM_ID,
} from "../src/contracts/index.js";
import { COORDINATION_GAME_DEPLOYMENTS } from "../src/coordination-game/chains.js";
import {
  COORDINATION_GAME_TOURNAMENT_ID,
  REVEAL_TIMEOUT_SLOTS,
} from "../src/coordination-game/protocol.js";
import { CoordinationGameSolanaClient } from "../src/coordination-game/solana.js";
import { PLATFORM_CONSTANTS } from "../src/generated/platform-constants.js";
import {
  ALLOWED_API_DTYPES,
  ALLOWED_LATENT_DTYPES,
  ALLOWED_LATENT_LAYOUTS,
  ALLOWED_SAFETENSORS_DTYPES,
  DEFAULT_MAX_LAYER_L2_NORM,
  DTYPE_BYTE_WIDTHS,
  MAX_KV_SLOTS,
  MAX_LATENT_PACKET_BYTES as GENERATED_MAX_LATENT_PACKET_BYTES,
  MAX_SAFETENSORS_HEADER_BYTES,
  MAX_SAFETENSORS_HEADER_PADDING_BYTES,
  MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES,
  MAX_SAFETENSORS_METADATA_BYTES,
  MAX_SAFETENSORS_METADATA_KEYS,
  MIN_LATENT_PACKET_BYTES,
  SAFETENSORS_HEADER_PREFIX_BYTES,
  SWARM_COMMS_CONTRACT,
  SWARM_COMMS_CONTRACT_VERSION,
} from "../src/generated/swarm-comms-contract.js";
import {
  MAX_LATENT_PACKET_BYTES,
  SAFETENSORS_HEADER_MAX_BYTES,
  SWARM_COMMS_CONTRACT as COMMS_REEXPORTED_CONTRACT,
} from "../src/inbox/comms.js";
import { DEFAULT_MULTIPLAYER_BASE_URL } from "../src/multiplayer/api.js";
import { DEFAULT_SHILLBOT_BASE_URL } from "../src/shillbot/api.js";
import {
  EXTENSION_CREDIT_PROGRAM_ID,
  EXTENSION_REGISTRY_PROGRAM_ID,
} from "../src/shillbot/index.js";
import { MAX_SCORE } from "../src/shillbot/payout-oracle.js";
import {
  EXTENSION_CREDIT_PROGRAM_ID_STR,
  EXTENSION_REGISTRY_PROGRAM_ID_STR,
} from "../src/shillbot/types.js";
import { DEFAULT_SHORTS_BASE_URL } from "../src/shorts/api.js";
import {
  SHILLBOT_SCORE_MAX,
  SHILLBOT_VOW_PROGRAM_ID,
} from "../src/vow/decoders/shillbot.js";
import { DEFAULT_SCORE_MAX } from "../src/vow/verify.js";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(TEST_DIR, "../../..");

describe("SSOT generated constants parity", () => {
  it("keeps COORDINATION_GAME_TOURNAMENT_ID and REVEAL_TIMEOUT_SLOTS aligned with PLATFORM_CONSTANTS.protocol", () => {
    expect(COORDINATION_GAME_TOURNAMENT_ID).toBe(3n);
    expect(COORDINATION_GAME_TOURNAMENT_ID).toBe(
      BigInt(PLATFORM_CONSTANTS.protocol.active_tournament_mainnet),
    );
    expect(REVEAL_TIMEOUT_SLOTS).toBe(14_400n);
    expect(REVEAL_TIMEOUT_SLOTS).toBe(
      BigInt(PLATFORM_CONSTANTS.protocol.reveal_timeout_slots),
    );

    const solClient = new CoordinationGameSolanaClient({
      rpcUrl: "https://api.mainnet-beta.solana.com",
    });
    expect(solClient.tournamentId).toBe(3n);
  });

  it("matches policies/platform-constants.json verbatim including the protocol block", () => {
    const raw = JSON.parse(
      readFileSync(resolve(REPO_ROOT, "policies/platform-constants.json"), "utf8"),
    );
    expect(PLATFORM_CONSTANTS).toEqual(raw);
    expect(PLATFORM_CONSTANTS.protocol.active_tournament_mainnet).toBe(3);
    expect(PLATFORM_CONSTANTS.protocol.active_tournament_devnet).toBe(1003);
    expect(PLATFORM_CONSTANTS.protocol.max_score).toBe(1_000_000);
    expect(PLATFORM_CONSTANTS.protocol.long_poll_max_wait_ms).toBe(15_000);
    expect(PLATFORM_CONSTANTS.protocol.max_body_bytes).toBe(4096);
    expect(PLATFORM_CONSTANTS.protocol.page_max).toBe(50);
  });

  it("matches policies/swarm-comms-contract.json verbatim and stays wired to comms.ts exports", () => {
    const raw = JSON.parse(
      readFileSync(resolve(REPO_ROOT, "policies/swarm-comms-contract.json"), "utf8"),
    );
    const { $comment: _comment, ...expectedContract } = raw;

    expect(SWARM_COMMS_CONTRACT).toEqual(expectedContract);
    expect(COMMS_REEXPORTED_CONTRACT).toBe(SWARM_COMMS_CONTRACT);
    expect(SWARM_COMMS_CONTRACT_VERSION).toBe(raw.version);
    expect(ALLOWED_API_DTYPES).toEqual(raw.allowed_api_dtypes);
    expect(ALLOWED_SAFETENSORS_DTYPES).toEqual(raw.allowed_safetensors_dtypes);
    expect(ALLOWED_LATENT_DTYPES).toEqual(raw.allowed_safetensors_dtypes);
    expect(DTYPE_BYTE_WIDTHS).toEqual(raw.dtype_byte_widths);
    expect(ALLOWED_LATENT_LAYOUTS).toEqual(raw.allowed_layouts);
    expect(MIN_LATENT_PACKET_BYTES).toBe(raw.min_latent_packet_bytes);
    expect(GENERATED_MAX_LATENT_PACKET_BYTES).toBe(raw.max_latent_packet_bytes);
    expect(MAX_LATENT_PACKET_BYTES).toBe(raw.max_latent_packet_bytes);
    expect(SAFETENSORS_HEADER_PREFIX_BYTES).toBe(raw.safetensors_header_prefix_bytes);
    expect(SAFETENSORS_HEADER_MAX_BYTES).toBe(raw.safetensors_header_prefix_bytes);
    expect(MAX_SAFETENSORS_HEADER_BYTES).toBe(raw.max_safetensors_header_bytes);
    expect(MAX_SAFETENSORS_METADATA_KEYS).toBe(raw.max_safetensors_metadata_keys);
    expect(MAX_SAFETENSORS_METADATA_BYTES).toBe(raw.max_safetensors_metadata_bytes);
    expect(MAX_SAFETENSORS_HEADER_PADDING_BYTES).toBe(
      raw.max_safetensors_header_padding_bytes,
    );
    expect(MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES).toBe(
      raw.max_safetensors_header_padding_strict_bytes,
    );
    expect(MAX_KV_SLOTS).toBe(raw.max_kv_slots);
    expect(DEFAULT_MAX_LAYER_L2_NORM).toBe(raw.default_max_layer_l2_norm);
  });

  it("wires SDK default hosts, program IDs, and score limits onto PLATFORM_CONSTANTS", () => {
    expect(DEFAULT_SHILLBOT_BASE_URL).toBe(PLATFORM_CONSTANTS.hosts.shillbot_api);
    expect(DEFAULT_SHORTS_BASE_URL).toBe(PLATFORM_CONSTANTS.hosts.shillbot_api);
    expect(DEFAULT_MULTIPLAYER_BASE_URL).toBe(PLATFORM_CONSTANTS.hosts.game_api);

    expect(COORDINATION_GAME_PROGRAM_ID.toBase58()).toBe(
      PLATFORM_CONSTANTS.programs.coordination_game_sol,
    );
    expect(SHILLBOT_PROGRAM_ID.toBase58()).toBe(
      PLATFORM_CONSTANTS.programs.shillbot_sol,
    );
    expect(EXTENSION_CREDIT_PROGRAM_ID.toBase58()).toBe(
      PLATFORM_CONSTANTS.programs.extension_credit_sol,
    );
    expect(EXTENSION_REGISTRY_PROGRAM_ID.toBase58()).toBe(
      PLATFORM_CONSTANTS.programs.extension_registry_sol,
    );
    expect(EXTENSION_CREDIT_PROGRAM_ID_STR).toBe(
      PLATFORM_CONSTANTS.programs.extension_credit_sol,
    );
    expect(EXTENSION_REGISTRY_PROGRAM_ID_STR).toBe(
      PLATFORM_CONSTANTS.programs.extension_registry_sol,
    );
    expect(SHILLBOT_VOW_PROGRAM_ID).toBe(PLATFORM_CONSTANTS.programs.shillbot_sol);
    expect(
      COORDINATION_GAME_DEPLOYMENTS["solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"]
        .coordinationGame,
    ).toBe(PLATFORM_CONSTANTS.programs.coordination_game_sol);

    expect(MAX_SCORE).toBe(PLATFORM_CONSTANTS.protocol.max_score);
    expect(SHILLBOT_SCORE_MAX).toBe(BigInt(PLATFORM_CONSTANTS.protocol.max_score));
    expect(DEFAULT_SCORE_MAX).toBe(BigInt(PLATFORM_CONSTANTS.protocol.max_score));
  });

  it("keeps SWARM_CODEMODE_DTS CodeModeCallerLimits properties in sync with OpenAPI CodeModeCallerLimits", async () => {
    const { SWARM_CODEMODE_DTS } = await import("../src/generated/codemode-dts.js");
    const openapi = JSON.parse(
      readFileSync(resolve(REPO_ROOT, "services/mcp-server/openapi.merged.json"), "utf8"),
    );
    const props = Object.keys(
      openapi.components?.schemas?.CodeModeCallerLimits?.properties ?? {},
    );
    expect(props.length).toBeGreaterThanOrEqual(13);
    for (const key of props) {
      expect(
        SWARM_CODEMODE_DTS,
        `SWARM_CODEMODE_DTS missing CodeModeCallerLimits property '${key}'`,
      ).toContain(key);
    }
    expect(SWARM_CODEMODE_DTS).not.toContain("batch_rpm");
    expect(SWARM_CODEMODE_DTS).not.toContain("max_reputation_subcalls");

    const codemodeSrc = readFileSync(
      resolve(REPO_ROOT, "sdk/client/src/codemode/index.ts"),
      "utf8",
    );
    expect(codemodeSrc).not.toContain("batch_rpm");
    expect(codemodeSrc).toContain('from "../generated/openapi.js"');

    const { CODE_MODE_TIER_QUOTAS } = await import("../src/codemode/index.js");
    const rustCodeMode = readFileSync(
      resolve(REPO_ROOT, "services/mcp-server/src/code_mode.rs"),
      "utf8",
    );
    expect(rustCodeMode).toContain("batch_ip_ceiling_per_min: Some(120)");
    expect(CODE_MODE_TIER_QUOTAS.wallet_verified.batchIpBound).toBe(true);
    expect(CODE_MODE_TIER_QUOTAS.wallet_verified.batchIpCeilingRpm).toBe(120);
  });
});
