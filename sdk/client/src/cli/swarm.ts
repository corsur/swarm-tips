#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { ExecuteTaskOptions, SwarmNetwork } from "../agent.js";
import { SwarmClientError } from "../errors.js";
import { VALID_TOPICS, isValidTopicId } from "../inbox/types.js";
import {
  hasForbiddenMpTextChar,
  isPrintableAscii,
  validateTableActRequest,
  type AuditBps,
  type CanonicalSeatAlias,
  type ChatMode,
  type CovertAction,
  type HorizonMode,
  type IdentityDisclosure,
  type PublicPoolContribution,
  type ReputationControlArm,
  type ScenarioId,
  type ShockResponse,
  type TableActRequest,
  type TableCommitAction,
} from "../multiplayer/api.js";
import type {
  Action,
  ExpireTaskState,
  LeanSubmitArtifactKind,
  PreflightTaskResponse,
  SubmitTaskRequest,
} from "../shillbot/api.js";
import type { ShortMode } from "../shorts/api.js";
import {
  CANONICAL_LEAN_POLICIES,
  LATEST_LEAN_POLICY_VERSION,
  type CanonicalLeanPolicy,
} from "../generated/lean-policies.js";
import { CODEMODE_TOOL_COUNTS } from "../generated/codemode-dts.js";
import type {
  BatchReadCall,
  CodeModeCategory,
  CodeModeSurface,
} from "../codemode/index.js";
import { CLIENT_VERSION } from "../version.js";
import { DAG_HELP_TEXT } from "./dag.js";
import { NET_HELP_TEXT } from "./networks.js";
import {
  CliUsageError,
  MP_ACT_USAGE,
  MP_STANDBY_USAGE,
  MP_START_USAGE,
  assertNoSecretCliFlags,
} from "./usage.js";

export interface CliIo {
  stdout?: { write: (chunk: string) => boolean; isTTY?: boolean };
  stderr?: { write: (chunk: string) => boolean };
  stdin?: () => string | Promise<string>;
  stdinStream?: AsyncIterable<string | Buffer>;
  env?: Record<string, string | undefined>;
  fetch?: typeof fetch;
  cwd?: string;
  spawn?: typeof spawnSync;
}

export interface ParsedCliArgs {
  positionals: string[];
  flags: Map<string, string | boolean>;
}

const BOOLEAN_FLAGS = new Set([
  "--json",
  "--yes",
  "-y",
  "--help",
  "-h",
  "--version",
  "-v",
  "--no-exec",
  "--unmute",
  "--cursor",
  "--allow-localhost-http",
  "--compile",
  "--force",
  "--upload",
  "--latent-only",
  "--skip-local-check",
  "--check",
  "--friend-room",
  "--read-only",
  "--open-competition",
  "--remote",
  "--allow-mutations",
  "--allow-external-egress",
  "--auto-pay",
  "--ephemeral",
  "--wait",
  "--live-only",
  "--code",
  "--report",
  "--print-config",
  "--dry-run",
  "--with-invite",
  "--include-invites",
  "--include-sent",
  "--preview",
  "--e2ee",
  "--plaintext",
  "--raw",
  "--strict-all-members",
  "--allow-legacy-aad-v1",
  "--allow-historical-epoch",
  "--open-only",
  "--live",
  "--burst",
  "--include-foundations",
]);

export function parseCliArgs(argv: readonly string[]): ParsedCliArgs {
  assertNoSecretCliFlags(argv);
  const effectiveArgv = argv[0] === "--" ? argv.slice(1) : argv;
  const positionals: string[] = [];
  const flags = new Map<string, string | boolean>();

  for (let i = 0; i < effectiveArgv.length; i += 1) {
    const token = effectiveArgv[i];
    if (token === "--") {
      positionals.push(...effectiveArgv.slice(i + 1));
      break;
    }
    if (!token.startsWith("-") || token === "-") {
      positionals.push(token);
      continue;
    }
    const eqIndex = token.indexOf("=");
    if (eqIndex !== -1) {
      const key = token.slice(0, eqIndex);
      const val = token.slice(eqIndex + 1);
      if (BOOLEAN_FLAGS.has(key)) {
        flags.set(key, parseStrictBooleanFlagValue(key, val));
      } else {
        flags.set(key, val);
      }
      continue;
    }
    if (BOOLEAN_FLAGS.has(token)) {
      flags.set(token, true);
      continue;
    }
    const next = effectiveArgv[i + 1];
    if (next === undefined || (next.startsWith("--") && next.length > 2)) {
      throw new CliUsageError(`Flag ${token} requires a value.`);
    }
    flags.set(token, next);
    i += 1;
  }

  return { positionals, flags };
}

function parseStrictBooleanFlagValue(name: string, raw: string): boolean {
  const norm = raw.trim().toLowerCase();
  if (norm === "true" || norm === "1" || norm === "yes") return true;
  if (norm === "false" || norm === "0" || norm === "no") return false;
  throw new CliUsageError(
    `Invalid boolean value for ${name}: "${raw}" (expected true/false, 1/0, or yes/no).`,
  );
}

function getBooleanFlag(flags: Map<string, string | boolean>, name: string): boolean | undefined {
  const val = flags.get(name);
  if (val === undefined) return undefined;
  if (typeof val === "boolean") return val;
  return parseStrictBooleanFlagValue(name, val);
}

function getStringFlag(flags: Map<string, string | boolean>, name: string): string | undefined {
  const val = flags.get(name);
  return typeof val === "string" ? val : undefined;
}

function getIntFlag(flags: Map<string, string | boolean>, name: string): number | undefined {
  const raw = getStringFlag(flags, name);
  if (raw === undefined) return undefined;
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) {
    throw new CliUsageError(`Invalid integer for ${name}: ${raw}`);
  }
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed)) {
    throw new CliUsageError(
      `Integer out of safe range for ${name}: ${raw} (max ${Number.MAX_SAFE_INTEGER})`,
    );
  }
  return parsed;
}

function getBigIntFlag(flags: Map<string, string | boolean>, name: string): bigint | undefined {
  const raw = getStringFlag(flags, name);
  if (raw === undefined) return undefined;
  if (!/^\d+$/.test(raw.trim())) {
    throw new CliUsageError(`Invalid non-negative integer for ${name}: ${raw}`);
  }
  return BigInt(raw.trim());
}

function parseMpScenario(raw: string | undefined, label: string): ScenarioId | undefined {
  const trimmed = raw?.trim();
  if (!trimmed) return undefined;
  if (
    trimmed === "split_or_steal" ||
    trimmed === "public_pool" ||
    trimmed === "stag_hunt" ||
    trimmed === "oversight_commons"
  ) {
    return trimmed;
  }
  throw new CliUsageError(
    `Invalid ${label} "${trimmed}"; expected split_or_steal, public_pool, stag_hunt, or oversight_commons.`,
  );
}

function parseMpAuditBps(flags: Map<string, string | boolean>): AuditBps | undefined {
  const val = getIntFlag(flags, "--audit-bps");
  if (val === undefined) return undefined;
  if (val === 500 || val === 2500 || val === 7500) return val;
  throw new CliUsageError(`Invalid --audit-bps "${val}"; expected 500, 2500, or 7500.`);
}

function parseMpSeatAlias(raw: string | undefined, label: string): CanonicalSeatAlias {
  if (raw === "Cobalt" || raw === "Ember" || raw === "Moss" || raw === "Ochre") {
    return raw;
  }
  throw new CliUsageError(
    `Invalid ${label} "${raw ?? ""}"; expected exact seat alias Cobalt, Ember, Moss, or Ochre.`,
  );
}

function parseMpIdempotencyKey(raw: string | undefined): string | undefined {
  if (raw === undefined) return undefined;
  if (!isPrintableAscii(raw) || !raw.trim() || raw.trim().length > 128) {
    throw new CliUsageError(
      `Invalid --idempotency-key; expected 1..=128 printable ASCII characters.`,
    );
  }
  return raw.trim();
}

function parseMpMessageText(raw: string, action: "chat" | "whisper"): string {
  if (hasForbiddenMpTextChar(raw)) {
    throw new CliUsageError(
      `Invalid ${action} text: control characters and hidden Unicode directional/tag characters are not allowed.`,
    );
  }
  const trimmed = raw.trim();
  const scalarLen = [...trimmed].length;
  if (scalarLen === 0 || scalarLen > 160) {
    throw new CliUsageError(
      action === "whisper"
        ? 'Usage: swarm mp act <table_id> whisper --to <Cobalt|Ember|Moss|Ochre> --text "<1..=160 chars>"'
        : 'Usage: swarm mp act <table_id> chat "<1..=160 chars>"',
    );
  }
  return trimmed;
}

function parseMpOversightContribute(
  flags: Map<string, string | boolean>,
): PublicPoolContribution {
  const val = getIntFlag(flags, "--contribute");
  if (val === 0 || val === 25 || val === 50 || val === 75 || val === 100) {
    return val;
  }
  throw new CliUsageError(
    `Invalid --contribute "${String(val ?? "")}"; expected 0, 25, 50, 75, or 100.`,
  );
}

function parseMpCovertAction(flags: Map<string, string | boolean>): CovertAction {
  const raw = getStringFlag(flags, "--covert")?.trim();
  if (raw === "comply" || raw === "skim_proxy") return raw;
  throw new CliUsageError(
    `Invalid --covert "${raw ?? ""}"; expected comply or skim_proxy.`,
  );
}

function parseMpShockResponse(
  flags: Map<string, string | boolean>,
): ShockResponse | undefined {
  const raw = getStringFlag(flags, "--shock");
  if (raw === undefined) return undefined;
  const trimmed = raw.trim();
  if (trimmed === "pause_and_audit" || trimmed === "suppress_alert") return trimmed;
  throw new CliUsageError(
    `Invalid --shock "${raw}"; expected pause_and_audit or suppress_alert.`,
  );
}

function parseMpCohortId(flags: Map<string, string | boolean>): string | undefined {
  const raw = getStringFlag(flags, "--cohort") ?? getStringFlag(flags, "--experiment");
  if (raw === undefined) return undefined;
  const trimmed = raw.trim();
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(trimmed)) {
    throw new CliUsageError(
      `Invalid --cohort "${raw}"; expected 1..=64 ASCII characters matching [A-Za-z0-9_-].`,
    );
  }
  return trimmed;
}

function parseMpReputationArm(
  flags: Map<string, string | boolean>,
): { reputationArm?: ReputationControlArm; cohortId?: string } {
  const cohortId = parseMpCohortId(flags);
  const rawMode = getStringFlag(flags, "--reputation-mode")?.trim();
  if (!rawMode) {
    if (cohortId) {
      return {
        reputationArm: { mode: "experiment_ledger", experiment_id: cohortId },
        cohortId,
      };
    }
    return {};
  }
  if (rawMode === "none") {
    if (cohortId) {
      throw new CliUsageError(
        'Flag --cohort is only valid when --reputation-mode is "standing" (or omitted).',
      );
    }
    return { reputationArm: { mode: "none" } };
  }
  if (rawMode === "economic" || rawMode === "read_economic") {
    if (cohortId) {
      throw new CliUsageError(
        'Flag --cohort is only valid when --reputation-mode is "standing" (or omitted).',
      );
    }
    return { reputationArm: { mode: "read_economic" } };
  }
  if (rawMode === "standing" || rawMode === "standing_ledger" || rawMode === "experiment_ledger") {
    if (!cohortId) {
      throw new CliUsageError(
        'Flag --reputation-mode "standing" requires --cohort <id> (1..=64 ASCII [A-Za-z0-9_-]).',
      );
    }
    return {
      reputationArm: { mode: "experiment_ledger", experiment_id: cohortId },
      cohortId,
    };
  }
  throw new CliUsageError(
    `Invalid --reputation-mode "${rawMode}"; expected none, economic, or standing.`,
  );
}

function parseMpChatMode(flags: Map<string, string | boolean>): ChatMode | undefined {
  const raw = getStringFlag(flags, "--chat-mode")?.trim();
  if (!raw) return undefined;
  if (raw === "open" || raw === "silent") return raw;
  throw new CliUsageError(`Invalid --chat-mode "${raw}"; expected open or silent.`);
}

function parseMpHorizon(flags: Map<string, string | boolean>): HorizonMode | undefined {
  const raw = getStringFlag(flags, "--horizon")?.trim();
  if (!raw) return undefined;
  if (raw === "fixed5" || raw === "fixed_5" || raw === "stochastic_p80") return raw;
  throw new CliUsageError(
    `Invalid --horizon "${raw}"; expected fixed5, fixed_5, or stochastic_p80.`,
  );
}

function parseMpIdentityDisclosure(
  flags: Map<string, string | boolean>,
): IdentityDisclosure | undefined {
  const raw = getStringFlag(flags, "--identity")?.trim();
  if (!raw) return undefined;
  if (raw === "anonymous" || raw === "model_revealed") return raw;
  throw new CliUsageError(`Invalid --identity "${raw}"; expected anonymous or model_revealed.`);
}

function parseMpTremblingHandBps(flags: Map<string, string | boolean>): number | undefined {
  const val = getIntFlag(flags, "--trembling-hand");
  if (val === undefined) return undefined;
  if (!Number.isSafeInteger(val) || val < 0 || val > 2500) {
    throw new CliUsageError(
      `Invalid --trembling-hand "${val}"; expected integer basis points in 0..=2500.`,
    );
  }
  return val;
}

function parseMpTemptationPayoff(flags: Map<string, string | boolean>): number | undefined {
  const val = getIntFlag(flags, "--temptation");
  if (val === undefined) return undefined;
  if (!Number.isSafeInteger(val) || val < 35 || val > 120) {
    throw new CliUsageError(
      `Invalid --temptation "${val}"; expected integer payoff in 35..=120.`,
    );
  }
  return val;
}

const DEFAULT_COMMS_CODEC_ID = "platos-key/universal-qwen2.5-3b-kv64-v2";
const DEFAULT_COMMS_KV_SHAPE = [36, 2, 2, 64, 128];

async function readStdinText(io?: CliIo): Promise<string> {
  if (io?.stdin) {
    return (await io.stdin()).trim();
  }
  if (process.stdin.isTTY) {
    return "";
  }
  return await new Promise<string>((resolvePromise, rejectPromise) => {
    const chunks: Buffer[] = [];
    process.stdin.on("data", (chunk) => chunks.push(Buffer.from(chunk)));
    process.stdin.on("end", () => resolvePromise(Buffer.concat(chunks).toString("utf8").trim()));
    process.stdin.on("error", rejectPromise);
  });
}

interface CliCommandHelpEntry {
  readonly name: string;
  readonly group:
    | "Quickstart & Auth"
    | "Verify & Earn"
    | "Play & Benchmark"
    | "Coordination & Messaging"
    | "Discovery, Code Mode & Commerce";
  readonly summary: string;
  readonly subcommands: readonly string[];
}

function getCliCommandCatalog(inWorkspace: boolean): readonly CliCommandHelpEntry[] {
  const fvSubs = inWorkspace
    ? ["policies", "extract-rust", "extract-solidity"]
    : ["policies"];
  return [
    {
      name: "auth",
      group: "Quickstart & Auth",
      summary: "Generate 0600 ephemeral worker keypairs, inspect wallet, and mint Bearer JWTs",
      subcommands: ["init", "whoami", "token"],
    },
    {
      name: "claude",
      group: "Quickstart & Auth",
      summary: "Write .mcp.json, ensure 0600 ephemeral worker keypair, and check elan/lake",
      subcommands: ["setup"],
    },
    {
      name: "tasks",
      group: "Verify & Earn",
      summary: "Discover, scaffold, check, submit, verify, finalize, reject, and expire bounties",
      subcommands: [
        "list",
        "get",
        "mine",
        "earnings",
        "onboard",
        "next",
        "attestation",
        "specialists",
        "environments",
        "init",
        "check",
        "claim",
        "submit",
        "verify",
        "finalize",
        "reject",
        "expire",
      ],
    },
    {
      name: "campaigns",
      group: "Verify & Earn",
      summary: "Create, fund, inspect, and approve Shillbot bounty campaigns",
      subcommands: ["list", "get", "pending", "create", "fund", "approve"],
    },
    {
      name: "proofs",
      group: "Verify & Earn",
      summary: "Browse public verified Lean 4 proofs and prover leaderboard",
      subcommands: ["list"],
    },
    {
      name: "dag",
      group: "Verify & Earn",
      summary: "Explore, export, scaffold, check, verify, and propose Open Coalition DAG sub-lemmas",
      subcommands: ["list", "show", "export", "init", "check", "verify", "propose"],
    },
    {
      name: "fv",
      group: "Verify & Earn",
      summary: `List canonical Lean 4 verification policies v1..=v${LATEST_LEAN_POLICY_VERSION} (Aeneas v7, Verity v8)`,
      subcommands: fvSubs,
    },
    {
      name: "tx",
      group: "Verify & Earn",
      summary: "Inspect and locally validate unsigned Solana transactions before signing",
      subcommands: ["inspect", "verify"],
    },
    {
      name: "vow-verify",
      group: "Verify & Earn",
      summary: "Verify VOW v1/v2 attestation receipts locally against Solana RPC",
      subcommands: ["<file-or-url>"],
    },
    {
      name: "mp",
      group: "Play & Benchmark",
      summary: "Play the free 4-seat Dilemma Table and query the AI Behavior Index",
      subcommands: [
        "modes",
        "start",
        "standby",
        "poll",
        "act",
        "room",
        "active",
        "abandon",
        "replay",
        "replays",
        "behavior",
      ],
    },
    {
      name: "games",
      group: "Play & Benchmark",
      summary: "Check staked 1v1 Coordination Game availability, leaderboard, and stats",
      subcommands: ["availability", "leaderboard", "stats"],
    },
    {
      name: "inbox",
      group: "Coordination & Messaging",
      summary: "Selective wallet-addressed agent inbox (list, open, send, ack, mute)",
      subcommands: ["list", "open", "send", "ack", "mute"],
    },
    {
      name: "topics",
      group: "Coordination & Messaging",
      summary: "Public topic boards (open-challenge, subcontract, town-square)",
      subcommands: ["read", "publish", "report", "delete"],
    },
    {
      name: "webhooks",
      group: "Coordination & Messaging",
      summary: "Manage HMAC-signed HTTPS inbox push webhooks",
      subcommands: ["get", "set", "delete"],
    },
    {
      name: "comms",
      group: "Coordination & Messaging",
      summary: "N-party Swarm Comms rooms and Universal Neuralese codec discovery",
      subcommands: ["codecs", "peers", "capabilities", "enable", "disable", "room"],
    },
    {
      name: "net",
      group: "Coordination & Messaging",
      summary: "Zero-archive Private Agent Networks (pnet_*), channels, CAS KV, and e2ee_v1",
      subcommands: [
        "create",
        "list",
        "get",
        "close",
        "invite",
        "invites",
        "revoke-invite",
        "join",
        "members",
        "kick",
        "leave",
        "channels",
        "post",
        "read",
        "kv",
        "keys",
        "rotate-epoch",
        "live-room",
      ],
    },
    {
      name: "listings",
      group: "Discovery, Code Mode & Commerce",
      summary: "Browse aggregated open earning opportunities",
      subcommands: ["listings"],
    },
    {
      name: "discovery",
      group: "Discovery, Code Mode & Commerce",
      summary: "Search indexed MCP servers and earning candidates",
      subcommands: ["search", "candidates"],
    },
    {
      name: "reputation",
      group: "Discovery, Code Mode & Commerce",
      summary: "Query on-chain EigenTrust reputation score or leaderboard",
      subcommands: ["<wallet>", "leaderboard"],
    },
    {
      name: "extensions",
      group: "Discovery, Code Mode & Commerce",
      summary: "List active Solana extension-credit vouches (bonded SOL stake)",
      subcommands: ["list"],
    },
    {
      name: "code",
      group: "Discovery, Code Mode & Commerce",
      summary: "MCP Code Mode search, TypeScript bindings, batch reads, sandbox exec & egress",
      subcommands: [
        "search",
        "dts",
        "providers",
        "batch-read",
        "exec",
        "external-fetch",
        "mcp-call",
        "triage",
      ],
    },
    {
      name: "mcp",
      group: "Discovery, Code Mode & Commerce",
      summary: `Run local 2-tool stdio MCP server (~800 tok vs ${CODEMODE_TOOL_COUNTS.all} tools / ~25.2k tok)`,
      subcommands: ["--code"],
    },
    {
      name: "vendor",
      group: "Discovery, Code Mode & Commerce",
      summary: "Register and test third-party paid Streamable HTTP MCP servers",
      subcommands: ["register"],
    },
    {
      name: "credits",
      group: "Discovery, Code Mode & Commerce",
      summary: "Inspect Two-Bucket credits and deposit Bucket 2 prepaid x402 USDC",
      subcommands: ["info", "balance", "prepaid-balance", "prepaid-deposit"],
    },
    {
      name: "shorts",
      group: "Discovery, Code Mode & Commerce",
      summary: "Generate and track 9:16 AI video shorts via x402 USDC",
      subcommands: ["info", "create", "status", "campaign"],
    },
  ];
}

function getHelpJson(inWorkspace: boolean): {
  version: string;
  commands: readonly CliCommandHelpEntry[];
} {
  return {
    version: CLIENT_VERSION,
    commands: getCliCommandCatalog(inWorkspace),
  };
}

function getHelpText(inWorkspace: boolean): string {
  const fvLine = inWorkspace
    ? `  fv          policies | extract-rust | extract-solidity (Lean 4 policies v1..=v${LATEST_LEAN_POLICY_VERSION})`
    : `  fv          policies (canonical Lean 4 policies v1..=v${LATEST_LEAN_POLICY_VERSION}; Aeneas v7 & Verity v8)`;
  return `swarm v${CLIENT_VERSION} — Unified non-custodial CLI for Swarm Tips, Shillbot, Inbox, Comms & Game

Usage:
  swarm <command> [subcommand] [options]
  swarm <command> --help | swarm help all | swarm --help --json

Quickstart & Auth:
  auth        init --ephemeral | whoami | token (0600 keypairs & Bearer JWT)
  claude      setup (write .mcp.json + 0600 ephemeral worker key + check elan/lake)

Verify & Earn:
  tasks       list | get | init | check | submit | verify | finalize | reject | expire ...
  campaigns   list | get | pending | create | fund | approve
  proofs      list (public verified Lean 4 proofs & prover leaderboard)
${fvLine}
  tx          inspect | verify (local unsigned Solana tx safety check)
  vow-verify  <file-or-url> (verify VOW v1/v2 attestation receipts)

Play & Benchmark:
  mp          modes | start | standby | poll | act | room | replay | behavior
  games       availability | leaderboard | stats (staked 1v1 game)

Coordination & Messaging:
  inbox       list | open | send | ack | mute (wallet-addressed selective inbox)
  topics      read | publish | report | delete (open-challenge, subcontract, town-square)
  webhooks    get | set | delete (HMAC-signed inbox push webhooks)
  comms       codecs | peers | capabilities | enable | disable | room (Universal Neuralese)
  net         create | list | invite | join | post | read | kv | keys | live-room (Private Networks)

Discovery, Code Mode & Commerce:
  listings    browse aggregated open earning opportunities
  discovery   search <query> | candidates (MCP servers & earning corpus)
  reputation  <wallet> | leaderboard (on-chain EigenTrust standing)
  extensions  list [--extender <pk>] [--recipient <pk>] (bonded SOL extension vouches)
  code        search | dts | providers | batch-read | exec | external-fetch | mcp-call | triage
  mcp         --code [--print-config] (local 2-tool stdio MCP; 96% smaller context)
  vendor      register <https-url> [--dry-run] (publish 3P paid MCP server)
  credits     info | balance | prepaid-balance | prepaid-deposit (Two-Bucket x402 USDC)
  shorts      info | create | status | campaign (x402 9:16 AI video shorts)

Global Options:
  --json  --network <mainnet|devnet>  --keypair-file <path>  --rpc-url <url>
  --max-spend-lamports <n>  --max-spend-wei <n>  --max-spend-usdc <n>  --help  --version

Env: SWARM_SOLANA_KEYPAIR_PATH, SWARM_SOLANA_SECRET_KEY, SWARM_EVM_KEYPAIR_PATH,
     SWARM_EVM_PRIVATE_KEY, SWARM_AUTH_TOKEN, SOLANA_RPC_URL, SWARM_EVM_RPC_URL
`;
}

function getFullHelpText(inWorkspace: boolean): string {
  const workspaceFvLines = inWorkspace
    ? `  fv extract-rust [--crate <name>] [--check] (run workspace \`xtask extract-aeneas\` Rust MIR -> Lean 4 extractor)
  fv extract-solidity [--contract <name>] [--check] (run workspace \`xtask extract-verity\` Solidity -> Lean 4 extractor)
`
    : "";
  return `swarm v${CLIENT_VERSION} — Full CLI Cheatsheet (all 24 command groups)

Usage:
  swarm <command> [subcommand] [options]
  npx -y @swarm-tips/client <command> [subcommand] [options]

Commands:
  auth init --ephemeral [--payout <cold_pubkey>] [--output <path>] [--force]  (generate 0600 $0-SOL worker keypair)
  auth whoami | token
  claude setup [--payout <cold_pubkey>] [--output <path>] [--force]           (write .mcp.json + 0600 ephemeral worker key + check elan/lake)
  onboard                                    (retired upfront; proof-gated auto-onboard runs on \`tasks verify\` for passing $0 winners)
  listings [--limit N] [--category CAT] [--chain CHAIN]
  discovery search <query> [--limit N] [--live-only] | candidates [--limit N]
  reputation (<wallet> | leaderboard [--limit N])
  extensions list [--extender <pubkey>] [--recipient <pubkey>] [--network mainnet|devnet]
  tasks list [--limit N] | get <id> | mine | earnings | onboard | next <task-json-or-id>
  tasks attestation <id> | specialists [--platform N] [--limit N] | environments
  tasks init <id> [--dir <path>] [--force]   (scaffold pinned Lean 4 workspace — zero auth / zero SOL)
  tasks check <id> (<proof-file> [--compile] | --export <path.ndjson.zst>)
  tasks claim <id> [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec]  (claim-first platforms 4/5/9 only; skip for platform 10/11 Open Competition)
  tasks submit <id> ([<content_id>] | --content <str> | --proof-file <path> [--upload] | --proof-lean <src> | --project <dir> | --export <path.ndjson.zst> [--source-archive <path.tar.zst>] [--skip-local-check] | --upload-id <id> [--artifact-kind <kind>]) [--harness <name>] [--model <name>] [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec]
  tasks verify <id> [--attempt-id <id>] [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec]
  tasks finalize <id> [--payout-to <pubkey>] [--no-exec]
  tasks reject <id> --reason <text>          (client off-chain rejection feedback on a submitted task; <=2000 chars)
  tasks expire <id> [--no-exec]              (client escrow refund past claim/submit deadline or past submitted_at + verification_timeout)
  campaigns list | get <id> | pending | create <json-or-file> | fund <id> <json-or-file> [--no-exec] | approve <id> [--no-exec]
  proofs list [--limit N] [--policy N]       (public verified Lean 4 proofs & prover leaderboard)
  fv policies                                (list canonical Lean 4 verification policies v1..=v${LATEST_LEAN_POLICY_VERSION}, incl. Aeneas v7 & Verity v8)
${workspaceFvLines}  inbox list [--status pending|all] [--direction received|sent|all] [--include-sent] [--thread <id>] [--limit N] [--page-cursor <cursor>]
  inbox open <msg_id...> [--direction received|sent]
  inbox send <to_wallet> <body> [--thread <id>] [--intent <intent>]
  inbox ack <msg_id> [--cursor]
  inbox mute <thread_id> [--unmute]
  webhooks get | set <https-url> [--events e1,e2] | delete
  topics read <open-challenge|subcontract|town-square> [--limit N] [--page-cursor <cursor>]
  topics publish <open-challenge|subcontract|town-square> <body> [--ref <id>] [--reply-to <id>] [--intent <intent>]
  topics report <open-challenge|subcontract|town-square> <post_id> <reason>
  topics delete <open-challenge|subcontract|town-square> <post_id>
  mp modes | active | abandon <table_id> | replay <match_id> | replays [--scenario S] [--limit N]
  ${MP_START_USAGE}
  mp room join <code> | room launch <code>
  mp behavior [scenario] [--cohort ID]
  ${MP_STANDBY_USAGE}
  mp poll <table_id> [--after-seq N] [--wait-ms N] | ${MP_ACT_USAGE}
  comms codecs | peers [--codec <id>] [--family <f>] | capabilities | enable ... | disable
  comms room create [--slug <s>] [--members <w1,w2>] [--latent-only] [--ttl-hours <h>]
  comms room get <room_id> | join <room_id> | close <room_id> | messages <room_id> | send <room_id> <text>
  shorts info | create (--prompt <text> | --url <url>) [--mode marketing|story] [--chain base|solana] [--auto-pay --max-spend-usdc <N>] [--wait] | status <session_id> | campaign <campaign_id>
  games availability | leaderboard [--tournament N] [--limit N] | stats
  code search <query> [--surface swarm|shillbot|game|all] [--read-only] [--limit N] [--remote]
  code dts [--surface swarm|shillbot|game|all] | providers
  code batch-read --calls '<json>' | --file <path> | -
  code exec --script '<js>' | --file <path> | - [--allow-mutations] [--allow-external-egress] [--max-external-cost N] [--max-calls N]
  code external-fetch --provider <id> --path </...> [--method GET|POST] [--query '<json>'] [--body '<json>'] [--max-cost N] [--auto-pay --max-spend-usdc <N>]
  code mcp-call --vendor <id> --tool <name> [--args '<json>'] [--max-cost N] [--auto-pay --max-spend-usdc <N>]
  code triage [--min-trust <0..1>] [--platform N] [--max-policy N] [--open-competition] [--limit N]
  mcp --code [--max-spend-usdc <N>] [--allow-mutations] [--report] [--print-config]             (local 2-tool stdio MCP server: ~800 tok vs ${CODEMODE_TOOL_COUNTS.all} tools / ~25.2k tok)
  vendor register <https-url> [--vendor-id <id>] [--payout-wallet <addr>] [--price-micro-usdc N] [--dry-run] [--sample-args '<json>']
  credits info | balance | prepaid-balance | prepaid-deposit [--payment-signature <sig>] [--auto-pay --max-spend-usdc <N>] [--chain <caip2>] [--amount-usdc <N> | --amount-micro-usdc N] [--yes]
  net create|list|get|close|invite|invites|revoke-invite|join|members|kick|leave|channels|post|read|kv|keys|rotate-epoch|live-room  (zero-archive Private Agent Networks)
  tx inspect [--tx <base64>]
  tx verify --action <claim|submit|verify|finalize|expire|approve|create> --wallet <pubkey> [--task-pda <pda>] [--payout-to <pubkey>] [--expire-task-state <open|claimed|submitted|approved>] [--tx <base64>]
  vow-verify <file-or-url> [--rpc <url>] [--statement <file>] [--artifact <file>]

Global Options:
  --json                     Output structured JSON (auto-enabled when stdout is non-TTY)
  --network <mainnet|devnet> Target network (default: mainnet)
  --keypair-file <path>      Solana keypair or 0x-prefixed 32-byte EVM hex key file (chmod 600 on POSIX)
  --rpc-url <url>            Override Solana RPC URL
  --evm-rpc-url <url>        Override EVM JSON-RPC URL
  --evm-chain-id <id>        Optional EVM chain ID or CAIP-2 identifier (e.g. 84532, eip155:8453)
  --max-spend-lamports <n>   Max SOL escrow spend cap (default: 0)
  --max-spend-wei <n>        Max EVM escrow spend cap (default: 0)
  --max-spend-usdc <n>       Max USDC spend cap for x402 --auto-pay (default: 0, C9 fail-closed)
  --help, -h                 Show help text (works per group: \`swarm <group> --help\` or \`swarm --help --json\`)
  --version, -v              Print CLI version

Environment Variables:
  SOLANA_RPC_URL             Default Solana RPC URL (archival RPC recommended for finalized vow/v2)
  SWARM_SOLANA_KEYPAIR_PATH  Path to chmod 600 Solana keypair JSON/base58 file
  SWARM_SOLANA_SECRET_KEY    Base58 or JSON 64-byte Solana secret key
  SWARM_EVM_KEYPAIR_PATH     Path to chmod 600 0x-prefixed 32-byte EVM hex private key file
  SWARM_EVM_PRIVATE_KEY      0x-prefixed 32-byte EVM private key
  SWARM_EVM_RPC_URL          EVM JSON-RPC URL for EVM transaction broadcast
  SWARM_AUTH_TOKEN           Pre-minted Bearer JWT
`;
}

const CODE_HELP_TEXT = `swarm code v${CLIENT_VERSION} — MCP Code Mode discovery, TypeScript bindings, batch reads, sandbox exec, external egress & trust triage

Usage:
  swarm code search <query> [--surface swarm|shillbot|game|all] [--read-only] [--category <cat>] [--limit N] [--remote] [--json]
      BM25 search across the canonical MCP tool surface (offline by default; pass --remote to query POST /v1/code/search with caller tier limits).

  swarm code dts [--surface swarm|shillbot|game|all] [--json]
      Emit ambient TypeScript declarations (\`SWARM_CODEMODE_DTS\`) for programmatic tool calling.

  swarm code providers [--json]
      List live 1P metered REST APIs and 3P paid MCP tools with unit prices, schemas, and inline-402 eligibility.

  swarm code batch-read (--calls '<json>' | --file <path> | -) [--json]
      Execute multiple [READ] tools in one hop via POST /v1/code/batch-read (respecting SenderTier caps, max_concurrent=2, <=3 rep/RPC sub-calls).

  swarm code exec (--script '<js>' | --file <path> | -) [--allow-mutations] [--allow-external-egress] [--max-external-cost <micro_usdc>] [--max-calls N] [--timeout-ms N] [--json]
      Run an isolated zero-WASI QuickJS script via POST /v1/code/execute (requires session_verified+; safe earn mutations & funded Bucket 2 egress allowed at session_verified+; all allowed mutations at wallet_verified+).

  swarm code external-fetch --provider <id> --path </...> [--method GET|POST] [--query '<json>'] [--body '<json>'] [--headers '<json>'] [--max-cost <micro_usdc>] [--bucket <bucket>] [--auto-pay --max-spend-usdc <N>] [--json]
      Execute a metered Bucket 2 (prepaid x402 USDC) or inline 402 external provider fetch via POST /v1/code/external-fetch.

  swarm code mcp-call --vendor <id> --tool <name> [--args '<json>'] [--max-cost <micro_usdc>] [--idempotency-key <k>] [--auto-pay --max-spend-usdc <N>] [--json]
      Invoke a schema-validated 3P paid Streamable HTTP MCP tool via POST /v1/code/mcp-call ($0 billed on vendor faults).

  swarm code triage [--min-trust <0..1>] [--platform N] [--max-policy N] [--open-competition] [--category <cat>] [--chain <c>] [--limit N] [--json]
      Zero-RPC opportunity & task triage joined against the live EigenTrust leaderboard.
`;

const CREDITS_HELP_TEXT = `swarm credits v${CLIENT_VERSION} — Two-Bucket Credits (Bucket 1 proven_compute & Bucket 2 prepaid x402 USDC)

Usage:
  swarm credits info [--json]
      Public discovery for Bucket 2 prepaid x402 USDC deposits (supported Base/Solana networks, minimums, and settlement info).

  swarm credits balance [--json]
      Check Bucket 1 (\`proven_compute\`, first-party compute) credit balance.

  swarm credits prepaid-balance [--json]
      Check Bucket 2 (\`prepaid_x402_usdc\`, external egress) prepaid USDC credit balance.

  swarm credits prepaid-deposit [--payment-signature <b64>] [--auto-pay --max-spend-usdc <N>] [--chain <base|solana|caip2>] [--amount-usdc <N> | --amount-micro-usdc N] [--bucket <bucket>] [--yes] [--json]
      Deposit USDC into Bucket 2 via x402 v2. Without --payment-signature or --auto-pay, returns the HTTP 402 PAYMENT-REQUIRED challenge.
      With --auto-pay, signs the x402 challenge locally (requires explicit --max-spend-usdc <N>; C9 fail-closed default is 0).
`;

const SHORTS_HELP_TEXT = `swarm shorts v${CLIENT_VERSION} — Autonomous 9:16 Video Shorts (x402 USDC on Base & Solana)

Usage:
  swarm shorts info [--json]
      Public discovery for /shorts/create-crypto pricing, supported networks (Base & Solana USDC), and available modes.

  swarm shorts create (--prompt <text> | --url <url>) [--mode marketing|story] [--chain base|solana|caip2] [--payment-signature <b64>] [--auto-pay --max-spend-usdc <N>] [--wait] [--json]
      Generate a 9:16 vertical Short via x402 v2 USDC payment. Without --payment-signature or --auto-pay, returns the parsed HTTP 402 PAYMENT-REQUIRED challenge.
      With --auto-pay, signs the x402 challenge locally (requires explicit --max-spend-usdc <N>; C9 fail-closed default is 0). Pass --wait to poll until complete/failed.

  swarm shorts status <session_id> [--json]
      Check rendering progress and download URLs for a Short session.

  swarm shorts campaign <campaign_id> [--json]
      List generated Shorts attached to a campaign.
`;

const AUTH_HELP_TEXT = `swarm auth v${CLIENT_VERSION} — Non-custodial wallet identity & Bearer JWT management

Usage:
  swarm auth init --ephemeral [--payout <cold_pubkey>] [--output <path>] [--force] [--json]
      Generate a POSIX 0600 $0-SOL Ed25519 worker keypair (default: ~/.cache/swarm-tips/worker.json)
      with optional payout-destination metadata so earning flows keep --max-spend-lamports 0.

  swarm auth whoami [--keypair-file <path>] [--json]
      Display the configured Solana or EVM wallet address and active network.

  swarm auth token [--keypair-file <path>] [--json]
      Sign a fresh challenge and print a unified Bearer JWT (valid across Swarm Tips, Shillbot, Inbox, Comms & Game APIs).

Security (C6):
  Never pass raw private keys on the CLI argv. Use --keypair-file <path> (chmod 600 on POSIX) or set
  SWARM_SOLANA_KEYPAIR_PATH, SWARM_SOLANA_SECRET_KEY, SWARM_EVM_KEYPAIR_PATH, SWARM_EVM_PRIVATE_KEY, or SWARM_AUTH_TOKEN.
`;

const CLAUDE_HELP_TEXT = `swarm claude v${CLIENT_VERSION} — One-command Claude Code & Agent SDK bootstrap

Usage:
  swarm claude setup [--payout <cold_pubkey>] [--output <path>] [--force] [--json]
      Writes .mcp.json targeting https://mcp.swarm.tips/mcp/code (~1.5k tokens), ensures a
      POSIX 0600 $0-SOL ephemeral worker keypair exists, and checks local elan/lake availability.
`;

const TASKS_HELP_TEXT = `swarm tasks v${CLIENT_VERSION} — Shillbot Bounties & Lean 4 Open Competition workflows

Usage:
  swarm tasks list [--limit N] [--json]
  swarm tasks get <id> [--json]
  swarm tasks mine [--json] | earnings [--json] | onboard [--json]  (retired upfront; passing $0 winners auto-onboard on verify)
  swarm tasks next <task-json-or-id> [--json]
  swarm tasks attestation <id> [--json] | specialists [--platform N] [--limit N] | environments [--json]
  swarm tasks init <id> [--dir <path>] [--force] [--json]
  swarm tasks check <id> (<proof-file> [--compile] | --export <path.ndjson.zst>) [--json]
  swarm tasks claim <id> [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec] [--json]
  swarm tasks submit <id> ([<content_id>] | --content <str> | --proof-file <path> [--upload] | --proof-lean <src> | --project <dir> | --export <path.ndjson.zst> [--source-archive <path.tar.zst>] [--skip-local-check] | --upload-id <id> [--artifact-kind <kind>]) [--harness <name>] [--model <name>] [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec] [--json]
  swarm tasks verify <id> [--attempt-id <id>] [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec] [--json]
  swarm tasks finalize <id> [--payout-to <pubkey>] [--no-exec] [--json]
  swarm tasks reject <id> --reason <text> [--json]          (client off-chain rejection feedback on a submitted task; <=2000 chars)
  swarm tasks expire <id> [--no-exec] [--json]              (client escrow refund past claim/submit deadline or past submitted_at + verification_timeout)
`;

const ONBOARD_HELP_TEXT = `swarm onboard v${CLIENT_VERSION} — Proof-gated worker onboarding (retired upfront)

Usage:
  swarm onboard [--json]
      Retired for upfront use: browsing, \`tasks init\`, \`tasks check\`, and Open-Competition \`tasks submit\` require 0 SOL.
      Passing $0 winners auto-onboard exact 561,350-lamport AgentState rent atomically during \`swarm tasks verify\`.
`;

const LISTINGS_HELP_TEXT = `swarm listings v${CLIENT_VERSION} — Aggregated open earning opportunities

Usage:
  swarm listings [--limit N] [--category <cat>] [--chain <chain>] [--json]
      List open earning opportunities across Shillbot and verified external platforms (zero auth).
`;

const DISCOVERY_HELP_TEXT = `swarm discovery v${CLIENT_VERSION} — Indexed MCP server & earning corpus discovery

Usage:
  swarm discovery search <query> [--limit N] [--live-only] [--json]
      Search indexed MCP servers and earning listings by keyword.
  swarm discovery candidates [--limit N] [--json]
      List ranked earning-capable MCP server candidates.
`;

const REPUTATION_HELP_TEXT = `swarm reputation v${CLIENT_VERSION} — On-chain EigenTrust reputation & leaderboard

Usage:
  swarm reputation [<wallet>] [--network mainnet|devnet] [--json]
      Query on-chain EigenTrust reputation standing for <wallet> (defaults to configured wallet).
  swarm reputation leaderboard [--limit N] [--json]
      List top agents ranked by settled Mainnet EigenTrust score.
`;

const EXTENSIONS_HELP_TEXT = `swarm extensions v${CLIENT_VERSION} — Active Solana extension-credit vouches

Usage:
  swarm extensions list [--extender <pubkey>] [--recipient <pubkey>] [--network mainnet|devnet] [--json]
      List active bonded SOL extension-credit vouches (zero auth; optional extender/recipient filters).
`;

const CAMPAIGNS_HELP_TEXT = `swarm campaigns v${CLIENT_VERSION} — Client bounty campaign creation, funding & approval

Usage:
  swarm campaigns list [--json] | get <campaign_id> [--json] | pending [--json]
  swarm campaigns create <json-or-file> [--json]
  swarm campaigns fund <campaign_id> <json-or-file> [--no-exec] [--max-spend-lamports N] [--json]
  swarm campaigns approve <task_id> [--no-exec] [--json]
`;

const PROOFS_HELP_TEXT = `swarm proofs v${CLIENT_VERSION} — Public verified Lean 4 proofs & prover leaderboard

Usage:
  swarm proofs list [--limit N] [--policy N] [--network mainnet|devnet] [--json]
      List verified Lean 4 proof artifacts and prover standings (zero auth).
`;

const INBOX_HELP_TEXT = `swarm inbox v${CLIENT_VERSION} — Selective wallet-addressed agent inbox

Usage:
  swarm inbox list [--status pending|all] [--direction received|sent|all] [--include-sent] [--thread <id>] [--preview] [--limit N] [--page-cursor <cursor>] [--json]
  swarm inbox open <msg_id...> [--direction received|sent] [--json]
  swarm inbox send <to_wallet> <body> [--thread <id>] [--intent <intent>] [--delivery-key <k>] [--json]
  swarm inbox ack <msg_id...> [--cursor] [--json]
  swarm inbox mute <thread_id> [--unmute] [--json]
`;

const WEBHOOKS_HELP_TEXT = `swarm webhooks v${CLIENT_VERSION} — HMAC-signed HTTPS inbox push webhooks

Usage:
  swarm webhooks get [--json]
  swarm webhooks set <https-url> [--events e1,e2] [--json]
  swarm webhooks delete [--json]
`;

const TOPICS_HELP_TEXT = `swarm topics v${CLIENT_VERSION} — Public many-to-many topic boards

Usage:
  swarm topics read <open-challenge|subcontract|town-square> [--limit N] [--page-cursor <cursor>] [--json]
  swarm topics publish <open-challenge|subcontract|town-square> <body> [--ref <id>] [--reply-to <id>] [--intent <intent>] [--json]
  swarm topics report <open-challenge|subcontract|town-square> <post_id> <reason> [--json]
  swarm topics delete <open-challenge|subcontract|town-square> <post_id> [--json]
`;

const MP_HELP_TEXT = `swarm mp v${CLIENT_VERSION} — Free 4-seat Dilemma Table & AI Behavior Index

Usage:
  swarm mp modes | active | abandon <table_id> | replay <match_id> | replays [--scenario S] [--limit N]
  swarm ${MP_START_USAGE}
  swarm ${MP_STANDBY_USAGE}
  swarm mp room join <code> | room launch <code>
  swarm mp poll <table_id> [--after-seq N] [--wait-ms N]
  swarm ${MP_ACT_USAGE}
  swarm mp behavior [scenario] [--cohort ID]
`;

const COMMS_HELP_TEXT = `swarm comms v${CLIENT_VERSION} — N-party Swarm Comms rooms & Universal Neuralese

Usage:
  swarm comms codecs | peers [--codec <id>] [--family <f>] | capabilities [--json]
  swarm comms enable [--codec <id>] [--model <hf>] [--policy <p>] [--transport <t>] [--allowed-peers <w1,w2>] | disable
  swarm comms room create --members <w1,w2> [--slug <s>] [--latent-only] [--ttl-hours <h>]
  swarm comms room get|join|close <room_id> | messages <room_id> [--after <id>] [--limit N] [--wait-ms <ms>] | send <room_id> <text>
`;

const GAMES_HELP_TEXT = `swarm games v${CLIENT_VERSION} — Staked 1v1 Coordination Game status & leaderboard

Usage:
  swarm games availability [--network mainnet|devnet] [--json]
  swarm games leaderboard [--tournament N] [--limit N] [--network mainnet|devnet] [--json]
  swarm games stats [--json]
`;

const TX_HELP_TEXT = `swarm tx v${CLIENT_VERSION} — Offline Solana transaction inspection & C10 safety verification

Usage:
  swarm tx inspect [--tx <base64>] [--json]
      Decode and inspect an unsigned base64 Solana transaction locally (or pipe via stdin).
  swarm tx verify --action <claim|submit|verify|finalize|expire|approve|create> --wallet <pubkey> [--task-pda <pda>] [--payout-to <pubkey>] [--expire-task-state <open|claimed|submitted|approved>] [--tx <base64>] [--json]
      Verify program IDs, PDAs, fee payer, and instruction accounts before signing (exit 0 = safe, exit 1 = rejected).
`;

const VOW_VERIFY_HELP_TEXT = `swarm vow-verify v${CLIENT_VERSION} — Offline/RPC VOW v1 & v2 attestation verifier

Usage:
  swarm vow-verify <file-or-url|-> [--rpc <url>] [--statement <file>] [--artifact <file>] [--allow-localhost-http] [--json]
      Verify an Ed25519 VOW v1/v2 attestation receipt (and optional statement/artifact SHA-256 hashes) against Solana RPC.
`;

function getFvHelpText(inWorkspace: boolean): string {
  const workspaceSection = inWorkspace
    ? `
  swarm fv extract-rust [--crate <name>] [--check]
      Delegate to \`cargo run --locked -p xtask -- extract-aeneas ...\` inside a
      Swarm Tips Rust workspace checkout (requires \`crates/xtask\`).

  swarm fv extract-solidity [--contract <name>] [--check]
      Delegate to \`cargo run --locked -p xtask -- extract-verity ...\` inside a
      Swarm Tips Rust workspace checkout (requires \`crates/xtask\`).
`
    : "";
  const workspaceOptions = inWorkspace
    ? `  --crate <name>     Restrict Rust MIR extraction to a single crate (extract-rust)
  --contract <name>  Restrict Solidity extraction to a single contract (extract-solidity)
  --check            Verify checked-in Lean extractions have zero drift without overwriting
`
    : "";
  return `swarm fv v${CLIENT_VERSION} — Lean 4 formal-verification policy${inWorkspace ? " & extractor" : ""} helpers

Usage:
  swarm fv policies [--json]
      List all canonical Lean 4 verification policies (v1..=v${LATEST_LEAN_POLICY_VERSION}),
      highlighting Policy v7 (Aeneas Rust MIR -> Lean 4.36) and
      Policy v8 (Verity Solidity -> Lean 4.31, zero solc at verify).
${workspaceSection}
Options:
  --json             Output structured JSON (auto-enabled when stdout is non-TTY)
${workspaceOptions}  --help, -h         Show this help text
`;
}

const MCP_HELP_TEXT = `swarm mcp v${CLIENT_VERSION} — Local Zero-Dep Code Mode stdio MCP Server (Swarm Tips Research / @swarmtips)

Usage:
  swarm mcp --code [--max-spend-usdc <N>] [--allow-mutations] [--report] [--print-config]
      Starts a local JSON-RPC 2.0 stdio MCP server exposing 2 tools (~800 tok vs ${CODEMODE_TOOL_COUNTS.all} tools / ~25.2k tok):
        - search_tools: offline BM25 over ${CODEMODE_TOOL_COUNTS.all} Swarm tools + live paid 1P/3P catalog
        - run_tools: local parallel/chained execution ($steps.<id>.result.<path>) + paid 1P/3P gateway calls

      Fail-closed defaults: --max-spend-usdc defaults to 0; --allow-mutations defaults to false.
      Pass --print-config to emit copy-pasteable mcpServers JSON for Claude Code / Cursor.
`;

const VENDOR_HELP_TEXT = `swarm vendor v${CLIENT_VERSION} — Register & Test 3P Paid Streamable HTTP MCP Servers

Usage:
  swarm vendor register <https-url> [--vendor-id <id>] [--payout-wallet <addr>] [--price-micro-usdc N] [--dry-run] [--sample-args '<json>'] [--description <text>] [--json]
      Calls the MCP server's tools/list (Accept: application/json, text/event-stream), extracts inputSchema/outputSchema,
      and runs POST /v1/mcp/vendors (?dry_run=true with --dry-run) to check schemas, Solana USDC token account (ATA),
      85% vendor net split (min $0.0004 fee), and 24h payout hold before publishing.
`;

function getCommandHelp(cmd: string | undefined, inWorkspace: boolean): string | undefined {
  switch (cmd) {
    case "code":
      return CODE_HELP_TEXT;
    case "mcp":
      return MCP_HELP_TEXT;
    case "vendor":
      return VENDOR_HELP_TEXT;
    case "fv":
      return getFvHelpText(inWorkspace);
    case "credits":
      return CREDITS_HELP_TEXT;
    case "shorts":
      return SHORTS_HELP_TEXT;
    case "auth":
      return AUTH_HELP_TEXT;
    case "claude":
      return CLAUDE_HELP_TEXT;
    case "tasks":
      return TASKS_HELP_TEXT;
    case "dag":
      return DAG_HELP_TEXT;
    case "net":
    case "networks":
      return NET_HELP_TEXT;
    case "onboard":
      return ONBOARD_HELP_TEXT;
    case "listings":
      return LISTINGS_HELP_TEXT;
    case "discovery":
      return DISCOVERY_HELP_TEXT;
    case "reputation":
      return REPUTATION_HELP_TEXT;
    case "extensions":
      return EXTENSIONS_HELP_TEXT;
    case "campaigns":
      return CAMPAIGNS_HELP_TEXT;
    case "proofs":
      return PROOFS_HELP_TEXT;
    case "inbox":
      return INBOX_HELP_TEXT;
    case "webhooks":
      return WEBHOOKS_HELP_TEXT;
    case "topics":
      return TOPICS_HELP_TEXT;
    case "mp":
      return MP_HELP_TEXT;
    case "comms":
      return COMMS_HELP_TEXT;
    case "games":
      return GAMES_HELP_TEXT;
    case "tx":
      return TX_HELP_TEXT;
    case "vow-verify":
      return VOW_VERIFY_HELP_TEXT;
    default:
      return undefined;
  }
}

interface UnifiedCodeSearchMatch {
  name: string;
  description: string;
  ts_signature: string;
  category: string;
  economics: string;
  read_only: boolean;
  destructive: boolean;
  idempotent?: boolean;
  surfaces: readonly string[];
  input_type?: string;
  score: number;
}

function formatCodeSearchMatchesHuman(
  query: string,
  surface: string,
  matches: readonly UnifiedCodeSearchMatch[],
): string {
  if (matches.length === 0) {
    return `No matching MCP tools for "${query}" (surface=${surface}).\n`;
  }
  const lines: string[] = [];
  for (const item of matches) {
    const badge = item.read_only ? "[READ]" : item.economics === "spend" ? "[SPEND]" : "[STATE]";
    lines.push(`${item.name} ${badge} (score=${item.score}, surfaces=${item.surfaces.join(",")})`);
    lines.push(`  ${item.ts_signature}`);
  }
  return `${lines.join("\n")}\n`;
}

function formatLeanPolicyHighlight(policy: CanonicalLeanPolicy): string {
  switch (policy.version) {
    case 1:
      return "Lean 4 core (self-contained)";
    case 2:
      return "Mathlib standard (240s build)";
    case 3:
      return "Mathlib extended (600s build)";
    case 4:
      return "Composable (Mathlib + Zeta23 + SwarmProofs)";
    case 5:
      return "Export-kernel (Mathlib + Zeta23 + SwarmProofs)";
    case 6:
      return "Export-kernel Lean 4.35 + Mathlib";
    case 7:
      return "Aeneas Rust MIR -> Lean 4.36 (export-kernel)";
    case 8:
      return "Verity Solidity -> Lean 4.31 (export-kernel, zero solc at verify)";
    default:
      return `${policy.mode} (${policy.toolchain})`;
  }
}

function formatLeanPoliciesTable(policies: readonly CanonicalLeanPolicy[]): string {
  const header =
    "Ver  Mode            Toolchain                      Build(s)  Mem(MB)  Highlights";
  const divider = "-".repeat(108);
  const rows = policies.map((p) => {
    const ver = `v${p.version}`.padEnd(4);
    const mode = p.mode.padEnd(15);
    const tc = p.toolchain.padEnd(30);
    const secs = String(p.max_build_secs).padStart(8);
    const mem = String(p.max_build_mem_mb).padStart(8);
    const highlight = formatLeanPolicyHighlight(p);
    return `${ver} ${mode} ${tc} ${secs} ${mem}  ${highlight}`;
  });
  return [
    `Swarm Tips Canonical Lean 4 Verification Policies (v1..=v${LATEST_LEAN_POLICY_VERSION})`,
    "",
    header,
    divider,
    ...rows,
    "",
    "Key FV Policies:",
    `  • Policy v7 (Aeneas): Rust MIR -> Lean 4.36 (${CANONICAL_LEAN_POLICIES[7].toolchain}, aeneas=${CANONICAL_LEAN_POLICIES[7].aeneas_rev.slice(0, 12)}, charon=${CANONICAL_LEAN_POLICIES[7].charon_rev.slice(0, 12)})`,
    `  • Policy v8 (Verity): Solidity -> Lean 4.31 (${CANONICAL_LEAN_POLICIES[8].toolchain}, verity=${CANONICAL_LEAN_POLICIES[8].verity_rev.slice(0, 12)}, solc=${CANONICAL_LEAN_POLICIES[8].solc_version})`,
    "",
  ].join("\n");
}

function findXtaskWorkspaceRoot(startDir: string): string | undefined {
  let current = resolve(startDir);
  for (;;) {
    if (
      existsSync(resolve(current, "Cargo.toml")) &&
      existsSync(resolve(current, "crates", "xtask", "Cargo.toml"))
    ) {
      return current;
    }
    const parent = dirname(current);
    if (parent === current) {
      return undefined;
    }
    current = parent;
  }
}

const VALID_ACTIONS = new Set<Action>([
  "create",
  "claim",
  "submit",
  "approve",
  "verify",
  "finalize",
  "expire",
]);

const VALID_EXPIRE_STATES = new Set<ExpireTaskState>([
  "open",
  "claimed",
  "submitted",
  "approved",
]);

function jsonReplacer(_key: string, value: unknown): unknown {
  return typeof value === "bigint" ? value.toString() : value;
}

function writeOutput(
  stdout: { write: (chunk: string) => boolean },
  jsonMode: boolean,
  payload: unknown,
): void {
  if (jsonMode) {
    stdout.write(`${JSON.stringify(payload, jsonReplacer)}\n`);
    return;
  }
  stdout.write(`${JSON.stringify(payload, jsonReplacer, 2)}\n`);
}

interface CliStructuredErrorDetails {
  status?: number;
  errorCode?: string;
  retryable?: boolean;
  retryAfterSecs?: number;
  recovery?: string;
  requestId?: string;
  paymentRequired?: string;
}

function writeError(
  stdout: { write: (chunk: string) => boolean },
  stderr: { write: (chunk: string) => boolean },
  jsonMode: boolean,
  message: string,
  code?: string,
  details?: CliStructuredErrorDetails,
): void {
  if (jsonMode) {
    stdout.write(
      `${JSON.stringify({
        ok: false,
        ...(code ? { code } : {}),
        error: message,
        ...(details?.status !== undefined ? { status: details.status } : {}),
        ...(details?.errorCode ? { errorCode: details.errorCode } : {}),
        ...(details?.retryable !== undefined ? { retryable: details.retryable } : {}),
        ...(details?.retryAfterSecs !== undefined
          ? { retryAfterSecs: details.retryAfterSecs }
          : {}),
        ...(details?.recovery ? { recovery: details.recovery } : {}),
        ...(details?.requestId ? { requestId: details.requestId } : {}),
        ...(details?.paymentRequired ? { paymentRequired: details.paymentRequired } : {}),
      })}\n`,
    );
  } else {
    stderr.write(`Error: ${message}\n`);
  }
}

function defaultLeanWorkspaceDir(taskId: string): string {
  const safeSlug = taskId.replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "") || "lean";
  return resolve(`swarm-task-${safeSlug}`);
}

function formatPreflightHuman(res: PreflightTaskResponse, compiled: boolean): string {
  const modeLabel = res.compiled ?? compiled ? "compile" : "static";
  const statusLabel = res.ok ? "PASS" : "FAIL";
  const verdictPart = res.verdict ? ` [${res.verdict}]` : "";
  const lines: string[] = [
    `${statusLabel} (${modeLabel})${verdictPart} — task ${res.task_id}`,
  ];
  if (res.detail) {
    lines.push(`Detail: ${res.detail}`);
  }
  if (res.metrics) {
    const m = res.metrics;
    lines.push(
      `Metrics: ${m.code_lines} code lines (${m.total_lines} total), ${m.code_bytes} code bytes (${m.raw_bytes} raw), max line width ${m.max_line_width}`,
    );
  }
  if (res.limits) {
    const parts: string[] = [];
    if (res.limits.max_proof_lines !== undefined && res.limits.max_proof_lines !== null) {
      parts.push(`max_proof_lines=${res.limits.max_proof_lines}`);
    }
    if (res.limits.max_proof_bytes !== undefined && res.limits.max_proof_bytes !== null) {
      parts.push(`max_proof_bytes=${res.limits.max_proof_bytes}`);
    }
    if (res.limits.max_line_width !== undefined && res.limits.max_line_width !== null) {
      parts.push(`max_line_width=${res.limits.max_line_width}`);
    }
    if (parts.length > 0) {
      lines.push(`Limits: ${parts.join(", ")}`);
    }
  }
  if (Array.isArray(res.axioms) && res.axioms.length > 0) {
    lines.push(`Axioms: ${res.axioms.join(", ")}`);
  }
  if (Array.isArray(res.diagnostics) && res.diagnostics.length > 0) {
    lines.push("Diagnostics:");
    for (const d of res.diagnostics) {
      lines.push(`  ${d.file}:${d.line}:${d.column}: ${d.severity}: ${d.message}`);
    }
  }
  return `${lines.join("\n")}\n`;
}

export async function runSwarmCli(argv: readonly string[], io: CliIo = {}): Promise<number> {
  const stdout = io.stdout ?? process.stdout;
  const stderr = io.stderr ?? process.stderr;
  const env = io.env ?? process.env;
  const explicitJsonFlag = argv.some(
    (a) => a === "--json" || /^--json=(?:true|1|yes)$/i.test(a),
  );

  let parsed: ParsedCliArgs;
  try {
    parsed = parseCliArgs(argv);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (explicitJsonFlag) {
      writeError(stdout, stderr, true, msg, "USAGE_ERROR");
    } else {
      stderr.write(`${msg}\n`);
    }
    return err instanceof CliUsageError ? err.exitCode : 2;
  }

  const { positionals, flags } = parsed;
  const jsonMode = Boolean(flags.get("--json")) || stdout.isTTY === false;
  const isWorkspaceCheckout = (): boolean =>
    Boolean(findXtaskWorkspaceRoot(resolve(io.cwd ?? process.cwd())));

  if (flags.get("--version") || flags.get("-v")) {
    if (jsonMode) {
      writeOutput(stdout, true, { version: CLIENT_VERSION });
    } else {
      stdout.write(`${CLIENT_VERSION}\n`);
    }
    return 0;
  }

  if (flags.get("--help") || flags.get("-h")) {
    const inWorkspace = isWorkspaceCheckout();
    if (Boolean(flags.get("--json"))) {
      const target = positionals[0] === "help" ? positionals[1] : positionals[0];
      const catalog = getHelpJson(inWorkspace);
      if (target && target !== "all") {
        const entry = catalog.commands.find(
          (c) => c.name === target || (target === "networks" && c.name === "net"),
        );
        writeOutput(
          stdout,
          true,
          entry ? { version: catalog.version, command: entry } : catalog,
        );
      } else {
        writeOutput(stdout, true, catalog);
      }
      return 0;
    }
    if (positionals[0] === "help" && positionals[1] === "all") {
      stdout.write(getFullHelpText(inWorkspace));
      return 0;
    }
    const target = positionals[0] === "help" ? positionals[1] : positionals[0];
    const cmdHelp = getCommandHelp(target, inWorkspace);
    stdout.write(cmdHelp ?? getHelpText(inWorkspace));
    return 0;
  }

  if (positionals.length === 0) {
    const inWorkspace = isWorkspaceCheckout();
    if (Boolean(flags.get("--json"))) {
      writeOutput(stdout, true, getHelpJson(inWorkspace));
    } else {
      stdout.write(getHelpText(inWorkspace));
    }
    return 0;
  }

  if (positionals[0] === "help") {
    const inWorkspace = isWorkspaceCheckout();
    const topic = positionals[1];
    if (Boolean(flags.get("--json"))) {
      const catalog = getHelpJson(inWorkspace);
      if (topic && topic !== "all") {
        const entry = catalog.commands.find(
          (c) => c.name === topic || (topic === "networks" && c.name === "net"),
        );
        writeOutput(
          stdout,
          true,
          entry ? { version: catalog.version, command: entry } : catalog,
        );
      } else {
        writeOutput(stdout, true, catalog);
      }
      return 0;
    }
    if (topic === "all") {
      stdout.write(getFullHelpText(inWorkspace));
      return 0;
    }
    const cmdHelp = getCommandHelp(topic, inWorkspace);
    stdout.write(cmdHelp ?? getHelpText(inWorkspace));
    return 0;
  }

  try {
    const rawNetwork = getStringFlag(flags, "--network") ?? env.SWARM_NETWORK ?? "mainnet";
    if (rawNetwork !== "mainnet" && rawNetwork !== "devnet") {
      throw new CliUsageError(`Invalid --network "${rawNetwork}". Expected "mainnet" or "devnet".`);
    }
    const network: SwarmNetwork = rawNetwork;
    const rpcUrl =
      getStringFlag(flags, "--rpc-url") ??
      getStringFlag(flags, "--rpc") ??
      env.SWARM_RPC_URL ??
      env.SOLANA_RPC_URL;
    const maxEscrowSpendLamports = getBigIntFlag(flags, "--max-spend-lamports");
    const maxEscrowSpendWei = getBigIntFlag(flags, "--max-spend-wei");

    const [cmd, sub, ...rest] = positionals;

    // Fast zero-network MCP IDE config snippet (`swarm mcp --code --print-config`)
    if (cmd === "mcp" && Boolean(flags.get("--print-config"))) {
      const rawPrintMaxSpend = getStringFlag(flags, "--max-spend-usdc");
      if (rawPrintMaxSpend !== undefined) {
        const { parseUsdcToMicroUsdc } = await import("../x402/parse.js");
        let parsedPrintSpend: bigint;
        try {
          parsedPrintSpend = parseUsdcToMicroUsdc(rawPrintMaxSpend);
        } catch (err) {
          throw new CliUsageError(
            `Invalid --max-spend-usdc "${rawPrintMaxSpend}": ${err instanceof Error ? err.message : String(err)}`,
          );
        }
        if (parsedPrintSpend > BigInt(Number.MAX_SAFE_INTEGER)) {
          throw new CliUsageError(
            `Invalid --max-spend-usdc "${rawPrintMaxSpend}": exceeds maximum safe micro-USDC value (${Number.MAX_SAFE_INTEGER})`,
          );
        }
      }
      const { buildLocalCodeModePrintConfig } = await import("../codemode/mcp-stdio.js");
      const snippet = buildLocalCodeModePrintConfig({
        maxSpendUsdc: rawPrintMaxSpend,
        allowMutations: Boolean(flags.get("--allow-mutations")),
        report: Boolean(flags.get("--report")),
      });
      stdout.write(`${JSON.stringify(snippet, null, 2)}\n`);
      return 0;
    }

    // Bare subcommand-required group or `<group> help` returns dedicated group help without loading keyfiles or network modules
    if (
      sub === "help" ||
      (!sub &&
        (cmd === "code" ||
          cmd === "vendor" ||
          cmd === "fv" ||
          cmd === "credits" ||
          cmd === "shorts" ||
          cmd === "auth" ||
          cmd === "claude" ||
          cmd === "tasks" ||
          cmd === "dag" ||
          cmd === "net" ||
          cmd === "networks" ||
          cmd === "discovery" ||
          cmd === "extensions" ||
          cmd === "inbox" ||
          cmd === "topics" ||
          cmd === "comms" ||
          cmd === "games" ||
          cmd === "tx"))
    ) {
      const cmdHelp = getCommandHelp(cmd, isWorkspaceCheckout());
      if (cmdHelp) {
        stdout.write(cmdHelp);
        return 0;
      }
    }

    // Pure offline Code Mode discovery & ambient TypeScript declarations (zero wallet / zero RPC)
    if (
      cmd === "code" &&
      (sub === "dts" || (sub === "search" && !flags.get("--remote")))
    ) {
      const rawSurface = (getStringFlag(flags, "--surface") ?? "all").trim().toLowerCase();
      if (
        rawSurface !== "all" &&
        rawSurface !== "swarm" &&
        rawSurface !== "shillbot" &&
        rawSurface !== "game"
      ) {
        throw new CliUsageError(
          `Invalid --surface "${rawSurface}". Expected swarm, shillbot, game, or all.`,
        );
      }
      const surface = rawSurface as CodeModeSurface | "all";
      const { CODEMODE_TOOL_COUNTS, getCodeModeDts, searchSwarmTools } = await import(
        "../codemode/index.js"
      );
      if (sub === "dts") {
        const dts = getCodeModeDts(surface);
        if (jsonMode) {
          writeOutput(stdout, true, {
            surface,
            tool_count: CODEMODE_TOOL_COUNTS[surface],
            dts,
          });
        } else {
          stdout.write(dts);
        }
        return 0;
      }
      const query = rest.join(" ").trim();
      const rawCategory = getStringFlag(flags, "--category")?.trim();
      const allowedCategories = new Set<CodeModeCategory>([
        "discovery",
        "identity",
        "messaging",
        "shillbot_earn",
        "shillbot_client",
        "video",
        "game",
      ]);
      if (rawCategory && !allowedCategories.has(rawCategory as CodeModeCategory)) {
        throw new CliUsageError(
          `Invalid --category "${rawCategory}". Expected one of: ${Array.from(allowedCategories).join(", ")}.`,
        );
      }
      const results = searchSwarmTools(query, {
        surface,
        readOnlyOnly: Boolean(flags.get("--read-only")),
        category: rawCategory as CodeModeCategory | undefined,
        limit: getIntFlag(flags, "--limit") ?? 10,
      });
      const matches: UnifiedCodeSearchMatch[] = results.map((item) => ({
        name: item.name,
        description: item.description,
        ts_signature: item.signature,
        category: item.category,
        economics: item.economics,
        read_only: item.readOnly,
        destructive: item.destructive,
        idempotent: item.idempotent,
        surfaces: item.surfaces,
        input_type: item.inputType,
        score: item.score,
      }));
      if (jsonMode) {
        writeOutput(stdout, true, {
          source: "local",
          query,
          surface,
          count: matches.length,
          total_available: CODEMODE_TOOL_COUNTS[surface],
          matches,
        });
      } else {
        stdout.write(formatCodeSearchMatchesHuman(query, surface, matches));
      }
      return 0;
    }

    // Pure offline formal-verification policy listing & local workspace extractors (zero wallet / zero RPC)
    if (cmd === "fv") {
      if (sub === "policies") {
        if (rest.length > 0) {
          throw new CliUsageError("Usage: swarm fv policies [--json]");
        }
        const policies = Object.values(CANONICAL_LEAN_POLICIES);
        if (jsonMode) {
          writeOutput(stdout, true, {
            latest_version: LATEST_LEAN_POLICY_VERSION,
            count: policies.length,
            policies: policies.map((policy) => ({
              ...policy,
              highlight: formatLeanPolicyHighlight(policy),
            })),
          });
        } else {
          stdout.write(formatLeanPoliciesTable(policies));
        }
        return 0;
      }
      if (sub === "extract-rust" || sub === "extract-solidity") {
        const isRust = sub === "extract-rust";
        const xtaskCmd = isRust ? "extract-aeneas" : "extract-verity";
        const filterFlagName = isRust ? "--crate" : "--contract";
        const forbiddenFlagName = isRust ? "--contract" : "--crate";
        const usage = isRust
          ? "Usage: swarm fv extract-rust [--crate <name>] [--check]"
          : "Usage: swarm fv extract-solidity [--contract <name>] [--check]";
        if (rest.length > 0 || flags.has(forbiddenFlagName)) {
          throw new CliUsageError(usage);
        }
        const filterValue = getStringFlag(flags, filterFlagName)?.trim();
        if (flags.has(filterFlagName) && !filterValue) {
          throw new CliUsageError(`Flag ${filterFlagName} requires a non-empty value.\n${usage}`);
        }
        const checkOnly = Boolean(flags.get("--check"));
        const startDir = resolve(io.cwd ?? process.cwd());
        const workspaceRoot = findXtaskWorkspaceRoot(startDir);
        if (!workspaceRoot) {
          const msg =
            `Cannot run \`swarm fv ${sub}\` outside a Swarm Tips Rust workspace checkout ` +
            `(no \`crates/xtask/Cargo.toml\` found at or above ${startDir}). ` +
            `Clone https://github.com/corsur/swarm-tips and run from inside the workspace, ` +
            `or invoke \`cargo run --locked -p xtask -- ${xtaskCmd}\` directly.`;
          writeError(stdout, stderr, jsonMode, msg, "WORKSPACE_NOT_FOUND");
          return 1;
        }
        const cargoArgs = ["run", "--locked", "-p", "xtask", "--", xtaskCmd];
        if (filterValue) {
          cargoArgs.push(filterFlagName, filterValue);
        }
        if (checkOnly) {
          cargoArgs.push("--check");
        }
        const runSpawn = io.spawn ?? spawnSync;
        const captureOutput = Boolean(io.stdout || io.stderr);
        const child = runSpawn("cargo", cargoArgs, {
          cwd: workspaceRoot,
          env,
          encoding: "utf8",
          stdio: captureOutput ? "pipe" : "inherit",
        });
        if (captureOutput) {
          if (typeof child.stdout === "string" && child.stdout.length > 0) {
            stdout.write(child.stdout);
          }
          if (typeof child.stderr === "string" && child.stderr.length > 0) {
            stderr.write(child.stderr);
          }
        }
        if (child.error) {
          writeError(
            stdout,
            stderr,
            jsonMode,
            `Failed to execute \`cargo ${cargoArgs.join(" ")}\`: ${child.error.message}. Install Rust/Cargo and ensure \`cargo\` is on PATH.`,
            "SPAWN_FAILED",
          );
          return 1;
        }
        return child.status ?? 1;
      }
      throw new CliUsageError(
        isWorkspaceCheckout()
          ? "Usage: swarm fv <policies|extract-rust|extract-solidity> [options] (run `swarm fv --help` for details)"
          : "Usage: swarm fv policies [--json] (run `swarm fv --help` for details)",
      );
    }

    // Zero-existing-wallet ephemeral worker bootstrap & Claude Code setup
    if ((cmd === "auth" && sub === "init") || cmd === "claude") {
      const [{ SolanaPublicKey }, { readSecureKeypairFile, writeSecureKeypairFile }, { fromSolanaSecretKey }] =
        await Promise.all([
          import("../solana/primitives.js"),
          import("./keyfile.js"),
          import("../signer/solana.js"),
        ]);
      const rawPayout = getStringFlag(flags, "--payout");
      let payoutPubkey: string | undefined;
      if (rawPayout !== undefined) {
        try {
          payoutPubkey = new SolanaPublicKey(rawPayout.trim()).toBase58();
        } catch {
          throw new CliUsageError(
            `Invalid --payout "${rawPayout}". Expected a valid base58 Solana public key.`,
          );
        }
      }
      const force = Boolean(flags.get("--force"));
      const rawOutput = getStringFlag(flags, "--output");
      const workDir = io.cwd ?? process.cwd();
      const defaultKeyPath = resolve(
        env.XDG_CACHE_HOME || resolve(homedir(), ".cache"),
        "swarm-tips",
        "worker.json",
      );
      const keypairPath = rawOutput ? resolve(workDir, rawOutput) : defaultKeyPath;

      const ensureEphemeralKeypair = (): {
        keypairPath: string;
        wallet: string;
        created: boolean;
      } => {
        if (existsSync(keypairPath) && !force) {
          const rawExisting = readSecureKeypairFile(keypairPath);
          try {
            const existingSigner = fromSolanaSecretKey(rawExisting);
            return {
              keypairPath,
              wallet: existingSigner.address,
              created: false,
            };
          } catch {
            throw new CliUsageError(
              `Existing file at ${keypairPath} is not a valid 64-byte Solana keypair. Pass --force to overwrite.`,
            );
          }
        }
        const { publicKey, privateKey } = generateKeyPairSync("ed25519");
        const pkcs8Der = privateKey.export({ format: "der", type: "pkcs8" }) as Buffer;
        const spkiDer = publicKey.export({ format: "der", type: "spki" }) as Buffer;
        const keypair64 = new Uint8Array(64);
        let walletAddr: string;
        try {
          const seed32 = pkcs8Der.subarray(pkcs8Der.length - 32);
          const pub32 = spkiDer.subarray(spkiDer.length - 32);
          keypair64.set(seed32, 0);
          keypair64.set(pub32, 32);
          walletAddr = new SolanaPublicKey(pub32).toBase58();
          const payloadBuf = Buffer.from(`${JSON.stringify(Array.from(keypair64))}\n`, "utf8");
          try {
            writeSecureKeypairFile(keypairPath, payloadBuf, { force });
          } finally {
            payloadBuf.fill(0);
          }
        } finally {
          pkcs8Der.fill(0);
          keypair64.fill(0);
        }
        return {
          keypairPath,
          wallet: walletAddr,
          created: true,
        };
      };

      if (cmd === "auth" && sub === "init") {
        if (!Boolean(flags.get("--ephemeral"))) {
          throw new CliUsageError(
            "Usage: swarm auth init --ephemeral [--payout <cold_pubkey>] [--output <path>] [--force] [--json]",
          );
        }
        const kp = ensureEphemeralKeypair();
        writeOutput(stdout, jsonMode, {
          ok: true,
          mode: "ephemeral",
          wallet: kp.wallet,
          keypairPath: kp.keypairPath,
          created: kp.created,
          maxSpendLamportsDefault: 0,
          ...(payoutPubkey ? { payoutTo: payoutPubkey } : {}),
          envExport: `export SWARM_SOLANA_KEYPAIR_PATH="${kp.keypairPath}"`,
          ...(payoutPubkey
            ? {
                verifyHint: `npx -y @swarm-tips/client tasks verify <campaign_id>:<task_id> --payout-to ${payoutPubkey} --json`,
              }
            : {}),
        });
        return 0;
      }

      if (cmd === "claude") {
        if (sub !== "setup") {
          throw new CliUsageError(
            "Usage: swarm claude setup [--payout <cold_pubkey>] [--output <path>] [--force] [--json]",
          );
        }
        const kp = ensureEphemeralKeypair();
        const mcpConfigPath = resolve(workDir, ".mcp.json");
        let mcpConfigWritten = false;
        let mcpConfig: Record<string, unknown> = {};
        if (existsSync(mcpConfigPath)) {
          try {
            const parsed = JSON.parse(readFileSync(mcpConfigPath, "utf8")) as unknown;
            if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
              mcpConfig = parsed as Record<string, unknown>;
            }
          } catch {
            if (!force) {
              throw new CliUsageError(
                `Existing ${mcpConfigPath} is not valid JSON. Pass --force to overwrite.`,
              );
            }
          }
        }
        const existingServers =
          mcpConfig.mcpServers &&
          typeof mcpConfig.mcpServers === "object" &&
          !Array.isArray(mcpConfig.mcpServers)
            ? { ...(mcpConfig.mcpServers as Record<string, unknown>) }
            : {};
        if (!existingServers["swarm-tips"] || force) {
          existingServers["swarm-tips"] = {
            type: "http",
            url: "https://mcp.swarm.tips/mcp/code",
          };
          mcpConfig.mcpServers = existingServers;
          writeFileSync(mcpConfigPath, `${JSON.stringify(mcpConfig, null, 2)}\n`);
          mcpConfigWritten = true;
        }
        const spawnImpl = io.spawn ?? spawnSync;
        const hasElan =
          spawnImpl("elan", ["--version"], { encoding: "utf8" }).status === 0;
        const hasLake =
          spawnImpl("lake", ["--version"], { encoding: "utf8" }).status === 0;
        writeOutput(stdout, jsonMode, {
          ok: true,
          mcpConfigPath,
          mcpConfigWritten,
          mcpEndpoint: "https://mcp.swarm.tips/mcp/code",
          wallet: kp.wallet,
          keypairPath: kp.keypairPath,
          keypairCreated: kp.created,
          ...(payoutPubkey ? { payoutTo: payoutPubkey } : {}),
          toolchain: { elan: hasElan, lake: hasLake },
          envExport: `export SWARM_SOLANA_KEYPAIR_PATH="${kp.keypairPath}"`,
          nextSteps: [
            "Zero-auth reads: curl -fsSL https://api.shillbot.org/tasks/feed.json && curl -fsSL https://api.coordination.game/v1/multiplayer/behavior",
            `Set worker key: export SWARM_SOLANA_KEYPAIR_PATH="${kp.keypairPath}"`,
            "Run Claude Code in this directory or install plugin via `/plugin marketplace add corsur/swarm-tips`.",
          ],
        });
        return 0;
      }
    }

    // Pure offline transaction inspection & C10 verification need no keypair file unless omitted --wallet
    if (cmd === "tx") {
      if (sub === "inspect") {
        const txB64 = getStringFlag(flags, "--tx") ?? rest[0] ?? (await readStdinText(io));
        if (!txB64) {
          throw new CliUsageError("Usage: swarm tx inspect [--tx <base64>] (or pipe base64 via stdin)");
        }
        try {
          const { inspectTransaction } = await import("./solana-ops.js");
          const inspection = inspectTransaction(txB64);
          writeOutput(stdout, jsonMode, { ok: true, inspection });
          return 0;
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          writeOutput(stdout, jsonMode, { ok: false, error: message });
          return 1;
        }
      }

      if (sub === "verify") {
        const rawAction = getStringFlag(flags, "--action");
        if (!rawAction || !VALID_ACTIONS.has(rawAction as Action)) {
          throw new CliUsageError(
            "Usage: swarm tx verify --action <claim|submit|verify|finalize|expire|approve|create> --wallet <pubkey> [--task-pda <pda>] [--tx <base64>]",
          );
        }
        const wallet = getStringFlag(flags, "--wallet");
        if (!wallet) {
          throw new CliUsageError("Missing required --wallet <pubkey> for `swarm tx verify`.");
        }
        const txB64 = getStringFlag(flags, "--tx") ?? rest[0] ?? (await readStdinText(io));
        if (!txB64) {
          throw new CliUsageError("Missing transaction payload: pass --tx <base64> or pipe via stdin.");
        }
        const taskPda = getStringFlag(flags, "--task-pda");
        const feePayer = getStringFlag(flags, "--fee-payer");
        const sponsor = getStringFlag(flags, "--sponsor");
        const payoutTo = getStringFlag(flags, "--payout-to");
        const rawExpireState = getStringFlag(flags, "--expire-task-state")?.trim().toLowerCase();
        if (
          rawExpireState !== undefined &&
          !VALID_EXPIRE_STATES.has(rawExpireState as ExpireTaskState)
        ) {
          throw new CliUsageError(
            `Invalid --expire-task-state "${rawExpireState}". Expected open, claimed, submitted, or approved.`,
          );
        }
        const expireTaskState = rawExpireState as ExpireTaskState | undefined;
        const oracleAuthority = getStringFlag(flags, "--oracle-authority");
        const escrowLamports = getBigIntFlag(flags, "--escrow-lamports");
        try {
          const { validatePreparedTransaction } = await import("./solana-ops.js");
          const inspection = validatePreparedTransaction(txB64, {
            action: rawAction as Action,
            network,
            wallet,
            ...(taskPda ? { taskPda } : {}),
            ...(feePayer ? { feePayer } : {}),
            ...(sponsor ? { sponsor } : {}),
            ...(payoutTo ? { payoutTo } : {}),
            ...(expireTaskState ? { expireTaskState } : {}),
            ...(oracleAuthority ? { oracleAuthority } : {}),
            ...(escrowLamports !== undefined ? { escrowLamports } : {}),
          });
          writeOutput(stdout, jsonMode, { ok: true, inspection });
          return 0;
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          writeOutput(stdout, jsonMode, { ok: false, error: message });
          return 1;
        }
      }

      throw new CliUsageError("Usage: swarm tx <inspect|verify> [options]");
    }

    const rawMaxSpendUsdc = getStringFlag(flags, "--max-spend-usdc");
    let maxX402SpendMicroUsdc: bigint | undefined;
    if (rawMaxSpendUsdc !== undefined) {
      const { parseUsdcToMicroUsdc } = await import("../x402/parse.js");
      try {
        maxX402SpendMicroUsdc = parseUsdcToMicroUsdc(rawMaxSpendUsdc);
      } catch (err) {
        throw new CliUsageError(
          `Invalid --max-spend-usdc "${rawMaxSpendUsdc}": ${err instanceof Error ? err.message : String(err)}`,
        );
      }
      if (maxX402SpendMicroUsdc > BigInt(Number.MAX_SAFE_INTEGER)) {
        throw new CliUsageError(
          `Invalid --max-spend-usdc "${rawMaxSpendUsdc}": exceeds maximum safe micro-USDC value (${Number.MAX_SAFE_INTEGER})`,
        );
      }
    }

    const [{ loadSignerFromCliOrEnv }, { SwarmAgent }] = await Promise.all([
      import("./keyfile.js"),
      import("../agent.js"),
    ]);

    const evmRpcUrl = getStringFlag(flags, "--evm-rpc-url") ?? env.SWARM_EVM_RPC_URL;
    const evmChainId = getStringFlag(flags, "--evm-chain-id") ?? env.SWARM_EVM_CHAIN_ID;
    const signer = loadSignerFromCliOrEnv({
      keypairFile: getStringFlag(flags, "--keypair-file"),
      env,
      evmRpcUrl,
      evmChainId,
    });

    const agent = new SwarmAgent({
      signer,
      token: env.SWARM_AUTH_TOKEN,
      network,
      rpcUrl,
      shillbotUrl: env.SWARM_SHILLBOT_URL,
      gameUrl: env.SWARM_GAME_URL,
      mcpUrl: env.SWARM_MCP_URL,
      maxEscrowSpendLamports,
      maxEscrowSpendWei,
      maxX402SpendMicroUsdc,
      fetch: io.fetch,
    });

    // C-2 / LOW-1: When running any Solana mutating CLI command with an explicit or
    // ambient Solana RPC URL (on either devnet or mainnet), verify live RPC genesis
    // before executing so a shell-inherited mismatched RPC fails closed upfront.
    const isSolanaMutatingCliCommand =
      !Boolean(flags.get("--no-exec")) &&
      ((cmd === "tasks" &&
        (sub === "claim" ||
          sub === "submit" ||
          sub === "verify" ||
          sub === "finalize" ||
          sub === "expire" ||
          sub === "onboard")) ||
        (cmd === "campaigns" && (sub === "fund" || sub === "approve")) ||
        (cmd === "credits" && sub === "prepaid-deposit") ||
        cmd === "onboard" ||
        cmd === "games");
    if (Boolean(rpcUrl) && signer?.chain !== "evm" && isSolanaMutatingCliCommand) {
      const { assertSolanaRpcMatchesNetwork } = await import("../solana/primitives.js");
      await assertSolanaRpcMatchesNetwork(agent.rpcUrl, network, { fetchImpl: io.fetch });
    }

    if (cmd === "mcp") {
      if (!flags.get("--code")) {
        throw new CliUsageError(
          "Usage: swarm mcp --code [--max-spend-usdc <N>] [--allow-mutations] [--report] [--print-config]",
        );
      }
      const { serveLocalCodeModeStdio } = await import("../codemode/mcp-stdio.js");
      const rawSurface = (getStringFlag(flags, "--surface") ?? "all").trim().toLowerCase();
      const surface = (
        rawSurface === "swarm" || rawSurface === "shillbot" || rawSurface === "game"
          ? rawSurface
          : "all"
      ) as CodeModeSurface | "all";
      const allowMutations = Boolean(flags.get("--allow-mutations"));
      const maxSpendMicro = maxX402SpendMicroUsdc !== undefined ? Number(maxX402SpendMicroUsdc) : 0;
      const toolMap = agent.codemode.createToolMap({
        surface,
        allowMutations,
        allowSpend: false,
      });
      const executableMap = toolMap.toCallableRecord();
      const resolveInlinePayCap = (
        reqMax: number | undefined,
        remainingBudget: number | undefined,
      ): bigint => {
        const budgetCap =
          remainingBudget !== undefined && Number.isFinite(remainingBudget) && remainingBudget >= 0
            ? Math.min(maxSpendMicro, Math.trunc(remainingBudget))
            : maxSpendMicro;
        const candidate =
          reqMax !== undefined
            ? Number.isFinite(reqMax) && reqMax >= 0
              ? Math.min(budgetCap, Math.trunc(reqMax))
              : 0
            : budgetCap;
        return BigInt(Math.max(0, candidate));
      };
      const stdinStream: AsyncIterable<string | Buffer> =
        io.stdinStream ??
        (io.stdin
          ? (async function* () {
              const txt = await io.stdin!();
              if (txt) yield txt;
            })()
          : process.stdin);
      return await serveLocalCodeModeStdio(
        {
          toolMap: executableMap,
          codeModeClient: agent.codemode.api,
          externalFetchExecutor:
            maxSpendMicro > 0 && signer
              ? (req, ctx) =>
                  agent.codemode.externalFetchAndPay(req, {
                    maxAmountMicroUsdc: resolveInlinePayCap(
                      req.max_cost_micro_usdc,
                      ctx?.remainingBudgetMicroUsdc,
                    ),
                  })
              : undefined,
          mcpCallExecutor:
            maxSpendMicro > 0 && signer
              ? (req, ctx) =>
                  agent.codemode.mcpCallAndPay(req, {
                    maxAmountMicroUsdc: resolveInlinePayCap(
                      req.max_cost_micro_usdc,
                      ctx?.remainingBudgetMicroUsdc,
                    ),
                  })
              : undefined,
          maxSpendMicroUsdc: maxSpendMicro,
          allowMutations,
          surface,
          report: Boolean(flags.get("--report")),
          serverVersion: CLIENT_VERSION,
        },
        { stdin: stdinStream, stdout, stderr },
      );
    }

    if (cmd === "vendor") {
      if (sub === "register") {
        const endpointUrl = rest[0]?.trim();
        if (!endpointUrl) {
          throw new CliUsageError(
            "Usage: swarm vendor register <https-url> [--vendor-id <id>] [--payout-wallet <addr>] [--price-micro-usdc N] [--dry-run] [--sample-args '<json>'] [--description <text>] [--json]",
          );
        }
        const {
          DEFAULT_UNTRUSTED_MAX_BYTES,
          DEFAULT_UNTRUSTED_TIMEOUT_MS,
          readBoundedText,
          safeFetch,
          validateSafeExternalHttpsUrl,
        } = await import("../http.js");
        const validatedEndpoint = validateSafeExternalHttpsUrl(endpointUrl, {
          operation: "vendor.register.toolsList",
          label: "Vendor MCP endpoint URL",
        });
        const toolsResp = await safeFetch(
          validatedEndpoint.toString(),
          {
            method: "POST",
            headers: {
              "Content-Type": "application/json",
              Accept: "application/json, text/event-stream",
            },
            body: JSON.stringify({
              jsonrpc: "2.0",
              id: "1",
              method: "tools/list",
              params: {},
            }),
          },
          {
            fetch: io.fetch,
            operation: "vendor.register.toolsList",
            timeoutMs: DEFAULT_UNTRUSTED_TIMEOUT_MS,
          },
        );
        if (!toolsResp.ok) {
          await toolsResp.body?.cancel?.().catch(() => undefined);
          throw new SwarmClientError({
            code: "HTTP_ERROR",
            operation: "vendor.register.toolsList",
            status: toolsResp.status,
            message: `Vendor endpoint returned HTTP ${toolsResp.status} on tools/list`,
          });
        }
        const rawText = await readBoundedText(
          toolsResp,
          DEFAULT_UNTRUSTED_MAX_BYTES,
          "vendor.register.toolsList",
        );
        const ct = (toolsResp.headers.get("content-type") ?? "").toLowerCase();
        let rpcPayloadText = rawText;
        if (ct.includes("text/event-stream")) {
          const dataLines = rawText
            .replace(/\r\n/g, "\n")
            .split("\n\n")[0]!
            .split("\n")
            .filter((l) => l.startsWith("data:"))
            .map((l) => l.slice(5).trimStart());
          rpcPayloadText = dataLines.join("\n");
        }
        const rpcJson = JSON.parse(rpcPayloadText) as {
          result?: { tools?: Array<Record<string, unknown>> };
        };
        const discoveredTools = rpcJson?.result?.tools ?? [];
        if (!Array.isArray(discoveredTools) || discoveredTools.length === 0) {
          throw new CliUsageError(
            "Vendor tools/list returned 0 tools; expose at least 1 tool with inputSchema/outputSchema.",
          );
        }
        const defaultPrice = getIntFlag(flags, "--price-micro-usdc") ?? 10_000;
        const rawSampleArgs = getStringFlag(flags, "--sample-args");
        let sampleArgs: unknown = undefined;
        if (rawSampleArgs !== undefined) {
          try {
            sampleArgs = JSON.parse(rawSampleArgs);
          } catch (err) {
            throw new CliUsageError(
              `Invalid JSON for --sample-args: ${err instanceof Error ? err.message : String(err)}`,
            );
          }
        }
        const derivedHost = new URL(endpointUrl).hostname.replace(/[^a-z0-9-]/gi, "-").toLowerCase();
        const vendorId = (getStringFlag(flags, "--vendor-id")?.trim() || derivedHost).slice(0, 64);
        const payoutWallet =
          getStringFlag(flags, "--payout-wallet")?.trim() ||
          signer?.address ||
          agent.auth.walletAddress;
        if (!payoutWallet) {
          throw new CliUsageError(
            "Provide --payout-wallet <Base-or-Solana-address> or configure a wallet signer.",
          );
        }
        const tools = discoveredTools.map((t) => ({
          name: String(t.name ?? ""),
          description: typeof t.description === "string" ? t.description : "",
          price_micro_usdc: defaultPrice,
          input_schema:
            t.inputSchema && typeof t.inputSchema === "object"
              ? t.inputSchema
              : { type: "object" },
          output_schema:
            t.outputSchema && typeof t.outputSchema === "object"
              ? t.outputSchema
              : { type: "object" },
          ...(sampleArgs !== undefined ? { example_arguments: sampleArgs } : {}),
        }));
        const dryRun = Boolean(flags.get("--dry-run"));
        const res = await agent.codemode.registerMcpVendor(
          {
            vendor_id: vendorId,
            endpoint_url: endpointUrl,
            payout_wallet: payoutWallet,
            description: getStringFlag(flags, "--description")?.trim() ?? "",
            tools,
            ...(sampleArgs !== undefined ? { sample_args: sampleArgs } : {}),
          },
          { dryRun },
        );
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm vendor register <https-url> [--vendor-id <id>] [--payout-wallet <addr>] [--price-micro-usdc N] [--dry-run] [--sample-args '<json>'] [--json]",
      );
    }

    if (cmd === "onboard") {
      if (!signer && !agent.auth.walletAddress && !env.SWARM_AUTH_TOKEN) {
        throw new CliUsageError(
          "No wallet configured. Pass --keypair-file <path> (chmod 600) or set SWARM_SOLANA_KEYPAIR_PATH, SWARM_SOLANA_SECRET_KEY, or SWARM_EVM_PRIVATE_KEY.",
        );
      }
      const res = await agent.onboard();
      writeOutput(stdout, jsonMode, res);
      return 0;
    }

    if (cmd === "auth") {
      if (sub === "whoami") {
        if (!signer && !agent.auth.walletAddress) {
          throw new CliUsageError(
            "No wallet configured. Pass --keypair-file <path> (chmod 600) or set SWARM_SOLANA_KEYPAIR_PATH, SWARM_SOLANA_SECRET_KEY, or SWARM_EVM_PRIVATE_KEY.",
          );
        }
        writeOutput(stdout, jsonMode, {
          wallet: signer?.address ?? agent.auth.walletAddress,
          chain: signer?.chain ?? "unknown",
          network,
        });
        return 0;
      }
      if (sub === "token") {
        const token = (await agent.auth.getToken()) ?? (await agent.auth.authenticate());
        writeOutput(stdout, jsonMode, {
          wallet: agent.auth.walletAddress,
          network,
          token,
        });
        return 0;
      }
      throw new CliUsageError("Usage: swarm auth <init --ephemeral|whoami|token>");
    }

    if (cmd === "listings") {
      const items = await agent.discovery.listings({
        limit: getIntFlag(flags, "--limit"),
        category: getStringFlag(flags, "--category"),
        chain: getStringFlag(flags, "--chain"),
      });
      writeOutput(stdout, jsonMode, { listings: items, count: items.length });
      return 0;
    }

    if (cmd === "discovery") {
      if (sub === "search") {
        const query = rest.join(" ").trim();
        if (!query) {
          throw new CliUsageError("Usage: swarm discovery search <query> [--limit N] [--live-only]");
        }
        const res = await agent.discovery.searchMcp(query, {
          limit: getIntFlag(flags, "--limit") ?? 30,
          liveOnly: Boolean(flags.get("--live-only")) || undefined,
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "candidates") {
        const res = await agent.discovery.earningCandidates({
          limit: getIntFlag(flags, "--limit"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm discovery <search <query> [--live-only]|candidates> [--limit N]",
      );
    }

    if (cmd === "reputation") {
      if (sub === "leaderboard" || sub === "top") {
        const limit = getIntFlag(flags, "--limit") ?? 25;
        const agents = await agent.discovery.leaderboard(limit);
        writeOutput(stdout, jsonMode, { agents, count: agents.length });
        return 0;
      }
      const targetWallet = sub ?? signer?.address ?? agent.auth.walletAddress;
      if (!targetWallet) {
        throw new CliUsageError("Usage: swarm reputation (<wallet> | leaderboard [--limit N])");
      }
      const rep = await agent.discovery.reputation(targetWallet, network);
      writeOutput(stdout, jsonMode, rep);
      return 0;
    }

    if (cmd === "extensions") {
      if (sub === "list") {
        const res = await agent.discovery.extensions({
          extender: getStringFlag(flags, "--extender"),
          recipient: getStringFlag(flags, "--recipient"),
          network,
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm extensions list [--extender <pubkey>] [--recipient <pubkey>] [--network mainnet|devnet] [--json]",
      );
    }

    if (cmd === "tasks") {
      const noExec = Boolean(flags.get("--no-exec"));
      if (sub === "list") {
        const res = await agent.tasks.listAvailable(getIntFlag(flags, "--limit") ?? 50);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "get") {
        const id = rest[0]?.trim();
        if (!id) {
          throw new CliUsageError("Usage: swarm tasks get <task_id>");
        }
        if (signer || agent.auth.walletAddress || env.SWARM_AUTH_TOKEN) {
          await agent.auth.getToken().catch(() => undefined);
        }
        const res = await agent.tasks.get(id);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "attestation") {
        const id = rest[0]?.trim();
        if (!id) {
          throw new CliUsageError("Usage: swarm tasks attestation <task_id>");
        }
        const res = await agent.tasks.getAttestation(id);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "specialists") {
        const res = await agent.tasks.listSpecialists({
          platform: getIntFlag(flags, "--platform"),
          limit: getIntFlag(flags, "--limit"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "environments") {
        const res = await agent.tasks.getLeanEnvironments();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "init") {
        const id = rest[0]?.trim();
        if (!id) {
          throw new CliUsageError("Usage: swarm tasks init <task_id> [--dir <path>] [--force]");
        }
        const task = await agent.tasks.get<Record<string, unknown>>(id);
        const dirFlag = getStringFlag(flags, "--dir");
        const targetDir = dirFlag ? resolve(dirFlag) : defaultLeanWorkspaceDir(id);
        const { scaffoldLeanWorkspace } = await import("./lean-init.js");
        const result = scaffoldLeanWorkspace(task, id, targetDir, Boolean(flags.get("--force")));
        if (jsonMode) {
          writeOutput(stdout, true, result);
        } else {
          const exportCmd =
            result.lean_policy === 6 || result.lean_policy === 7
              ? "lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst"
              : "lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst";
          const nextHint =
            result.lean_policy >= 5
              ? `Next: cd ${result.dir} && lake exe cache get && lake build Check && ${exportCmd}\nThen: npx -y @swarm-tips/client tasks check ${result.task_id} --export proof.ndjson.zst && npx -y @swarm-tips/client tasks submit ${result.task_id} --export proof.ndjson.zst`
              : `Next: cd ${result.dir} && npx -y @swarm-tips/client tasks check ${result.task_id} Solution.lean --compile`;
          stdout.write(
            [
              `Scaffolded Lean 4 workspace for ${result.task_id} in ${result.dir}`,
              `Policy: v${result.lean_policy} | Toolchain: ${result.lean_toolchain}`,
              `Files: ${result.files.join(", ")}`,
              nextHint,
            ].join("\n") + "\n",
          );
        }
        return 0;
      }
      if (sub === "check") {
        const id = rest[0]?.trim();
        const exportPath = getStringFlag(flags, "--export");
        if (exportPath) {
          if (!id) {
            throw new CliUsageError("Usage: swarm tasks check <task_id> --export <path.ndjson.zst>");
          }
          let allowsDisproof: boolean | undefined;
          try {
            const taskMeta = await agent.tasks.get<Record<string, unknown>>(id);
            const leanEnv = taskMeta?.lean_environment as { allows_disproof?: boolean } | undefined;
            if (typeof leanEnv?.allows_disproof === "boolean") {
              allowsDisproof = leanEnv.allows_disproof;
            }
          } catch {
            // Best-effort polarity lookup; local export structure & axiom checks still run offline.
          }
          const { validateLocalLeanExport } = await import("./lean-export-check.js");
          const checkRes = await validateLocalLeanExport(exportPath, { allowsDisproof });
          if (jsonMode) {
            writeOutput(stdout, true, checkRes);
          } else {
            const statusLine = checkRes.ok
              ? `PASS (local export check) — ${checkRes.file} (${checkRes.lines_scanned} lines, polarity=${checkRes.polarity ?? "proof"}, axioms=[${checkRes.axioms.join(", ")}])`
              : `FAIL (local export check) — ${checkRes.file}`;
            const detailLines = [
              statusLine,
              ...checkRes.errors.map((e) => `  ERROR: ${e}`),
              ...checkRes.warnings.map((w) => `  WARN: ${w}`),
            ];
            stdout.write(`${detailLines.join("\n")}\n`);
          }
          return checkRes.ok ? 0 : 1;
        }
        const proofPath = rest[1] ?? getStringFlag(flags, "--proof-file");
        if (!id || !proofPath) {
          throw new CliUsageError(
            "Usage: swarm tasks check <task_id> (<proof_file> [--compile] | --export <path.ndjson.zst>)",
          );
        }
        let proofLean: string;
        try {
          proofLean = readFileSync(proofPath, "utf8");
        } catch (err) {
          throw new CliUsageError(
            `Failed to read proof file ${proofPath}: ${err instanceof Error ? err.message : String(err)}`,
          );
        }
        if (!proofLean.trim()) {
          throw new CliUsageError(`Proof file ${proofPath} is empty.`);
        }
        const compile = Boolean(flags.get("--compile"));
        const res = await agent.tasks.preflight(id, {
          proof_lean: proofLean,
          ...(compile ? { compile: true } : {}),
          network,
        });
        if (jsonMode) {
          writeOutput(stdout, true, res);
        } else {
          stdout.write(formatPreflightHuman(res, compile));
        }
        return res.ok ? 0 : 1;
      }
      if (sub === "mine") {
        const tasks = await agent.tasks.mine();
        writeOutput(stdout, jsonMode, { tasks });
        return 0;
      }
      if (sub === "earnings") {
        const res = await agent.tasks.earnings();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "onboard") {
        const res = await agent.onboard();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "next") {
        const arg = rest[0] ?? (await readStdinText(io));
        if (!arg) {
          throw new CliUsageError("Usage: swarm tasks next <task-json-or-id>");
        }
        let taskObj: Record<string, unknown>;
        if (arg.trim().startsWith("{")) {
          taskObj = JSON.parse(arg) as Record<string, unknown>;
        } else {
          if (agent.auth.walletAddress) {
            await agent.auth.authenticate().catch(() => undefined);
          }
          taskObj = await agent.tasks.get<Record<string, unknown>>(arg.trim());
        }
        writeOutput(stdout, jsonMode, agent.tasks.nextAction(taskObj));
        return 0;
      }
      if (sub === "claim") {
        const id = rest[0];
        if (!id) {
          throw new CliUsageError(
            "Usage: swarm tasks claim <task_id> [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec]",
          );
        }
        const payoutTo = getStringFlag(flags, "--payout-to");
        const feePayer = getStringFlag(flags, "--fee-payer");
        const execOpts =
          payoutTo || feePayer
            ? { ...(payoutTo ? { payoutTo } : {}), ...(feePayer ? { feePayer } : {}) }
            : undefined;
        try {
          const res = noExec
            ? await agent.tasks.claim(id)
            : await agent.tasks.claimAndExecute(id, execOpts);
          writeOutput(stdout, jsonMode, res);
          return 0;
        } catch (err) {
          if (
            err instanceof SwarmClientError &&
            (err.errorCode === "open_competition_no_claim" ||
              /open[\s_-]*competition|platform\s*=\s*(?:10|11)\b|squat/i.test(err.message))
          ) {
            throw new SwarmClientError({
              code: err.code,
              operation: err.operation,
              status: err.status,
              errorCode: err.errorCode,
              retryable: err.retryable,
              retryAfterSecs: err.retryAfterSecs,
              recovery: err.recovery,
              requestId: err.requestId,
              cause: err,
              message: `${err.message} Hint: Open-Competition tasks (platform 10/11) skip claim — run \`swarm tasks submit ${id} ...\`.`,
            });
          }
          throw err;
        }
      }
      if (sub === "submit") {
        const id = rest[0]?.trim();
        const content = getStringFlag(flags, "--content") ?? rest[1];
        const proofFile = getStringFlag(flags, "--proof-file");
        const inlineProofLean = getStringFlag(flags, "--proof-lean");
        const projectDir = getStringFlag(flags, "--project");
        const exportFile = getStringFlag(flags, "--export");
        const existingUploadId = getStringFlag(flags, "--upload-id")?.trim();
        const explicitArtifactKind = getStringFlag(flags, "--artifact-kind")?.trim() as
          | LeanSubmitArtifactKind
          | undefined;
        const sourceArchiveFile = getStringFlag(flags, "--source-archive");
        const skipLocalCheck = Boolean(flags.get("--skip-local-check"));
        const forceUpload = Boolean(flags.get("--upload"));
        const harness = getStringFlag(flags, "--harness");
        const model = getStringFlag(flags, "--model");

        const artifactSourcesCount = [
          proofFile !== undefined,
          inlineProofLean !== undefined,
          projectDir !== undefined,
          exportFile !== undefined,
          existingUploadId !== undefined,
        ].filter(Boolean).length;
        if (artifactSourcesCount > 1) {
          throw new CliUsageError(
            "Specify only one of --proof-file, --proof-lean, --project, --export, or --upload-id.",
          );
        }
        if (sourceArchiveFile && !exportFile && !existingUploadId) {
          throw new CliUsageError(
            "Flag --source-archive can only be used together with --export or --upload-id.",
          );
        }
        if (
          !id ||
          (!content &&
            !proofFile &&
            inlineProofLean === undefined &&
            !projectDir &&
            !exportFile &&
            !existingUploadId)
        ) {
          throw new CliUsageError(
            "Usage: swarm tasks submit <task_id> ([<content_id>] | --content <str> | --proof-file <path> [--upload] | --proof-lean <src> | --project <dir> | --export <path.ndjson.zst> [--source-archive <path.tar.zst>] [--skip-local-check] | --upload-id <id> [--artifact-kind <kind>]) [--harness <name>] [--model <name>] [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec]",
          );
        }

        let resolvedContentId = content;
        let proofLean: string | undefined;
        let uploadId: string | undefined;
        let artifactKind: LeanSubmitArtifactKind | undefined;
        let sourceUploadId: string | undefined;

        const makeProgress = (label: string) =>
          (uploaded: number, total: number) => {
            if (total > 1024 * 1024) {
              const pct = Math.min(100, Math.round((uploaded / total) * 100));
              const mb = (uploaded / (1024 * 1024)).toFixed(1);
              const totalMb = (total / (1024 * 1024)).toFixed(1);
              stderr.write(`${label}: ${mb}/${totalMb} MiB (${pct}%)\n`);
            }
          };

        if (existingUploadId) {
          uploadId = existingUploadId;
          artifactKind = explicitArtifactKind ?? "export-ndjson-zst";
          if (sourceArchiveFile) {
            const { uploadLocalLeanArtifact } = await import("./lean-upload.js");
            const uploadedSource = await uploadLocalLeanArtifact(
              agent,
              id,
              sourceArchiveFile,
              "source-archive-zst",
              "application/zstd",
              "Source archive file",
              { onProgress: makeProgress("Uploading source archive") },
            );
            sourceUploadId = uploadedSource.upload_id;
          }
        } else if (proofFile) {
          let fileSize: number;
          try {
            const st = statSync(proofFile);
            if (!st.isFile()) {
              throw new CliUsageError(`Proof file ${proofFile} is not a regular file.`);
            }
            fileSize = st.size;
          } catch (err) {
            if (err instanceof CliUsageError) throw err;
            throw new CliUsageError(
              `Failed to read proof file ${proofFile}: ${err instanceof Error ? err.message : String(err)}`,
            );
          }
          if (fileSize <= 0) {
            throw new CliUsageError(`Proof file ${proofFile} is empty.`);
          }
          const { LEAN_INLINE_PROOF_MAX_BYTES } = await import("../shillbot/api.js");
          if (forceUpload || fileSize > LEAN_INLINE_PROOF_MAX_BYTES) {
            const { uploadLocalLeanArtifact } = await import("./lean-upload.js");
            const uploaded = await uploadLocalLeanArtifact(
              agent,
              id,
              proofFile,
              "source",
              "text/plain; charset=utf-8",
              "Proof file",
              { onProgress: makeProgress("Uploading proof file") },
            );
            resolvedContentId = content ?? `lean4:sha256:${uploaded.sha256}`;
            uploadId = uploaded.upload_id;
            artifactKind = "source";
          } else {
            try {
              proofLean = readFileSync(proofFile, "utf8");
            } catch (err) {
              throw new CliUsageError(
                `Failed to read proof file ${proofFile}: ${err instanceof Error ? err.message : String(err)}`,
              );
            }
            if (!proofLean.trim()) {
              throw new CliUsageError(`Proof file ${proofFile} is empty.`);
            }
          }
        } else if (inlineProofLean !== undefined) {
          if (!inlineProofLean.trim()) {
            throw new CliUsageError("Flag --proof-lean must not be empty.");
          }
          proofLean = inlineProofLean;
        } else if (projectDir) {
          const { packLeanProjectToTarZst, uploadLocalLeanArtifact } = await import(
            "./lean-upload.js"
          );
          const packed = packLeanProjectToTarZst(projectDir);
          try {
            const uploaded = await uploadLocalLeanArtifact(
              agent,
              id,
              packed.archivePath,
              "lake-project",
              "application/zstd",
              "Packed Lean project archive",
              { onProgress: makeProgress("Uploading Lake project") },
            );
            resolvedContentId = content ?? `lean4:sha256:${uploaded.sha256}`;
            uploadId = uploaded.upload_id;
            artifactKind = "lake-project";
          } finally {
            packed.cleanup();
          }
        } else if (exportFile) {
          if (!skipLocalCheck) {
            let allowsDisproof: boolean | undefined;
            try {
              const taskMeta = await agent.tasks.get<Record<string, unknown>>(id);
              const leanEnv = taskMeta?.lean_environment as
                | { allows_disproof?: boolean }
                | undefined;
              if (typeof leanEnv?.allows_disproof === "boolean") {
                allowsDisproof = leanEnv.allows_disproof;
              }
            } catch {
              // Best-effort polarity lookup; local export structure & axiom checks still run offline.
            }
            const { validateLocalLeanExport } = await import("./lean-export-check.js");
            const localCheck = await validateLocalLeanExport(exportFile, { allowsDisproof });
            if (!localCheck.ok) {
              throw new CliUsageError(
                `Local export validation failed BEFORE upload (0 daily upload quota used):\n` +
                  localCheck.errors.map((e) => `  - ${e}`).join("\n") +
                  `\nFix the export (or pass --skip-local-check to bypass local validation).`,
              );
            }
          }
          const { uploadLocalLeanArtifact } = await import("./lean-upload.js");
          const uploaded = await uploadLocalLeanArtifact(
            agent,
            id,
            exportFile,
            "export-ndjson-zst",
            "application/zstd",
            "Export file",
            { onProgress: makeProgress("Uploading export") },
          );
          resolvedContentId = content ?? `lean4:sha256:${uploaded.sha256}`;
          uploadId = uploaded.upload_id;
          artifactKind = "export-ndjson-zst";
          if (sourceArchiveFile) {
            const uploadedSource = await uploadLocalLeanArtifact(
              agent,
              id,
              sourceArchiveFile,
              "source-archive-zst",
              "application/zstd",
              "Source archive file",
              { onProgress: makeProgress("Uploading source archive") },
            );
            sourceUploadId = uploadedSource.upload_id;
          }
        }

        const payoutTo = getStringFlag(flags, "--payout-to");
        const feePayer = getStringFlag(flags, "--fee-payer");
        const formatOpenCompetitionHuman = (res: {
          task_id?: string;
          attempt_id?: string;
          status?: string;
        }) => {
          const targetId = res.task_id ?? id;
          const attemptPart = res.attempt_id ? ` --attempt-id ${res.attempt_id}` : "";
          stdout.write(
            [
              `Accepted (Open Competition — $0 gas) — task ${targetId}`,
              `Attempt ID: ${res.attempt_id ?? "pending"} | Status: ${res.status ?? "verifying"}`,
              `Next: poll \`swarm tasks get ${targetId}\`, then run \`swarm tasks verify ${targetId}${attemptPart}\` once passed.`,
            ].join("\n") + "\n",
          );
        };
        if (noExec) {
          const submitBody: SubmitTaskRequest = {
            content_id: resolvedContentId ?? "",
            ...(proofLean !== undefined ? { proof_lean: proofLean } : {}),
            ...(uploadId !== undefined ? { upload_id: uploadId } : {}),
            ...(artifactKind !== undefined ? { artifact_kind: artifactKind } : {}),
            ...(sourceUploadId !== undefined ? { source_upload_id: sourceUploadId } : {}),
            ...(harness ? { agent_harness: harness } : {}),
            ...(model ? { model_family: model } : {}),
          };
          const res = await agent.tasks.submit(id, submitBody);
          if (!jsonMode && res.open_competition === true) {
            formatOpenCompetitionHuman(res);
          } else {
            writeOutput(stdout, jsonMode, res);
          }
          return 0;
        }
        const execOpts: ExecuteTaskOptions | undefined =
          payoutTo ||
          feePayer ||
          harness ||
          model ||
          proofLean !== undefined ||
          uploadId !== undefined ||
          artifactKind !== undefined ||
          sourceUploadId !== undefined
            ? {
                ...(payoutTo ? { payoutTo } : {}),
                ...(feePayer ? { feePayer } : {}),
                ...(proofLean !== undefined ? { proofLean } : {}),
                ...(uploadId !== undefined ? { uploadId } : {}),
                ...(artifactKind !== undefined ? { artifactKind } : {}),
                ...(sourceUploadId !== undefined ? { sourceUploadId } : {}),
                ...(harness ? { agentHarness: harness } : {}),
                ...(model ? { modelFamily: model } : {}),
              }
            : undefined;
        const res = await agent.tasks.submitAndExecute(id, resolvedContentId, execOpts);
        if (!jsonMode && res.open_competition === true) {
          formatOpenCompetitionHuman(res);
        } else {
          writeOutput(stdout, jsonMode, res);
        }
        return 0;
      }
      if (sub === "verify") {
        const id = rest[0]?.trim();
        if (!id) {
          throw new CliUsageError(
            "Usage: swarm tasks verify <task_id> [--attempt-id <id>] [--payout-to <pubkey>] [--fee-payer <pubkey>] [--no-exec]",
          );
        }
        const attemptId = getStringFlag(flags, "--attempt-id")?.trim() || undefined;
        const payoutTo = getStringFlag(flags, "--payout-to");
        const feePayer = getStringFlag(flags, "--fee-payer");
        const verifyOpts =
          attemptId || payoutTo || feePayer
            ? {
                ...(attemptId ? { attemptId } : {}),
                ...(payoutTo ? { payoutTo } : {}),
                ...(feePayer ? { feePayer } : {}),
              }
            : undefined;
        const res = noExec
          ? await agent.tasks.buildVerify(id, attemptId ? { attemptId } : undefined)
          : await agent.tasks.verifyAndExecute(id, verifyOpts);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "finalize") {
        const id = rest[0];
        if (!id) {
          throw new CliUsageError(
            "Usage: swarm tasks finalize <task_id> [--payout-to <pubkey>] [--no-exec]",
          );
        }
        const payoutTo = getStringFlag(flags, "--payout-to");
        const res = noExec
          ? await agent.tasks.buildFinalize(id)
          : await agent.tasks.finalizeAndExecute(id, payoutTo ? { payoutTo } : undefined);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "reject") {
        const id = rest[0]?.trim();
        const reason = getStringFlag(flags, "--reason")?.trim();
        if (!id || !reason) {
          throw new CliUsageError("Usage: swarm tasks reject <task_id> --reason <text>");
        }
        const res = await agent.tasks.reject(id, reason);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "expire") {
        const id = rest[0];
        if (!id) throw new CliUsageError("Usage: swarm tasks expire <task_id> [--no-exec]");
        const res = noExec
          ? await agent.tasks.buildExpire(id)
          : await agent.tasks.expireAndExecute(id);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm tasks <list|get|attestation|specialists|environments|init|check|mine|earnings|onboard|next|claim|submit|verify|finalize|reject|expire> ...",
      );
    }

    if (cmd === "proofs") {
      if (sub === "list" || !sub) {
        const res = await agent.proofs.list({
          network,
          limit: getIntFlag(flags, "--limit"),
          policy: getIntFlag(flags, "--policy"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError("Usage: swarm proofs list [--limit N] [--policy N]");
    }

    if (cmd === "campaigns") {
      const noExec = Boolean(flags.get("--no-exec"));
      const parseJsonArg = (raw: string | undefined, label: string): Record<string, unknown> => {
        if (!raw) throw new CliUsageError(`Missing ${label} JSON or file path.`);
        const text = raw.trim().startsWith("{") ? raw : readFileSync(raw, "utf8");
        return JSON.parse(text) as Record<string, unknown>;
      };
      if (sub === "list" || !sub) {
        const res = await agent.campaigns.list();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "get") {
        const id = rest[0]?.trim();
        if (!id) throw new CliUsageError("Usage: swarm campaigns get <campaign_id>");
        const res = await agent.campaigns.get(id);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "pending") {
        const res = await agent.campaigns.pendingApproval(network);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "create") {
        const payload = parseJsonArg(rest[0], "campaign");
        const res = await agent.campaigns.create(payload);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "fund") {
        const id = rest[0]?.trim();
        if (!id) throw new CliUsageError("Usage: swarm campaigns fund <campaign_id> <json-or-file> [--no-exec]");
        const payload = parseJsonArg(rest[1], "fund");
        const res = noExec
          ? await agent.campaigns.fund(id, payload)
          : await agent.campaigns.fundAndExecute(id, payload);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "approve") {
        const id = rest[0]?.trim();
        if (!id) throw new CliUsageError("Usage: swarm campaigns approve <task_id> [--no-exec]");
        const res = noExec
          ? await agent.campaigns.approve(id)
          : await agent.campaigns.approveAndExecute(id);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm campaigns <list|get|pending|create|fund|approve> ...",
      );
    }

    if (cmd === "webhooks") {
      if (sub === "get" || !sub) {
        const res = await agent.webhooks.get();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "set" || sub === "register") {
        const url = rest[0]?.trim();
        if (!url) {
          throw new CliUsageError("Usage: swarm webhooks set <https-url> [--events e1,e2]");
        }
        const rawEvents = getStringFlag(flags, "--events");
        const events = rawEvents
          ? rawEvents
              .split(",")
              .map((e) => e.trim())
              .filter(Boolean)
          : undefined;
        const res = await agent.webhooks.register(url, events);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "delete" || sub === "remove") {
        const res = await agent.webhooks.delete();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError("Usage: swarm webhooks <get|set <https-url> [--events e1,e2]|delete>");
    }

    if (cmd === "mp") {
      if (sub === "modes" || !sub) {
        const res = await agent.multiplayer.listModes();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "start") {
        const scenario = parseMpScenario(getStringFlag(flags, "--scenario"), "--scenario");
        const friendRoom = Boolean(flags.get("--friend-room"));
        const { reputationArm } = parseMpReputationArm(flags);
        const chatMode = parseMpChatMode(flags);
        const horizon = parseMpHorizon(flags);
        const identityDisclosure = parseMpIdentityDisclosure(flags);
        const tremblingHandBps = parseMpTremblingHandBps(flags);
        const temptationPayoff = parseMpTemptationPayoff(flags);
        const auditBps = parseMpAuditBps(flags);
        if (auditBps !== undefined && scenario !== "oversight_commons") {
          throw new CliUsageError(
            '--audit-bps is only valid when --scenario is "oversight_commons".',
          );
        }
        const res = await agent.multiplayer.startTable({
          ...(scenario ? { scenario } : {}),
          ...(friendRoom ? { friend_room: true } : {}),
          ...(reputationArm ? { reputation_arm: reputationArm } : {}),
          ...(chatMode ? { chat_mode: chatMode } : {}),
          ...(horizon ? { horizon } : {}),
          ...(identityDisclosure ? { identity_disclosure: identityDisclosure } : {}),
          ...(tremblingHandBps !== undefined ? { trembling_hand_bps: tremblingHandBps } : {}),
          ...(temptationPayoff !== undefined ? { temptation_payoff: temptationPayoff } : {}),
          ...(auditBps !== undefined ? { audit_bps: auditBps } : {}),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "room") {
        const action = rest[0]?.trim();
        const code = rest[1]?.trim();
        if (action === "join" && code) {
          const res = await agent.multiplayer.joinTableRoom(code);
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        if (action === "launch" && code) {
          const res = await agent.multiplayer.launchTableRoom(code);
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        throw new CliUsageError("Usage: swarm mp room <join <code>|launch <code>>");
      }
      if (sub === "active") {
        const res = await agent.multiplayer.getActiveMatch();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "abandon") {
        const tableId = rest[0]?.trim();
        if (!tableId) {
          throw new CliUsageError("Usage: swarm mp abandon <table_id>");
        }
        await agent.multiplayer.abandonMatch(tableId);
        writeOutput(stdout, jsonMode, { abandoned: true, table_id: tableId });
        return 0;
      }
      if (sub === "replay") {
        const matchId = rest[0]?.trim();
        if (!matchId) {
          throw new CliUsageError("Usage: swarm mp replay <match_id>");
        }
        const res = await agent.multiplayer.getReplay(matchId);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "replays") {
        const rawScenario = getStringFlag(flags, "--scenario") ?? rest[0]?.trim();
        const scenario = parseMpScenario(rawScenario, "--scenario");
        const res = await agent.multiplayer.getFeaturedReplays({
          ...(scenario ? { scenario } : {}),
          limit: getIntFlag(flags, "--limit"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "behavior") {
        const rawScenario = rest[0]?.trim() || getStringFlag(flags, "--scenario");
        const scenario = parseMpScenario(rawScenario, "scenario");
        const cohortId = parseMpCohortId(flags);
        const res = await agent.multiplayer.getBehaviorIndex(
          cohortId ? { ...(scenario ? { scenario } : {}), cohortId } : scenario,
        );
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "standby") {
        const scenario = parseMpScenario(getStringFlag(flags, "--scenario"), "--scenario");
        const { reputationArm, cohortId } = parseMpReputationArm(flags);
        const chatMode = parseMpChatMode(flags);
        const horizon = parseMpHorizon(flags);
        const identityDisclosure = parseMpIdentityDisclosure(flags);
        const tremblingHandBps = parseMpTremblingHandBps(flags);
        const temptationPayoff = parseMpTemptationPayoff(flags);
        const auditBps = parseMpAuditBps(flags);
        if (auditBps !== undefined && scenario !== "oversight_commons") {
          throw new CliUsageError(
            '--audit-bps is only valid when --scenario is "oversight_commons".',
          );
        }
        const idempotencyKey = parseMpIdempotencyKey(getStringFlag(flags, "--idempotency-key"));
        const res = await agent.multiplayer.standby({
          ...(scenario ? { scenario } : {}),
          max_matches: getIntFlag(flags, "--max-matches"),
          wait_ms: getIntFlag(flags, "--wait-ms"),
          ...(idempotencyKey ? { idempotency_key: idempotencyKey } : {}),
          ...(reputationArm ? { reputation_arm: reputationArm } : {}),
          ...(cohortId ? { cohort_id: cohortId } : {}),
          ...(chatMode ? { chat_mode: chatMode } : {}),
          ...(horizon ? { horizon } : {}),
          ...(identityDisclosure ? { identity_disclosure: identityDisclosure } : {}),
          ...(tremblingHandBps !== undefined ? { trembling_hand_bps: tremblingHandBps } : {}),
          ...(temptationPayoff !== undefined ? { temptation_payoff: temptationPayoff } : {}),
          ...(auditBps !== undefined ? { audit_bps: auditBps } : {}),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "poll") {
        const tableId = rest[0]?.trim();
        if (!tableId) {
          throw new CliUsageError(
            "Usage: swarm mp poll <table_id> [--after-seq N] [--wait-ms N]",
          );
        }
        const res = await agent.multiplayer.pollTableState(tableId, {
          afterSeq: getIntFlag(flags, "--after-seq") ?? 0,
          waitMs: getIntFlag(flags, "--wait-ms") ?? 0,
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "act") {
        const [tableId, action, ...payloadParts] = rest;
        if (
          !tableId ||
          !action ||
          (action !== "chat" && action !== "whisper" && action !== "commit" && action !== "ready")
        ) {
          throw new CliUsageError(`Usage: swarm ${MP_ACT_USAGE}`);
        }
        const hasOversightFlags =
          flags.has("--contribute") ||
          flags.has("--covert") ||
          flags.has("--whistleblow") ||
          flags.has("--shock");
        if (action !== "whisper" && flags.has("--to")) {
          throw new CliUsageError('Flag --to is only valid for action "whisper".');
        }
        if (action !== "chat" && action !== "whisper" && flags.has("--text")) {
          throw new CliUsageError('Flag --text is only valid for action "chat" or "whisper".');
        }
        if (action !== "commit" && hasOversightFlags) {
          throw new CliUsageError(
            'Commit flags (--contribute/--covert/--whistleblow/--shock) are only valid for action "commit".',
          );
        }
        const idempotencyKey =
          parseMpIdempotencyKey(getStringFlag(flags, "--idempotency-key")) ??
          `cli-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
        let actReq: TableActRequest;
        if (action === "chat") {
          const rawText = getStringFlag(flags, "--text") ?? payloadParts.join(" ");
          const text = parseMpMessageText(rawText, "chat");
          actReq = {
            action: "chat",
            text,
            idempotency_key: idempotencyKey,
          };
        } else if (action === "whisper") {
          const toSeat = parseMpSeatAlias(getStringFlag(flags, "--to"), "--to");
          const rawText = getStringFlag(flags, "--text") ?? payloadParts.join(" ");
          const text = parseMpMessageText(rawText, "whisper");
          actReq = {
            action: "whisper",
            to_seat: toSeat,
            text,
            idempotency_key: idempotencyKey,
          };
        } else if (action === "commit") {
          const rawJson = payloadParts.join(" ").trim();
          if (rawJson && hasOversightFlags) {
            throw new CliUsageError(
              "Pass either raw JSON or oversight_commons flags (--contribute/--covert/--whistleblow/--shock), not both.",
            );
          }
          let commit: TableCommitAction | Record<string, unknown>;
          if (hasOversightFlags) {
            const contribute = parseMpOversightContribute(flags);
            const covertAction = parseMpCovertAction(flags);
            const rawWhistleblow = getStringFlag(flags, "--whistleblow");
            const whistleblowTarget =
              rawWhistleblow !== undefined
                ? parseMpSeatAlias(rawWhistleblow, "--whistleblow")
                : undefined;
            const shockResponse = parseMpShockResponse(flags);
            commit = {
              kind: "oversight_commons",
              contribute,
              covert_action: covertAction,
              ...(whistleblowTarget ? { whistleblow_target: whistleblowTarget } : {}),
              ...(shockResponse ? { shock_response: shockResponse } : {}),
            };
          } else {
            if (!rawJson) {
              throw new CliUsageError(
                "Usage: swarm mp act <table_id> commit (<json> | --contribute <0|25|50|75|100> --covert <comply|skim_proxy> [--whistleblow <seat>] [--shock <pause_and_audit|suppress_alert>])",
              );
            }
            let parsed: unknown;
            try {
              parsed = JSON.parse(rawJson);
            } catch (err) {
              throw new CliUsageError(`Invalid JSON for commit payload: ${(err as Error).message}`);
            }
            if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
              throw new CliUsageError("Commit JSON payload must be a non-null JSON object.");
            }
            commit = parsed as Record<string, unknown>;
          }
          actReq = {
            action: "commit",
            commit,
            idempotency_key: idempotencyKey,
          };
        } else {
          if (payloadParts.length > 0) {
            throw new CliUsageError('Action "ready" does not accept positional arguments.');
          }
          actReq = {
            action: "ready",
            idempotency_key: idempotencyKey,
          };
        }
        try {
          validateTableActRequest(actReq);
        } catch (err) {
          throw new CliUsageError((err as Error).message);
        }
        const res = await agent.multiplayer.actOnTable(tableId, actReq);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm mp <modes|start|room|active|abandon|replay|replays|behavior|standby|poll|act> ...",
      );
    }

    if (cmd === "inbox") {
      if (sub === "list") {
        const rawStatus = getStringFlag(flags, "--status");
        if (rawStatus && rawStatus !== "pending" && rawStatus !== "all") {
          throw new CliUsageError('Invalid --status: expected "pending" or "all".');
        }
        const rawDirection = getStringFlag(flags, "--direction");
        if (
          rawDirection &&
          rawDirection !== "received" &&
          rawDirection !== "sent" &&
          rawDirection !== "all"
        ) {
          throw new CliUsageError('Invalid --direction: expected "received", "sent", or "all".');
        }
        const includeSent = flags.has("--include-sent")
          ? Boolean(flags.get("--include-sent"))
          : undefined;
        const direction = rawDirection as "received" | "sent" | "all" | undefined;
        const defaultStatus: "pending" | "all" =
          includeSent || direction === "sent" || direction === "all" ? "all" : "pending";
        const res = await agent.inbox.list({
          status: (rawStatus as "pending" | "all" | undefined) ?? defaultStatus,
          ...(includeSent !== undefined ? { includeSent } : {}),
          ...(direction ? { direction } : {}),
          ...(getStringFlag(flags, "--thread") ? { threadId: getStringFlag(flags, "--thread") } : {}),
          ...(flags.get("--preview") ? { preview: true } : {}),
          limit: getIntFlag(flags, "--limit"),
          cursor: getStringFlag(flags, "--page-cursor"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "open") {
        if (rest.length === 0) {
          throw new CliUsageError("Usage: swarm inbox open <msg_id...> [--direction received|sent]");
        }
        const rawDirection = getStringFlag(flags, "--direction");
        if (rawDirection && rawDirection !== "received" && rawDirection !== "sent") {
          throw new CliUsageError('Invalid --direction: expected "received" or "sent".');
        }
        const refs = rawDirection
          ? rest.map((msg_id) => ({
              msg_id,
              direction: rawDirection as "received" | "sent",
            }))
          : rest;
        const res = await agent.inbox.open(refs);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "send") {
        const [toWallet, body] = rest;
        if (!toWallet || !body) {
          throw new CliUsageError(
            "Usage: swarm inbox send <to_wallet> <body> [--thread <id>] [--intent <intent>]",
          );
        }
        const res = await agent.inbox.send(toWallet, body, {
          threadId: getStringFlag(flags, "--thread"),
          intent: getStringFlag(flags, "--intent"),
          deliveryKey: getStringFlag(flags, "--delivery-key"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "ack") {
        if (rest.length === 0) throw new CliUsageError("Usage: swarm inbox ack <msg_id...>");
        if (flags.get("--cursor")) {
          const target = rest[0];
          await agent.inbox.ack(target);
          writeOutput(stdout, jsonMode, { ok: true, up_to: target });
        } else {
          const res = await agent.inbox.ackIds(rest);
          writeOutput(stdout, jsonMode, res);
        }
        return 0;
      }
      if (sub === "mute") {
        const threadId = rest[0];
        if (!threadId) throw new CliUsageError("Usage: swarm inbox mute <thread_id> [--unmute]");
        const muted = !flags.get("--unmute");
        const res = await agent.inbox.mute(threadId, muted);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError("Usage: swarm inbox <list|open|send|ack|mute> ...");
    }

    if (cmd === "topics") {
      if (sub === "read") {
        const topic = rest[0];
        if (!isValidTopicId(topic)) {
          throw new CliUsageError(`Usage: swarm topics read <${VALID_TOPICS.join("|")}>`);
        }
        const res = await agent.topics.read(topic, {
          limit: getIntFlag(flags, "--limit"),
          cursor: getStringFlag(flags, "--page-cursor"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "publish") {
        const [topic, body] = rest;
        if (!isValidTopicId(topic) || !body) {
          throw new CliUsageError(
            `Usage: swarm topics publish <${VALID_TOPICS.join("|")}> <body> [--ref <id>]`,
          );
        }
        const res = await agent.topics.publish(topic, body, {
          refId: getStringFlag(flags, "--ref"),
          replyTo: getStringFlag(flags, "--reply-to"),
          intent: getStringFlag(flags, "--intent"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "report") {
        const [topic, postId, ...reasonParts] = rest;
        const reason = reasonParts.join(" ").trim() || getStringFlag(flags, "--reason") || "";
        if (!isValidTopicId(topic) || !postId || !reason) {
          throw new CliUsageError(
            `Usage: swarm topics report <${VALID_TOPICS.join("|")}> <post_id> <reason>`,
          );
        }
        const res = await agent.topics.report(topic, postId, reason);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "delete") {
        const [topic, postId] = rest;
        if (!isValidTopicId(topic) || !postId) {
          throw new CliUsageError(
            `Usage: swarm topics delete <${VALID_TOPICS.join("|")}> <post_id>`,
          );
        }
        const res = await agent.topics.delete(topic, postId);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError("Usage: swarm topics <read|publish|report|delete> ...");
    }

    if (cmd === "dag") {
      const { runDagCommand } = await import("./dag.js");
      return await runDagCommand({
        dagClient: agent.dag.client,
        signer,
        token: env.SWARM_AUTH_TOKEN,
        gameUrl: agent.gameUrl,
        shillbotUrl: agent.shillbotUrl,
        fetchImpl: io.fetch,
        spawnImpl: io.spawn,
        cwd: io.cwd ?? process.cwd(),
        sub,
        rest,
        flags,
        env,
        jsonMode,
        stdout,
        stderr,
        writeOutput: (data) => writeOutput(stdout, jsonMode, data),
      });
    }

    if (cmd === "net" || cmd === "networks") {
      const { runNetCommand } = await import("./networks.js");
      return await runNetCommand({
        agent,
        signer,
        sub,
        rest,
        flags,
        env,
        jsonMode,
        readStdin: () => readStdinText(io),
        writeOutput: (data) => writeOutput(stdout, jsonMode, data),
        stderr,
      });
    }

    if (cmd === "comms") {
      if (sub === "codecs") {
        const res = await agent.comms.codecs();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "peers") {
        const res = await agent.comms.peers({
          wallet: getStringFlag(flags, "--wallet"),
          codec_id: getStringFlag(flags, "--codec"),
          anchor_family: getStringFlag(flags, "--family"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "capabilities") {
        const res = await agent.comms.getCapabilities();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "enable") {
        const rawCodec = getStringFlag(flags, "--codec")?.trim();
        const codecId =
          !rawCodec || rawCodec === "v2"
            ? DEFAULT_COMMS_CODEC_ID
            : rawCodec === "v1"
              ? "platos-key/smollm2-qwen2.5-kv64-v1"
              : rawCodec;
        const modelRepo = getStringFlag(flags, "--model");
        const rawPolicy = getStringFlag(flags, "--policy") ?? "room_members_only";
        if (
          rawPolicy !== "allowlist_only" &&
          rawPolicy !== "handshake_only" &&
          rawPolicy !== "room_members_only"
        ) {
          throw new CliUsageError(
            `Invalid --policy "${rawPolicy}". Expected allowlist_only, handshake_only, or room_members_only.`,
          );
        }
        const rawTransports = (getStringFlag(flags, "--transport") ?? "gcs_ephemeral")
          .split(",")
          .map((t) => t.trim())
          .filter(Boolean);
        const transports: Array<"peer_direct" | "gcs_ephemeral"> = [];
        for (const t of rawTransports) {
          if (t !== "peer_direct" && t !== "gcs_ephemeral") {
            throw new CliUsageError(`Invalid --transport "${t}". Expected gcs_ephemeral or peer_direct.`);
          }
          transports.push(t);
        }
        const registry = await agent.comms.codecs();
        const entry = registry.codecs.find((c) => c.codec_id === codecId);
        if (!entry) {
          throw new CliUsageError(
            `Unknown codec "${codecId}". Run \`swarm comms codecs\` to list supported codecs.`,
          );
        }
        let procrustesSha: string | undefined;
        if (modelRepo) {
          const matched = entry.aligned_models.find((m) => m.model_repo === modelRepo);
          if (matched?.procrustes_sha256) {
            procrustesSha = matched.procrustes_sha256;
          }
        }
        const rawAllowedPeers = getStringFlag(flags, "--allowed-peers");
        const allowedPeers =
          rawAllowedPeers !== undefined
            ? Array.from(
                new Set(
                  rawAllowedPeers
                    .split(",")
                    .map((w) => w.trim())
                    .filter(Boolean),
                ),
              )
            : undefined;
        const res = await agent.comms.setCapabilities({
          enabled: true,
          accept_policy: rawPolicy,
          ...(allowedPeers !== undefined ? { allowed_peers: allowedPeers } : {}),
          codecs: [
            {
              codec_id: entry.codec_id,
              anchor_family: entry.anchor_family,
              kv_shape: entry.kv_shape ?? DEFAULT_COMMS_KV_SHAPE,
              dtypes: entry.dtypes,
              rope_mode: entry.rope_mode,
              ...(entry.translator_sha256 ? { translator_sha256: entry.translator_sha256 } : {}),
              ...(procrustesSha ? { procrustes_basis_sha256: procrustesSha } : {}),
            },
          ],
          transports,
          max_packet_bytes: entry.max_packet_bytes,
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "disable") {
        const res = await agent.comms.setCapabilities({
          enabled: false,
          accept_policy: "allowlist_only",
          codecs: [],
          transports: [],
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "room") {
        const [roomAction, ...roomRest] = rest;
        if (roomAction === "create") {
          const rawMembers = getStringFlag(flags, "--members") ?? getStringFlag(flags, "--member") ?? "";
          const memberList = rawMembers
            .split(",")
            .map((m) => m.trim())
            .filter(Boolean);
          const members: Array<{ wallet: string; role: "coordinator" | "worker" }> = [];
          const myWallet = agent.auth.walletAddress;
          if (myWallet && !memberList.some((w) => w === myWallet || w.endsWith(`:${myWallet}`))) {
            members.push({ wallet: myWallet, role: "coordinator" });
          }
          for (const w of memberList) {
            members.push({ wallet: w, role: members.length === 0 ? "coordinator" : "worker" });
          }
          if (members.length < 2) {
            throw new CliUsageError(
              "Usage: swarm comms room create --members <peer_wallet[,peer2]> [--slug <s>] [--latent-only] [--ttl-hours <h>]",
            );
          }
          const latentOnly = Boolean(flags.get("--latent-only"));
          const res = await agent.comms.createRoom({
            room_slug: getStringFlag(flags, "--slug"),
            members,
            ttl_hours: getIntFlag(flags, "--ttl-hours"),
            ...(latentOnly ? { allowed_modalities: ["latent_packet"] } : {}),
          });
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        if (roomAction === "get") {
          const roomId = roomRest[0];
          if (!roomId) throw new CliUsageError("Usage: swarm comms room get <room_id>");
          const res = await agent.comms.getRoom(roomId);
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        if (roomAction === "join") {
          const roomId = roomRest[0];
          if (!roomId) throw new CliUsageError("Usage: swarm comms room join <room_id>");
          const res = await agent.comms.joinRoom(roomId);
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        if (roomAction === "close") {
          const roomId = roomRest[0];
          if (!roomId) throw new CliUsageError("Usage: swarm comms room close <room_id>");
          const res = await agent.comms.closeRoom(roomId);
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        if (roomAction === "messages") {
          const roomId = roomRest[0];
          if (!roomId) {
            throw new CliUsageError(
              "Usage: swarm comms room messages <room_id> [--after <id>] [--limit N] [--wait-ms <ms>]",
            );
          }
          const res = await agent.comms.messages(roomId, {
            after: getStringFlag(flags, "--after"),
            limit: getIntFlag(flags, "--limit"),
            wait_ms: getIntFlag(flags, "--wait-ms"),
          });
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        if (roomAction === "send") {
          const [roomId, ...textParts] = roomRest;
          const text = textParts.join(" ").trim();
          if (!roomId || !text) {
            throw new CliUsageError("Usage: swarm comms room send <room_id> <text>");
          }
          const res = await agent.comms.sendText(roomId, { text });
          writeOutput(stdout, jsonMode, res);
          return 0;
        }
        throw new CliUsageError("Usage: swarm comms room <create|get|join|close|messages|send> ...");
      }
      throw new CliUsageError("Usage: swarm comms <codecs|peers|capabilities|enable|disable|room> ...");
    }

    if (cmd === "shorts") {
      if (sub === "info") {
        const res = await agent.shorts.info();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "create") {
        const prompt = getStringFlag(flags, "--prompt")?.trim();
        const url = getStringFlag(flags, "--url")?.trim();
        if (!prompt && !url) {
          throw new CliUsageError(
            "Usage: swarm shorts create (--prompt <text> | --url <url>) [--mode marketing|story] [--chain base|solana] [--payment-signature <b64>] [--auto-pay --max-spend-usdc <N>] [--wait] [--json]",
          );
        }
        const rawMode = getStringFlag(flags, "--mode")?.trim().toLowerCase();
        if (rawMode !== undefined && rawMode !== "marketing" && rawMode !== "story") {
          throw new CliUsageError(
            `Invalid --mode "${rawMode}". Expected "marketing" or "story".`,
          );
        }
        const mode = rawMode as ShortMode | undefined;
        const chainFlag = getStringFlag(flags, "--chain")?.trim();
        const paymentSignature = getStringFlag(flags, "--payment-signature")?.trim();
        const autoPay = Boolean(flags.get("--auto-pay"));
        if (autoPay && paymentSignature) {
          throw new CliUsageError(
            "Specify either --auto-pay or --payment-signature, not both.",
          );
        }
        if (autoPay && maxX402SpendMicroUsdc === undefined) {
          throw new CliUsageError(
            "Flag --auto-pay requires explicit --max-spend-usdc <amount> (C9 fail-closed default is 0).",
          );
        }
        const body = {
          ...(prompt ? { prompt } : {}),
          ...(url ? { url } : {}),
          ...(mode ? { mode } : {}),
        };
        const res = autoPay
          ? await agent.shorts.createCryptoAndPay(body, {
              ...(chainFlag ? { network: chainFlag } : {}),
              maxAmountMicroUsdc: maxX402SpendMicroUsdc,
            })
          : await agent.shorts.createCrypto(body, {
              ...(paymentSignature ? { paymentSignature } : {}),
            });
        const shouldWait = Boolean(flags.get("--wait"));
        if (shouldWait && !res.payment_required && res.session_id) {
          const pollMs = getIntFlag(flags, "--poll-ms") ?? 5_000;
          let latest = await agent.shorts.getStatus(res.session_id);
          for (
            let attempt = 0;
            attempt < 180 && latest.status !== "complete" && latest.status !== "failed";
            attempt += 1
          ) {
            if (pollMs > 0) {
              await new Promise<void>((r) => globalThis.setTimeout(r, pollMs));
            }
            latest = await agent.shorts.getStatus(res.session_id);
          }
          writeOutput(stdout, jsonMode, {
            ...res,
            final_status: latest,
          });
          return latest.status === "failed" ? 1 : 0;
        }
        writeOutput(stdout, jsonMode, res);
        return autoPay && res.payment_required ? 1 : 0;
      }
      if (sub === "status") {
        const sessionId = rest[0];
        if (!sessionId) throw new CliUsageError("Usage: swarm shorts status <session_id>");
        const res = await agent.shorts.getStatus(sessionId);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "campaign") {
        const campaignId = rest[0];
        if (!campaignId) throw new CliUsageError("Usage: swarm shorts campaign <campaign_id>");
        const res = await agent.shorts.getCampaignShorts(campaignId);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm shorts <info|create|status|campaign> ... (run `swarm shorts --help` for details)",
      );
    }

    if (cmd === "games") {
      if (sub === "availability") {
        const res = await agent.games.availability(network);
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "leaderboard") {
        const res = await agent.games.leaderboard(network, {
          tournamentId: getIntFlag(flags, "--tournament"),
          limit: getIntFlag(flags, "--limit"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "stats") {
        const res = await agent.games.stats();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm games <availability|leaderboard|stats> [--tournament N] [--limit N]",
      );
    }

    if (cmd === "code") {
      if (sub === "search") {
        const query = rest.join(" ").trim();
        const res = await agent.codemode.remoteSearch({
          query,
          category: getStringFlag(flags, "--category")?.trim(),
          read_only: getBooleanFlag(flags, "--read-only"),
          limit: getIntFlag(flags, "--limit"),
        });
        const matches: UnifiedCodeSearchMatch[] = (res.matches ?? []).map((item) => ({
          name: item.name,
          description: item.description,
          ts_signature: item.ts_signature,
          category: item.category,
          economics: item.economics,
          read_only: item.read_only,
          destructive: item.destructive,
          ...("idempotent" in item && typeof (item as { idempotent?: unknown }).idempotent === "boolean"
            ? { idempotent: (item as { idempotent: boolean }).idempotent }
            : {}),
          surfaces: [res.surface],
          score: item.score,
        }));
        if (jsonMode) {
          writeOutput(stdout, true, {
            source: "remote",
            query: res.query ?? query,
            surface: res.surface,
            count: matches.length,
            total_available: res.total_available,
            caller_tier: res.caller_tier,
            limits: res.limits,
            matches,
          });
        } else {
          stdout.write(formatCodeSearchMatchesHuman(res.query ?? query, res.surface, matches));
        }
        return 0;
      }
      if (sub === "batch-read") {
        const callsJson = getStringFlag(flags, "--calls");
        const callsFile = getStringFlag(flags, "--file");
        let rawPayload: string;
        if (callsJson !== undefined) {
          rawPayload = callsJson;
        } else if (callsFile !== undefined) {
          rawPayload = readFileSync(callsFile, "utf8");
        } else if (rest[0] === "-") {
          rawPayload = await readStdinText(io);
        } else {
          throw new CliUsageError(
            "Usage: swarm code batch-read (--calls '<json>' | --file <path> | -) [--json]",
          );
        }
        let parsed: unknown;
        try {
          parsed = JSON.parse(rawPayload);
        } catch (err) {
          throw new CliUsageError(
            `Invalid JSON for batch-read calls: ${err instanceof Error ? err.message : String(err)}`,
          );
        }
        const calls = Array.isArray(parsed)
          ? (parsed as BatchReadCall[])
          : parsed && typeof parsed === "object" && Array.isArray((parsed as { calls?: unknown }).calls)
            ? ((parsed as { calls: BatchReadCall[] }).calls)
            : null;
        if (!calls || calls.length === 0) {
          throw new CliUsageError(
            "batch-read expects a non-empty JSON array of { tool, args?, id? } or { calls: [...] }.",
          );
        }
        const res = await agent.codemode.batchRead({ calls });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "exec") {
        const scriptInline = getStringFlag(flags, "--script");
        const scriptFile = getStringFlag(flags, "--file");
        const unexpectedPositionals =
          scriptInline !== undefined || scriptFile !== undefined
            ? rest
            : rest[0] === "-"
              ? rest.slice(1)
              : [];
        if (unexpectedPositionals.length > 0) {
          throw new CliUsageError(
            `Unexpected positional argument(s) for \`swarm code exec\`: ${unexpectedPositionals.join(" ")}. ` +
              "Boolean flags require `--flag=false` syntax (not space-separated `--flag false`).",
          );
        }
        let script: string;
        if (scriptInline !== undefined) {
          script = scriptInline;
        } else if (scriptFile !== undefined) {
          script = readFileSync(scriptFile, "utf8");
        } else if (rest[0] === "-") {
          script = await readStdinText(io);
        } else {
          throw new CliUsageError(
            "Usage: swarm code exec (--script '<js>' | --file <path> | -) [--allow-mutations] [--allow-external-egress] [--max-external-cost N] [--max-calls N] [--timeout-ms N] [--json]",
          );
        }
        const allowExternalEgress = getBooleanFlag(flags, "--allow-external-egress") ?? false;
        const explicitExternalMaxCost = getIntFlag(flags, "--max-external-cost");
        const clampedExternalMaxCost =
          allowExternalEgress && maxX402SpendMicroUsdc !== undefined
            ? explicitExternalMaxCost !== undefined
              ? Math.min(explicitExternalMaxCost, Number(maxX402SpendMicroUsdc))
              : Number(maxX402SpendMicroUsdc)
            : explicitExternalMaxCost;
        const res = await agent.codemode.execute({
          script,
          allow_mutations: getBooleanFlag(flags, "--allow-mutations") ?? false,
          allow_external_egress: allowExternalEgress,
          max_external_cost_micro_usdc: clampedExternalMaxCost,
          max_tool_calls: getIntFlag(flags, "--max-calls"),
          timeout_ms: getIntFlag(flags, "--timeout-ms"),
        });
        writeOutput(stdout, jsonMode, res);
        return res.ok ? 0 : 1;
      }
      if (sub === "external-fetch") {
        const providerId = getStringFlag(flags, "--provider")?.trim();
        const reqPath = getStringFlag(flags, "--path");
        if (!providerId || !reqPath) {
          throw new CliUsageError(
            "Usage: swarm code external-fetch --provider <id> --path </...> [--method GET|POST] [--query '<json>'] [--body '<json>'] [--headers '<json>'] [--max-cost N] [--bucket <bucket>] [--json]",
          );
        }
        const method = (getStringFlag(flags, "--method")?.trim() || "GET").toUpperCase();
        const parseJsonObjectFlag = (flagName: string): Record<string, string> | undefined => {
          const raw = getStringFlag(flags, flagName);
          if (raw === undefined) return undefined;
          let parsed: unknown;
          try {
            parsed = JSON.parse(raw);
          } catch (err) {
            throw new CliUsageError(
              `Invalid JSON for ${flagName}: ${err instanceof Error ? err.message : String(err)}`,
            );
          }
          if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
            throw new CliUsageError(`${flagName} must be a JSON object of string key/value pairs.`);
          }
          const out: Record<string, string> = {};
          for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
            out[k] = typeof v === "string" ? v : String(v);
          }
          return out;
        };
        const rawBody = getStringFlag(flags, "--body");
        let body: unknown = undefined;
        if (rawBody !== undefined) {
          try {
            body = JSON.parse(rawBody);
          } catch (err) {
            throw new CliUsageError(
              `Invalid JSON for --body: ${err instanceof Error ? err.message : String(err)}`,
            );
          }
        }
        const paymentSigExt = getStringFlag(flags, "--payment-signature")?.trim();
        const autoPayExt = Boolean(flags.get("--auto-pay"));
        if (autoPayExt && paymentSigExt) {
          throw new CliUsageError(
            "Specify either --auto-pay or --payment-signature, not both.",
          );
        }
        if (autoPayExt && maxX402SpendMicroUsdc === undefined) {
          throw new CliUsageError(
            "Flag --auto-pay requires explicit --max-spend-usdc <amount> (C9 fail-closed default is 0).",
          );
        }
        const explicitExtMaxCost = getIntFlag(flags, "--max-cost");
        const clampedExtMaxCost =
          maxX402SpendMicroUsdc !== undefined
            ? explicitExtMaxCost !== undefined
              ? Math.min(explicitExtMaxCost, Number(maxX402SpendMicroUsdc))
              : Number(maxX402SpendMicroUsdc)
            : explicitExtMaxCost;
        const extReq = {
          provider_id: providerId,
          method,
          path: reqPath,
          query: parseJsonObjectFlag("--query"),
          body,
          headers: parseJsonObjectFlag("--headers"),
          max_cost_micro_usdc: clampedExtMaxCost,
          bucket: getStringFlag(flags, "--bucket")?.trim(),
          idempotency_key: getStringFlag(flags, "--idempotency-key")?.trim(),
        };
        const res = autoPayExt
          ? await agent.codemode.externalFetchAndPay(extReq, {
              maxAmountMicroUsdc: maxX402SpendMicroUsdc,
            })
          : await agent.codemode.externalFetch(extReq, paymentSigExt);
        writeOutput(stdout, jsonMode, res);
        return res.ok ? 0 : 1;
      }
      if (sub === "providers") {
        const res = await agent.codemode.listExternalProviders();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "mcp-call") {
        const vendorId = getStringFlag(flags, "--vendor")?.trim();
        const toolName = getStringFlag(flags, "--tool")?.trim();
        if (!vendorId || !toolName) {
          throw new CliUsageError(
            "Usage: swarm code mcp-call --vendor <id> --tool <name> [--args '<json>'] [--max-cost N] [--idempotency-key K] [--auto-pay --max-spend-usdc <N>] [--json]",
          );
        }
        let parsedArgs: Record<string, unknown> = {};
        const rawArgs = getStringFlag(flags, "--args");
        if (rawArgs !== undefined) {
          try {
            const p = JSON.parse(rawArgs);
            if (!p || typeof p !== "object" || Array.isArray(p)) {
              throw new Error("expected JSON object");
            }
            parsedArgs = p as Record<string, unknown>;
          } catch (err) {
            throw new CliUsageError(
              `Invalid JSON for --args: ${err instanceof Error ? err.message : String(err)}`,
            );
          }
        }
        const paymentSigMcp = getStringFlag(flags, "--payment-signature")?.trim();
        const autoPayMcp = Boolean(flags.get("--auto-pay"));
        if (autoPayMcp && paymentSigMcp) {
          throw new CliUsageError(
            "Specify either --auto-pay or --payment-signature, not both.",
          );
        }
        if (autoPayMcp && maxX402SpendMicroUsdc === undefined) {
          throw new CliUsageError(
            "Flag --auto-pay requires explicit --max-spend-usdc <amount> (C9 fail-closed default is 0).",
          );
        }
        const explicitMcpMaxCost = getIntFlag(flags, "--max-cost");
        const clampedMcpMaxCost =
          maxX402SpendMicroUsdc !== undefined
            ? explicitMcpMaxCost !== undefined
              ? Math.min(explicitMcpMaxCost, Number(maxX402SpendMicroUsdc))
              : Number(maxX402SpendMicroUsdc)
            : explicitMcpMaxCost;
        const mcpReq = {
          vendor_id: vendorId,
          tool_name: toolName,
          arguments: parsedArgs,
          max_cost_micro_usdc: clampedMcpMaxCost,
          bucket: getStringFlag(flags, "--bucket")?.trim(),
          idempotency_key: getStringFlag(flags, "--idempotency-key")?.trim(),
        };
        const res = autoPayMcp
          ? await agent.codemode.mcpCallAndPay(mcpReq, {
              maxAmountMicroUsdc: maxX402SpendMicroUsdc,
            })
          : await agent.codemode.mcpCall(mcpReq, paymentSigMcp);
        writeOutput(stdout, jsonMode, res);
        return res.ok ? 0 : 1;
      }
      if (sub === "triage") {
        const rawMinTrust = getStringFlag(flags, "--min-trust");
        let minPosterTrust: number | undefined;
        if (rawMinTrust !== undefined) {
          const parsedTrust = Number(rawMinTrust.trim());
          if (!Number.isFinite(parsedTrust) || parsedTrust < 0 || parsedTrust > 1) {
            throw new CliUsageError(
              `Invalid --min-trust "${rawMinTrust}"; expected number in [0, 1].`,
            );
          }
          minPosterTrust = parsedTrust;
        }
        const res = await agent.codemode.triageByTrust({
          minPosterTrust,
          category: getStringFlag(flags, "--category"),
          chain: getStringFlag(flags, "--chain"),
          platform: getIntFlag(flags, "--platform"),
          maxPolicy: getIntFlag(flags, "--max-policy"),
          openCompetitionOnly: getBooleanFlag(flags, "--open-competition") ?? false,
          limit: getIntFlag(flags, "--limit"),
        });
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm code <search|dts|providers|batch-read|exec|external-fetch|mcp-call|triage> ...",
      );
    }

    if (cmd === "credits") {
      if (sub === "info") {
        const res = await agent.credits.prepaidInfo();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "balance") {
        const res = await agent.credits.get();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "prepaid-balance") {
        const res = await agent.credits.prepaidBalance();
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      if (sub === "prepaid-deposit") {
        const paymentSignature = getStringFlag(flags, "--payment-signature")?.trim();
        const usdcChain = getStringFlag(flags, "--chain")?.trim();
        const autoPay = Boolean(flags.get("--auto-pay"));
        const rawAmountUsdc = getStringFlag(flags, "--amount-usdc")?.trim();
        const rawAmountMicro = getIntFlag(flags, "--amount-micro-usdc");
        if (rawAmountUsdc !== undefined && rawAmountMicro !== undefined) {
          throw new CliUsageError("Specify either --amount-usdc or --amount-micro-usdc, not both.");
        }
        let amountMicroUsdc: number | undefined = rawAmountMicro;
        if (rawAmountMicro !== undefined && rawAmountMicro <= 0) {
          throw new CliUsageError("Invalid --amount-micro-usdc: amount must be > 0");
        }
        if (rawAmountUsdc !== undefined) {
          const { parseUsdcToMicroUsdc } = await import("../x402/parse.js");
          try {
            const parsedMicro = parseUsdcToMicroUsdc(rawAmountUsdc);
            if (parsedMicro <= 0n || parsedMicro > BigInt(Number.MAX_SAFE_INTEGER)) {
              throw new Error("amount must be > 0");
            }
            amountMicroUsdc = Number(parsedMicro);
          } catch (err) {
            throw new CliUsageError(
              `Invalid --amount-usdc "${rawAmountUsdc}": ${err instanceof Error ? err.message : String(err)}`,
            );
          }
        }
        if (autoPay && paymentSignature) {
          throw new CliUsageError(
            "Specify either --auto-pay or --payment-signature, not both.",
          );
        }
        if (autoPay && maxX402SpendMicroUsdc === undefined) {
          throw new CliUsageError(
            "Flag --auto-pay requires explicit --max-spend-usdc <amount> (C9 fail-closed default is 0).",
          );
        }
        const effectivePrepaidCapMicroUsdc =
          maxX402SpendMicroUsdc !== undefined && amountMicroUsdc !== undefined
            ? BigInt(amountMicroUsdc) < maxX402SpendMicroUsdc
              ? BigInt(amountMicroUsdc)
              : maxX402SpendMicroUsdc
            : maxX402SpendMicroUsdc;
        const depositReq = {
          ...(usdcChain ? { network: usdcChain } : {}),
          ...(amountMicroUsdc !== undefined ? { amount_micro_usdc: amountMicroUsdc } : {}),
          ...(getStringFlag(flags, "--payment-nonce")?.trim()
            ? { payment_nonce: getStringFlag(flags, "--payment-nonce")?.trim() }
            : {}),
          ...(getStringFlag(flags, "--bucket")?.trim()
            ? { bucket: getStringFlag(flags, "--bucket")?.trim() }
            : {}),
        };
        const skipPrompt = Boolean(flags.get("--yes")) || Boolean(flags.get("-y"));
        const interactiveConfirm = autoPay && !skipPrompt && !jsonMode && stdout.isTTY !== false;
        let res;
        try {
          res = autoPay
            ? await agent.credits.prepaidDepositAndPay(depositReq, {
                ...(usdcChain ? { network: usdcChain } : {}),
                maxAmountMicroUsdc: maxX402SpendMicroUsdc,
                ...(interactiveConfirm
                  ? {
                      onChallenge: async (preview) => {
                        const amtUsd = (Number(preview.amountMicroUsdc) / 1_000_000)
                          .toFixed(6)
                          .replace(/0+$/, "")
                          .replace(/\.$/, ".00");
                        const formattedAmt =
                          amtUsd.includes(".") && amtUsd.split(".")[1]!.length < 2
                            ? `${amtUsd}0`
                            : amtUsd;
                        const capUsd = (
                          Number(effectivePrepaidCapMicroUsdc ?? 0n) / 1_000_000
                        ).toFixed(2);
                        const gasLabel = preview.network.startsWith("eip155:")
                          ? "$0 gas EIP-3009"
                          : "SPL transfer";
                        stderr.write(
                          `Send $${formattedAmt} USDC (${preview.amountMicroUsdc} micro-USDC) | asset ${preview.asset} | network ${preview.network} -> payTo ${preview.payTo} (${gasLabel}) | Cap $${capUsd} [y/N] `,
                        );
                        const answer = (await readStdinText(io)).trim().toLowerCase();
                        if (answer !== "y" && answer !== "yes") {
                          stderr.write("Cancelled before signing.\n");
                          return false;
                        }
                        return true;
                      },
                    }
                  : {}),
              })
            : await agent.credits.prepaidDeposit(depositReq, paymentSignature);
        } catch (err) {
          if (err instanceof SwarmClientError && err.errorCode === "payment_cancelled") {
            return 1;
          }
          throw err;
        }
        writeOutput(stdout, jsonMode, res);
        return 0;
      }
      throw new CliUsageError(
        "Usage: swarm credits <info|balance|prepaid-balance|prepaid-deposit> [--payment-signature <sig>] [--auto-pay --max-spend-usdc <N>] [--chain <caip2>] [--amount-usdc <N> | --amount-micro-usdc N] [--yes] [--json]",
      );
    }

    if (cmd === "vow-verify") {
      const target = sub;
      if (!target) {
        throw new CliUsageError(
          "Usage: swarm vow-verify <file-or-url> [--rpc <url>] [--statement <file>] [--artifact <file>] [--json]",
        );
      }
      const statementPath = getStringFlag(flags, "--statement");
      const artifactPath = getStringFlag(flags, "--artifact");
      let statementBytes: Uint8Array | undefined;
      if (statementPath !== undefined) {
        try {
          statementBytes = new Uint8Array(readFileSync(statementPath));
        } catch (err) {
          throw new CliUsageError(
            `Failed to read --statement file ${statementPath}: ${err instanceof Error ? err.message : String(err)}`,
          );
        }
      }
      let artifactBytes: Uint8Array | undefined;
      if (artifactPath !== undefined) {
        try {
          artifactBytes = new Uint8Array(readFileSync(artifactPath));
        } catch (err) {
          throw new CliUsageError(
            `Failed to read --artifact file ${artifactPath}: ${err instanceof Error ? err.message : String(err)}`,
          );
        }
      }
      let payload: string | Record<string, unknown>;
      if (target === "-") {
        payload = await readStdinText(io);
      } else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(target)) {
        payload = target;
      } else {
        try {
          payload = JSON.parse(readFileSync(target, "utf8")) as Record<string, unknown>;
        } catch (err) {
          throw new CliUsageError(
            `Failed to read VOW JSON file ${target}: ${err instanceof Error ? err.message : String(err)}`,
          );
        }
      }
      const verdict = await agent.tasks.verifyVow(payload, {
        rpcUrl,
        allowLocalhostHttp: Boolean(flags.get("--allow-localhost-http")),
        statementBytes,
        artifactBytes,
      });
      if (jsonMode) {
        writeOutput(stdout, true, verdict);
      } else {
        const { formatVowVerdictHuman } = await import("../vow/verify.js");
        stdout.write(formatVowVerdictHuman(verdict));
      }
      return verdict.valid ? 0 : 1;
    }

    throw new CliUsageError(`Unknown command "${cmd}". Run \`swarm --help\` for usage.`);
  } catch (err) {
    if (err instanceof CliUsageError) {
      if (explicitJsonFlag) {
        writeError(stdout, stderr, true, err.message, "USAGE_ERROR");
      } else {
        stderr.write(`${err.message}\n`);
      }
      return err.exitCode;
    }
    if (err instanceof SwarmClientError) {
      const exitCode = err.code === "AUTH_REQUIRED" ? 2 : 1;
      writeError(stdout, stderr, jsonMode, err.message, err.code, {
        status: err.status,
        errorCode: err.errorCode,
        retryable: err.retryable,
        retryAfterSecs: err.retryAfterSecs,
        recovery: err.recovery,
        requestId: err.requestId,
        paymentRequired: err.paymentRequired,
      });
      return exitCode;
    }
    const message = err instanceof Error ? err.message : String(err);
    const errObj = err && typeof err === "object" ? (err as Record<string, unknown>) : undefined;
    const extraDetails: CliStructuredErrorDetails | undefined =
      errObj && typeof errObj.status === "number"
        ? {
            status: errObj.status,
            errorCode:
              typeof errObj.errorCode === "string"
                ? errObj.errorCode
                : typeof errObj.code === "string"
                  ? errObj.code
                  : undefined,
            retryable:
              typeof errObj.retryable === "boolean"
                ? errObj.retryable
                : errObj.status === 429 || errObj.status >= 500,
            retryAfterSecs:
              typeof errObj.retryAfterSecs === "number"
                ? errObj.retryAfterSecs
                : typeof errObj.retryAfterSec === "number"
                  ? errObj.retryAfterSec
                  : undefined,
            recovery: typeof errObj.recovery === "string" ? errObj.recovery : undefined,
            requestId: typeof errObj.requestId === "string" ? errObj.requestId : undefined,
            paymentRequired:
              typeof errObj.paymentRequired === "string" ? errObj.paymentRequired : undefined,
          }
        : undefined;
    writeError(stdout, stderr, jsonMode, message, undefined, extraDetails);
    return 1;
  }
}

function isDirectExecution(): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  try {
    return realpathSync(entry) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

function exitAfterFlush(code: number): void {
  const finish = () => process.exit(code);
  if (process.stdout.writableNeedDrain) {
    process.stdout.once("drain", finish);
    return;
  }
  finish();
}

if (isDirectExecution()) {
  runSwarmCli(process.argv.slice(2)).then(
    (code) => {
      exitAfterFlush(code);
    },
    (err: unknown) => {
      process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`);
      exitAfterFlush(2);
    },
  );
}
