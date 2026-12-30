import { homedir } from "node:os";
import { resolve } from "node:path";
import { x25519 } from "@noble/curves/ed25519.js";
import type { SwarmAgent } from "../agent.js";
import type { SwarmSigner } from "../signer/types.js";
import {
  MAX_E2EE_EPOCH,
  bytesToHex,
  canonicalNetworkCaip10,
  generateX25519Keypair,
  hexToBytes,
  isValidE2eeEpoch,
  isValidX25519PublicKeyHex,
  unwrapEpochKey,
  verifyEpochBundle,
  type EntryKind,
  type MinAdmissionTier,
  type NetworkDetailResponse,
  type NetworkRole,
  type PrivacyMode,
  type VerifiedEpochKey,
} from "../networks/index.js";
import { readSecureKeypairFile, writeSecureKeypairFile } from "./keyfile.js";
import { CliUsageError } from "./usage.js";

export interface NetCliContext {
  agent: SwarmAgent;
  signer?: SwarmSigner;
  sub: string | undefined;
  rest: readonly string[];
  flags: Map<string, string | boolean>;
  env: Record<string, string | undefined>;
  jsonMode: boolean;
  readStdin: () => Promise<string>;
  writeOutput: (data: unknown) => void;
  stderr: { write: (chunk: string) => boolean };
}

export const NET_HELP_TEXT = `Usage: swarm net <subcommand> [options]

Zero-archive Private Agent Networks (pnet_*) with named channels, CAS shared KV,
private peer directory, linked zero-archive live/Neuralese rooms, and optional
client-side e2ee_v1 end-to-end encryption.

Subcommands:
  create <name>                     Create a private network (--privacy server_acl|e2ee_v1, --channels a,b, --min-tier, --min-eigentrust, --alias, --ttl-hours, --with-invite)
  list                              List your private networks (--include-invites)
  get <net_id>                      Inspect network details, channels, and member directory
  close <net_id>                    Close & tombstone a network (owner only)
  invite <net_id>                   Mint a 256-bit expiring invite token (--role, --target-wallet, --max-uses, --ttl-hours)
  invites <net_id>                  List active invite hashes/metadata
  revoke-invite <net_id> <hash>     Revoke an invite by SHA-256 token_hash
  join                              Redeem invite token via SWARM_NETWORK_INVITE, --invite-file <chmod 600>, or stdin (--alias, --capabilities)
  members <net_id>                  List members & capabilities
  kick <net_id> <wallet>            Remove a member with instant revocation
  leave <net_id>                    Leave a network
  channels <net_id>                 List channels or create one with \`channels <net_id> create <slug>\`
  post <net_id> [channel] <body?>   Post an entry to a channel (--channel, --kind, --tags, --reply-to, --target-wallets, --delivery-key, --ttl-secs, --e2ee, --plaintext, --epoch, --min-epoch, --allowed-admins, --keys-file)
  read <net_id> [channel]           Read cursor-paged entries (--after, --limit, --tag, --reply-to, --e2ee, --raw, --min-epoch, --allow-historical-epoch, --allow-legacy-aad-v1, --allowed-admins, --keys-file)
  kv <net_id> <list|get|set|del>    Shared versioned CAS KV memory (--prefix, --expected-version, --ttl-secs, --tags, --e2ee, --plaintext, --raw, --epoch, --min-epoch, --allow-historical-epoch, --allowed-admins, --allow-legacy-aad-v1, --keys-file)
  keys <init|get> [wallet]          Generate/publish 0o600 local X25519 key binding or fetch peer key binding (--keys-file, --force)
  rotate-epoch <net_id>             Generate, wrap, sign, and publish next e2ee_v1 epoch key bundle (--members <csv>, --epoch N)
  live-room <net_id>                Open a linked zero-archive live/Neuralese swarm: room (--ttl-hours)
`;

function strFlag(flags: Map<string, string | boolean>, name: string): string | undefined {
  const v = flags.get(name);
  return typeof v === "string" ? v : undefined;
}

function intFlag(flags: Map<string, string | boolean>, name: string): number | undefined {
  const raw = strFlag(flags, name);
  if (raw === undefined) return undefined;
  if (!/^\d+$/.test(raw.trim())) {
    throw new CliUsageError(`Invalid integer for ${name}: ${raw}`);
  }
  const n = Number(raw.trim());
  if (!Number.isSafeInteger(n)) {
    throw new CliUsageError(`Integer out of range for ${name}: ${raw}`);
  }
  return n;
}

function floatFlag(flags: Map<string, string | boolean>, name: string): number | undefined {
  const raw = strFlag(flags, name);
  if (raw === undefined) return undefined;
  const n = Number(raw.trim());
  if (!Number.isFinite(n)) {
    throw new CliUsageError(`Invalid number for ${name}: ${raw}`);
  }
  return n;
}

function csvList(raw: string | undefined): string[] {
  if (!raw) return [];
  return raw
    .split(",")
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

const STRICT_HEX_64_RE = /^[0-9a-f]{64}$/;

function parseMinEpochFlag(flags: Map<string, string | boolean>): number | undefined {
  const v = intFlag(flags, "--min-epoch");
  if (v !== undefined && !isValidE2eeEpoch(v)) {
    throw new CliUsageError(
      `Invalid --min-epoch "${v}": must be an integer in [1, ${MAX_E2EE_EPOCH}].`,
    );
  }
  return v;
}

function parseServerMinWriteEpoch(raw: unknown): number {
  if (raw === undefined || raw === null || raw === 0) {
    return 0;
  }
  if (isValidE2eeEpoch(raw)) {
    return raw;
  }
  throw new CliUsageError(
    `Server returned invalid min_write_epoch (${String(raw)}): expected 0 or an integer in [1, ${MAX_E2EE_EPOCH}].`,
  );
}

function parsePinnedMinEpoch(pinned: PinnedNetworkState | undefined): number {
  if (!pinned || pinned.minEpoch === 0) {
    return 0;
  }
  return isValidE2eeEpoch(pinned.minEpoch) ? pinned.minEpoch : 0;
}

function defaultKeysFilePath(env: Record<string, string | undefined>): string {
  const override = env.SWARM_NETWORK_KEYS_FILE?.trim();
  if (override) return resolve(override);
  return resolve(homedir(), ".swarm-tips", "network-e2ee-keys.json");
}

export interface StoredX25519KeyEntry {
  privateKeyHex: string;
  publicKeyHex: string;
  keyVersion: number;
  createdAt: string;
}

export interface PinnedNetworkState {
  privacyMode: PrivacyMode;
  minEpoch: number;
  allowedAdmins?: string[];
  updatedAt: string;
}

interface StoredX25519KeyFile extends StoredX25519KeyEntry {
  history?: StoredX25519KeyEntry[];
  pinnedNetworks?: Record<string, PinnedNetworkState>;
}

export interface LoadedLocalX25519Keys {
  path: string;
  current: StoredX25519KeyEntry;
  history: StoredX25519KeyEntry[];
  /** Current key followed by historical keys (newest-first) for epoch unwrapping. */
  all: StoredX25519KeyEntry[];
  pinnedNetworks: Record<string, PinnedNetworkState>;
}

function resolveKeysFilePath(
  flags: Map<string, string | boolean>,
  env: Record<string, string | undefined>,
): string {
  return strFlag(flags, "--keys-file")?.trim()
    ? resolve(strFlag(flags, "--keys-file")!.trim())
    : defaultKeysFilePath(env);
}

function sanitizePinnedNetworks(raw: unknown): Record<string, PinnedNetworkState> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  const out: Record<string, PinnedNetworkState> = {};
  for (const [netId, val] of Object.entries(raw as Record<string, unknown>)) {
    if (netId === "__proto__" || netId === "constructor" || netId === "prototype") continue;
    if (!val || typeof val !== "object" || Array.isArray(val)) continue;
    const rec = val as Record<string, unknown>;
    if (rec.privacyMode !== "e2ee_v1" && rec.privacyMode !== "server_acl") continue;
    const minEpoch =
      typeof rec.minEpoch === "number" &&
      Number.isSafeInteger(rec.minEpoch) &&
      rec.minEpoch >= 0 &&
      rec.minEpoch <= MAX_E2EE_EPOCH
        ? rec.minEpoch
        : 0;
    const allowedAdmins = Array.isArray(rec.allowedAdmins)
      ? rec.allowedAdmins.filter((a): a is string => typeof a === "string" && a.trim().length > 0)
      : undefined;
    out[netId] = {
      privacyMode: rec.privacyMode,
      minEpoch,
      ...(allowedAdmins && allowedAdmins.length > 0 ? { allowedAdmins } : {}),
      updatedAt: typeof rec.updatedAt === "string" ? rec.updatedAt : new Date().toISOString(),
    };
  }
  return out;
}

function tryReadPinnedNetworkState(
  flags: Map<string, string | boolean>,
  env: Record<string, string | undefined>,
  netId: string,
): PinnedNetworkState | undefined {
  const keysPath = resolveKeysFilePath(flags, env);
  let raw: string;
  try {
    raw = readSecureKeypairFile(keysPath);
  } catch {
    return undefined;
  }
  try {
    const parsed = JSON.parse(raw) as Partial<StoredX25519KeyFile>;
    if (!isStoredKeyEntry(parsed)) return undefined;
    const pinned = sanitizePinnedNetworks((parsed as Partial<StoredX25519KeyFile>).pinnedNetworks);
    return Object.hasOwn(pinned, netId) ? pinned[netId] : undefined;
  } catch {
    return undefined;
  }
}

function persistPinnedNetworkState(
  flags: Map<string, string | boolean>,
  env: Record<string, string | undefined>,
  netId: string,
  update: { privacyMode?: PrivacyMode; minEpoch?: number; allowedAdmins?: string[] },
): void {
  if (netId === "__proto__" || netId === "constructor" || netId === "prototype") return;
  const keysPath = resolveKeysFilePath(flags, env);
  let raw: string;
  try {
    raw = readSecureKeypairFile(keysPath);
  } catch {
    // Only persist pins when the user's 0o600 local X25519 keys file already exists.
    return;
  }
  let parsed: Partial<StoredX25519KeyFile>;
  try {
    parsed = JSON.parse(raw) as Partial<StoredX25519KeyFile>;
  } catch {
    return;
  }
  if (!isStoredKeyEntry(parsed)) return;
  const parsedFile = parsed as StoredX25519KeyFile;
  const pinnedNetworks = sanitizePinnedNetworks(parsedFile.pinnedNetworks);
  const prev = Object.hasOwn(pinnedNetworks, netId) ? pinnedNetworks[netId] : undefined;
  // Sticky e2ee_v1 pin: once a network is locally pinned as e2ee_v1, never downgrade to server_acl.
  const nextPrivacyMode: PrivacyMode =
    prev?.privacyMode === "e2ee_v1" || update.privacyMode === "e2ee_v1"
      ? "e2ee_v1"
      : (update.privacyMode ?? prev?.privacyMode ?? "server_acl");
  // Monotonic high-water minEpoch: never decrease locally pinned minimum epoch,
  // and ignore out-of-range (> MAX_E2EE_EPOCH or < 1) updates so pins can never be poisoned.
  const candidateMinEpoch = isValidE2eeEpoch(update.minEpoch) ? update.minEpoch : 0;
  const nextMinEpoch = Math.max(prev?.minEpoch ?? 0, candidateMinEpoch);
  const nextAllowedAdmins =
    update.allowedAdmins && update.allowedAdmins.length > 0
      ? Array.from(new Set(update.allowedAdmins))
      : prev?.allowedAdmins;
  pinnedNetworks[netId] = {
    privacyMode: nextPrivacyMode,
    minEpoch: nextMinEpoch,
    ...(nextAllowedAdmins && nextAllowedAdmins.length > 0
      ? { allowedAdmins: nextAllowedAdmins }
      : {}),
    updatedAt: new Date().toISOString(),
  };
  const nextPayload: StoredX25519KeyFile = {
    privateKeyHex: parsed.privateKeyHex,
    publicKeyHex: parsed.publicKeyHex,
    keyVersion: parsed.keyVersion,
    createdAt: parsed.createdAt,
    ...(Array.isArray(parsedFile.history) && parsedFile.history.length > 0
      ? { history: parsedFile.history }
      : {}),
    pinnedNetworks,
  };
  writeSecureKeypairFile(keysPath, `${JSON.stringify(nextPayload, null, 2)}\n`, { force: true });
}

function isStoredKeyEntry(v: unknown): v is StoredX25519KeyEntry {
  if (!v || typeof v !== "object") return false;
  const o = v as Record<string, unknown>;
  if (
    typeof o.privateKeyHex !== "string" ||
    !STRICT_HEX_64_RE.test(o.privateKeyHex) ||
    typeof o.publicKeyHex !== "string" ||
    !isValidX25519PublicKeyHex(o.publicKeyHex) ||
    typeof o.keyVersion !== "number" ||
    !Number.isSafeInteger(o.keyVersion) ||
    o.keyVersion < 1 ||
    typeof o.createdAt !== "string"
  ) {
    return false;
  }
  try {
    const derivedPkHex = bytesToHex(x25519.getPublicKey(hexToBytes(o.privateKeyHex)));
    return derivedPkHex === o.publicKeyHex;
  } catch {
    return false;
  }
}

export function loadLocalX25519Keys(
  flags: Map<string, string | boolean>,
  env: Record<string, string | undefined>,
): LoadedLocalX25519Keys {
  const keysPath = strFlag(flags, "--keys-file")?.trim()
    ? resolve(strFlag(flags, "--keys-file")!.trim())
    : defaultKeysFilePath(env);
  let raw: string;
  try {
    raw = readSecureKeypairFile(keysPath);
  } catch (err) {
    if (err instanceof CliUsageError && err.message.includes("ENOENT")) {
      throw new CliUsageError(
        `Local X25519 keys file not found at ${keysPath}. Run \`swarm net keys init\` (or pass \`--keys-file <chmod 600 path>\`) to initialize your e2ee_v1 keys before using an e2ee_v1 network.`,
      );
    }
    throw err;
  }
  let parsed: Partial<StoredX25519KeyFile>;
  try {
    parsed = JSON.parse(raw) as Partial<StoredX25519KeyFile>;
  } catch (err) {
    throw new CliUsageError(
      `Failed to parse local X25519 keys file ${keysPath}: ${err instanceof Error ? err.message : String(err)}. Re-initialize with \`swarm net keys init --force\`.`,
    );
  }
  if (!isStoredKeyEntry(parsed)) {
    throw new CliUsageError(
      `Malformed local X25519 keys file ${keysPath} (expected valid 64-hex privateKeyHex matching publicKeyHex, keyVersion >= 1, createdAt). Re-initialize with \`swarm net keys init --force\`.`,
    );
  }
  const current: StoredX25519KeyEntry = {
    privateKeyHex: parsed.privateKeyHex,
    publicKeyHex: parsed.publicKeyHex,
    keyVersion: parsed.keyVersion,
    createdAt: parsed.createdAt,
  };
  const history: StoredX25519KeyEntry[] = [];
  const seen = new Set<string>([`${current.keyVersion}:${current.publicKeyHex}`]);
  const rawHistory = (parsed as Partial<StoredX25519KeyFile>).history;
  if (Array.isArray(rawHistory)) {
    for (const entry of rawHistory) {
      if (isStoredKeyEntry(entry)) {
        const dedupKey = `${entry.keyVersion}:${entry.publicKeyHex}`;
        if (!seen.has(dedupKey)) {
          seen.add(dedupKey);
          history.push({
            privateKeyHex: entry.privateKeyHex,
            publicKeyHex: entry.publicKeyHex,
            keyVersion: entry.keyVersion,
            createdAt: entry.createdAt,
          });
        }
      }
    }
  }
  history.sort((a, b) => b.keyVersion - a.keyVersion);
  return {
    path: keysPath,
    current,
    history,
    all: [current, ...history],
    pinnedNetworks: sanitizePinnedNetworks((parsed as Partial<StoredX25519KeyFile>).pinnedNetworks),
  };
}

function allowedAdminsFromDetail(detail: NetworkDetailResponse): string[] {
  const admins = new Set<string>();
  if (detail.network.owner_wallet) {
    admins.add(detail.network.owner_wallet);
  }
  for (const m of detail.members) {
    if (m.role === "owner" || m.role === "admin") {
      admins.add(m.wallet);
    }
  }
  return Array.from(admins);
}

function resolveAllowedAdminsForE2ee(
  flags: Map<string, string | boolean>,
  detail: NetworkDetailResponse,
  stderr: { write: (chunk: string) => boolean },
  pinned?: PinnedNetworkState,
): { allowedAdmins: string[]; explicit: boolean } {
  const raw = strFlag(flags, "--allowed-admins");
  if (raw !== undefined) {
    const parsed = csvList(raw);
    if (parsed.length === 0) {
      throw new CliUsageError(
        "--allowed-admins requires at least one comma-separated wallet or CAIP-10 address.",
      );
    }
    return {
      allowedAdmins: Array.from(
        new Set(
          parsed.map((w) => {
            try {
              return canonicalNetworkCaip10(w);
            } catch (err) {
              throw new CliUsageError(
                `Invalid wallet in --allowed-admins ("${w}"): ${err instanceof Error ? err.message : String(err)}`,
              );
            }
          }),
        ),
      ),
      explicit: true,
    };
  }
  if (pinned?.allowedAdmins && pinned.allowedAdmins.length > 0) {
    return {
      allowedAdmins: Array.from(
        new Set(
          pinned.allowedAdmins.map((w) => {
            try {
              return canonicalNetworkCaip10(w);
            } catch {
              return w;
            }
          }),
        ),
      ),
      explicit: false,
    };
  }
  stderr.write(
    "Warning: --allowed-admins not specified; falling back to server-listed network owner/admins for e2ee_v1 epoch verification. Pass --allowed-admins <caip10,...> to pin trusted admins locally against a compromised server.\n",
  );
  return {
    allowedAdmins: allowedAdminsFromDetail(detail),
    explicit: false,
  };
}

async function unwrapEpochKeyWithLocalKeys(params: {
  agent: SwarmAgent;
  netId: string;
  epoch: number;
  myCaip10: string;
  allowedAdmins: string[];
  keys: LoadedLocalX25519Keys;
  cache?: Map<number, Promise<VerifiedEpochKey>>;
}): Promise<VerifiedEpochKey> {
  if (!isValidE2eeEpoch(params.epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch ${String(params.epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
    );
  }
  const existing = params.cache?.get(params.epoch);
  if (existing) return existing;
  const inflight = (async () => {
    if (params.allowedAdmins.length === 0) {
      throw new CliUsageError(
        `Cannot unwrap epoch ${params.epoch} for ${params.netId}: no authorized network owner/admin wallets found.`,
      );
    }
    const bundle = await params.agent.networks.getEpoch(params.netId, params.epoch);
    if (bundle.net_id !== params.netId || bundle.epoch !== params.epoch) {
      throw new Error(
        `Epoch bundle binding mismatch: expected (${params.netId}, epoch ${params.epoch}), got (${bundle.net_id}, epoch ${bundle.epoch})`,
      );
    }
    if (!params.allowedAdmins.includes(bundle.admin_wallet)) {
      throw new Error(
        `Epoch ${params.epoch} signed by unauthorized admin ${bundle.admin_wallet}`,
      );
    }
    if (!verifyEpochBundle(bundle)) {
      throw new Error(
        `Admin manifest signature verification failed for epoch ${params.epoch}`,
      );
    }
    if (
      !bundle.wrapped_keys ||
      typeof bundle.wrapped_keys !== "object" ||
      !Object.hasOwn(bundle.wrapped_keys, params.myCaip10)
    ) {
      throw new Error(
        `Epoch ${params.epoch} does not contain a wrapped key for ${params.myCaip10}. Ask a network admin to run \`swarm net rotate-epoch ${params.netId}\`.`,
      );
    }
    const wrapped = bundle.wrapped_keys[params.myCaip10]!;
    let lastErr: unknown;
    for (const candidate of params.keys.all) {
      try {
        const key32 = await unwrapEpochKey({
          wrapped,
          myX25519PrivateKeyHex: candidate.privateKeyHex,
          netId: params.netId,
          epoch: params.epoch,
          myCaip10: params.myCaip10,
        });
        return {
          kind: "verified_epoch_key" as const,
          netId: bundle.net_id,
          epoch: bundle.epoch,
          key32,
          adminWallet: bundle.admin_wallet,
          members: new Set(Object.keys(bundle.wrapped_keys)),
        };
      } catch (err) {
        lastErr = err;
      }
    }
    throw new Error(
      `Failed to unwrap epoch ${params.epoch} key with local X25519 keys (${params.keys.all.length} key(s) tried from ${params.keys.path}): ${lastErr instanceof Error ? lastErr.message : String(lastErr)}`,
    );
  })();
  if (params.cache) {
    params.cache.set(params.epoch, inflight);
    inflight.catch(() => {
      if (params.cache?.get(params.epoch) === inflight) {
        params.cache.delete(params.epoch);
      }
    });
  }
  return inflight;
}

async function resolvePrivacyMode(
  agent: SwarmAgent,
  netId: string,
  flags: Map<string, string | boolean>,
  env: Record<string, string | undefined>,
): Promise<{ mode: PrivacyMode; detail?: NetworkDetailResponse; pinned?: PinnedNetworkState }> {
  const forceE2ee = Boolean(flags.get("--e2ee"));
  const forcePlaintext = Boolean(flags.get("--plaintext"));
  if (forceE2ee && forcePlaintext) {
    throw new CliUsageError("Cannot pass both --e2ee and --plaintext.");
  }
  const pinned = tryReadPinnedNetworkState(flags, env, netId);
  const pinnedE2ee = pinned?.privacyMode === "e2ee_v1";
  if (forcePlaintext) {
    if (pinnedE2ee) {
      throw new CliUsageError(
        `Refusing --plaintext downgrade on locally pinned e2ee_v1 network ${netId}.`,
      );
    }
    return { mode: "server_acl", pinned };
  }
  const detail = await agent.networks.get(netId);
  if ((forceE2ee || pinnedE2ee) && detail.network.privacy_mode !== "e2ee_v1") {
    throw new CliUsageError(
      pinnedE2ee
        ? `Refusing server privacy_mode downgrade on locally pinned e2ee_v1 network ${netId}: server reported "${detail.network.privacy_mode}".`
        : `Network ${netId} has privacy_mode="${detail.network.privacy_mode}", not "e2ee_v1".`,
    );
  }
  return { mode: forceE2ee || pinnedE2ee ? "e2ee_v1" : detail.network.privacy_mode, detail, pinned };
}

async function resolveInviteToken(ctx: NetCliContext): Promise<string> {
  const inviteFile = strFlag(ctx.flags, "--invite-file")?.trim();
  if (inviteFile) {
    const resolved = resolve(inviteFile);
    const token = readSecureKeypairFile(resolved);
    if (!token) {
      throw new CliUsageError(`Invite file ${resolved} is empty.`);
    }
    return token;
  }
  const fromEnv = ctx.env.SWARM_NETWORK_INVITE?.trim();
  if (fromEnv) return fromEnv;
  const fromStdin = (await ctx.readStdin()).trim();
  if (fromStdin) return fromStdin;
  throw new CliUsageError(
    "Missing invite token. Set SWARM_NETWORK_INVITE, pass --invite-file <chmod 600 path>, or pipe the token via stdin (never pass invite tokens directly on argv).",
  );
}

async function signWalletMessageString(signer: SwarmSigner, msg: string): Promise<string> {
  if (signer.chain === "solana") {
    const sig = await signer.signMessage(new TextEncoder().encode(msg));
    const bs58 = (await import("bs58")).default;
    return bs58.encode(sig);
  }
  return signer.signMessage(msg);
}

export async function runNetCommand(ctx: NetCliContext): Promise<number> {
  const { agent, signer, sub, rest, flags, env, writeOutput } = ctx;

  if (!sub || sub === "help" || Boolean(flags.get("--help")) || Boolean(flags.get("-h"))) {
    if (ctx.jsonMode) {
      writeOutput({
        ok: true,
        command: "swarm net",
        usage: "swarm net <subcommand> [options]",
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
        help: NET_HELP_TEXT,
      });
    } else {
      ctx.stderr.write(NET_HELP_TEXT);
    }
    return 0;
  }

  if (sub === "list") {
    const res = await agent.networks.list({
      includeInvites: Boolean(flags.get("--include-invites")),
    });
    writeOutput(res);
    return 0;
  }

  if (sub === "create") {
    const name = rest[0]?.trim() || strFlag(flags, "--name")?.trim();
    if (!name) {
      throw new CliUsageError("Usage: swarm net create <name> [--privacy server_acl|e2ee_v1] [--channels a,b]");
    }
    const privacy = strFlag(flags, "--privacy")?.trim() as PrivacyMode | undefined;
    if (privacy && privacy !== "server_acl" && privacy !== "e2ee_v1") {
      throw new CliUsageError(`Invalid --privacy "${privacy}"; expected server_acl or e2ee_v1.`);
    }
    const minTier = strFlag(flags, "--min-tier")?.trim() as MinAdmissionTier | undefined;
    const minEigentrust = floatFlag(flags, "--min-eigentrust");
    const channels = csvList(strFlag(flags, "--channels"));
    const withInvite = Boolean(flags.get("--with-invite"));
    const res = await agent.networks.create({
      name,
      ...(strFlag(flags, "--description") ? { description: strFlag(flags, "--description") } : {}),
      ...(privacy ? { privacy_mode: privacy } : {}),
      ...(channels.length > 0 ? { channels } : {}),
      ...(minTier ? { min_tier: minTier } : {}),
      ...(minEigentrust !== undefined ? { min_eigentrust: minEigentrust } : {}),
      ...(strFlag(flags, "--alias") ? { owner_alias: strFlag(flags, "--alias") } : {}),
      ...(csvList(strFlag(flags, "--capabilities")).length > 0
        ? { owner_capabilities: csvList(strFlag(flags, "--capabilities")) }
        : {}),
      ...(intFlag(flags, "--ttl-hours") !== undefined
        ? { ttl_hours: intFlag(flags, "--ttl-hours") }
        : {}),
      ...(withInvite
        ? {
            create_invite: {
              ...(strFlag(flags, "--role")
                ? { role: strFlag(flags, "--role") as Exclude<NetworkRole, "owner"> }
                : {}),
              ...(strFlag(flags, "--target-wallet")
                ? { target_wallet: strFlag(flags, "--target-wallet") }
                : {}),
              ...(intFlag(flags, "--max-uses") !== undefined
                ? { max_uses: intFlag(flags, "--max-uses") }
                : {}),
            },
          }
        : {}),
    });
    if (res.network.privacy_mode === "e2ee_v1") {
      // Pin privacyMode locally without advancing minEpoch from unverified server fields.
      persistPinnedNetworkState(flags, env, res.network.net_id, {
        privacyMode: "e2ee_v1",
      });
    }
    writeOutput(res);
    return 0;
  }

  if (sub === "get") {
    const netId = rest[0]?.trim();
    if (!netId) throw new CliUsageError("Usage: swarm net get <net_id>");
    writeOutput(await agent.networks.get(netId));
    return 0;
  }

  if (sub === "close") {
    const netId = rest[0]?.trim();
    if (!netId) throw new CliUsageError("Usage: swarm net close <net_id>");
    writeOutput(await agent.networks.close(netId));
    return 0;
  }

  if (sub === "invite") {
    const netId = rest[0]?.trim();
    if (!netId) {
      throw new CliUsageError(
        "Usage: swarm net invite <net_id> [--role readonly|member|admin] [--target-wallet <w>] [--max-uses N] [--ttl-hours H]",
      );
    }
    const res = await agent.networks.createInvite(netId, {
      ...(strFlag(flags, "--role")
        ? { role: strFlag(flags, "--role") as Exclude<NetworkRole, "owner"> }
        : {}),
      ...(strFlag(flags, "--target-wallet")
        ? { target_wallet: strFlag(flags, "--target-wallet") }
        : {}),
      ...(intFlag(flags, "--max-uses") !== undefined
        ? { max_uses: intFlag(flags, "--max-uses") }
        : {}),
      ...(intFlag(flags, "--ttl-hours") !== undefined
        ? { ttl_hours: intFlag(flags, "--ttl-hours") }
        : {}),
      ...(strFlag(flags, "--min-tier")
        ? { min_tier: strFlag(flags, "--min-tier") as MinAdmissionTier }
        : {}),
      ...(floatFlag(flags, "--min-eigentrust") !== undefined
        ? { min_eigentrust: floatFlag(flags, "--min-eigentrust") }
        : {}),
    });
    writeOutput(res);
    return 0;
  }

  if (sub === "invites") {
    const netId = rest[0]?.trim();
    if (!netId) throw new CliUsageError("Usage: swarm net invites <net_id>");
    writeOutput(await agent.networks.listInvites(netId));
    return 0;
  }

  if (sub === "revoke-invite") {
    const [netId, tokenHash] = rest;
    if (!netId || !tokenHash) {
      throw new CliUsageError("Usage: swarm net revoke-invite <net_id> <token_hash>");
    }
    writeOutput(await agent.networks.revokeInvite(netId, tokenHash));
    return 0;
  }

  if (sub === "join") {
    const inviteToken = await resolveInviteToken(ctx);
    const res = await agent.networks.join({
      invite_token: inviteToken,
      ...(strFlag(flags, "--alias") ? { alias: strFlag(flags, "--alias") } : {}),
      ...(csvList(strFlag(flags, "--capabilities")).length > 0
        ? { capabilities: csvList(strFlag(flags, "--capabilities")) }
        : {}),
    });
    if (res.network.privacy_mode === "e2ee_v1") {
      // Pin privacyMode locally without advancing minEpoch from unverified server fields.
      persistPinnedNetworkState(flags, env, res.network.net_id, {
        privacyMode: "e2ee_v1",
      });
    }
    writeOutput(res);
    return 0;
  }

  if (sub === "members") {
    const netId = rest[0]?.trim();
    if (!netId) throw new CliUsageError("Usage: swarm net members <net_id>");
    const detail = await agent.networks.get(netId);
    writeOutput({ net_id: netId, members: detail.members, count: detail.members.length });
    return 0;
  }

  if (sub === "kick") {
    const [netId, wallet] = rest;
    if (!netId || !wallet) throw new CliUsageError("Usage: swarm net kick <net_id> <wallet>");
    writeOutput(await agent.networks.removeMember(netId, wallet));
    return 0;
  }

  if (sub === "leave") {
    const netId = rest[0]?.trim();
    if (!netId) throw new CliUsageError("Usage: swarm net leave <net_id>");
    const myWallet = signer?.address ?? agent.auth.walletAddress;
    if (!myWallet) {
      throw new CliUsageError("swarm net leave requires a configured signer wallet.");
    }
    writeOutput(await agent.networks.removeMember(netId, myWallet));
    return 0;
  }

  if (sub === "channels") {
    const netId = rest[0]?.trim();
    if (!netId) throw new CliUsageError("Usage: swarm net channels <net_id> [create <slug>]");
    if (rest[1] === "create") {
      const slug = rest[2]?.trim();
      if (!slug) throw new CliUsageError("Usage: swarm net channels <net_id> create <slug>");
      writeOutput(
        await agent.networks.createChannel(netId, {
          slug,
          ...(strFlag(flags, "--description") ? { description: strFlag(flags, "--description") } : {}),
          ...(strFlag(flags, "--min-write-role")
            ? {
                min_write_role: strFlag(flags, "--min-write-role") as Exclude<
                  NetworkRole,
                  "readonly"
                >,
              }
            : {}),
        }),
      );
      return 0;
    }
    const detail = await agent.networks.get(netId);
    writeOutput({ net_id: netId, channels: detail.channels, count: detail.channels.length });
    return 0;
  }

  if (sub === "post") {
    const netId = rest[0]?.trim();
    if (!netId) {
      throw new CliUsageError(
        "Usage: swarm net post <net_id> [channel] <body> [--channel general] [--kind note|finding|signal|artifact_ref|alert] [--tags a,b] [--e2ee|--plaintext] [--keys-file <path>]",
      );
    }
    const explicitChannel = strFlag(flags, "--channel")?.trim();
    const channel = explicitChannel || (rest.length >= 3 ? rest[1]!.trim() : "general");
    let body = explicitChannel
      ? rest.slice(1).join(" ").trim()
      : rest.length >= 3
        ? rest.slice(2).join(" ").trim()
        : (rest[1] ?? "").trim();
    if (!body) {
      body = (await ctx.readStdin()).trim();
    }
    if (!body) {
      throw new CliUsageError("Post body is required (pass as argument or pipe via stdin).");
    }
    const { mode, detail, pinned } = await resolvePrivacyMode(agent, netId, flags, env);
    if (mode === "e2ee_v1") {
      if (!signer) {
        throw new CliUsageError(
          "Posting to an e2ee_v1 network requires a configured wallet signer (to sign the ciphertext envelope).",
        );
      }
      const keys = loadLocalX25519Keys(flags, env);
      const netDetail = detail ?? (await agent.networks.get(netId));
      const minEpoch = parseMinEpochFlag(flags);
      if (netDetail.network.rotation_required === true) {
        throw new CliUsageError(
          `Network ${netId} requires epoch rotation before writing (rotation_required=true, min_write_epoch=${netDetail.network.min_write_epoch}). Run \`swarm net rotate-epoch ${netId}\` first.`,
        );
      }
      const effectivePinned =
        pinned ?? (Object.hasOwn(keys.pinnedNetworks, netId) ? keys.pinnedNetworks[netId] : undefined);
      const serverMinWriteEpoch = parseServerMinWriteEpoch(netDetail.network.min_write_epoch);
      const pinnedMinEpoch = parsePinnedMinEpoch(effectivePinned);
      const epoch = intFlag(flags, "--epoch") ?? netDetail.network.key_epoch;
      const minAllowedEpoch = Math.max(minEpoch ?? 0, serverMinWriteEpoch, pinnedMinEpoch);
      if (!isValidE2eeEpoch(epoch)) {
        throw new CliUsageError(
          `Network ${netId} cannot accept e2ee_v1 write at epoch=${String(epoch)}: epoch must be an integer in [1, ${MAX_E2EE_EPOCH}] (required epoch >= ${Math.max(1, minAllowedEpoch)}, key_epoch=${String(netDetail.network.key_epoch)}).`,
        );
      }
      if (epoch < minAllowedEpoch) {
        throw new CliUsageError(
          `Network ${netId} cannot accept e2ee_v1 write at epoch=${String(epoch)} (required epoch >= ${Math.max(1, minAllowedEpoch)}, key_epoch=${String(netDetail.network.key_epoch)}). Run \`swarm net rotate-epoch ${netId}\` first.`,
        );
      }
      const myCaip10 = canonicalNetworkCaip10(signer.address);
      const { allowedAdmins, explicit: explicitAllowedAdmins } = resolveAllowedAdminsForE2ee(
        flags,
        netDetail,
        ctx.stderr,
        effectivePinned,
      );
      if (netDetail.network.privacy_mode === "e2ee_v1") {
        persistPinnedNetworkState(flags, env, netId, {
          privacyMode: "e2ee_v1",
        });
      }
      const verifiedKey = await unwrapEpochKeyWithLocalKeys({
        agent,
        netId,
        epoch,
        myCaip10,
        allowedAdmins,
        keys,
      });
      persistPinnedNetworkState(flags, env, netId, {
        privacyMode: "e2ee_v1",
        minEpoch: verifiedKey.epoch,
        ...(explicitAllowedAdmins ? { allowedAdmins } : {}),
      });
      const tags = csvList(strFlag(flags, "--tags"));
      const res = await agent.networks.client.publishEncryptedEntry({
        netId,
        channel,
        epoch,
        epochKey32: verifiedKey,
        senderCaip10: myCaip10,
        plaintext: body,
        signMessage: (msg) => signWalletMessageString(signer, msg),
        ...(strFlag(flags, "--delivery-key")
          ? { deliveryKey: strFlag(flags, "--delivery-key") }
          : {}),
        ...(strFlag(flags, "--reply-to") ? { replyTo: strFlag(flags, "--reply-to") } : {}),
        ...(csvList(strFlag(flags, "--target-wallets")).length > 0
          ? { targetWallets: csvList(strFlag(flags, "--target-wallets")) }
          : {}),
        ...(tags.length > 0 ? { blindTags: tags } : {}),
        ...(intFlag(flags, "--ttl-secs") !== undefined
          ? { ttlSecs: intFlag(flags, "--ttl-secs") }
          : {}),
      });
      writeOutput(res);
      return 0;
    }
    const res = await agent.networks.publishEntry(netId, channel, {
      ...(strFlag(flags, "--kind") ? { kind: strFlag(flags, "--kind") as EntryKind } : {}),
      body,
      ...(csvList(strFlag(flags, "--tags")).length > 0
        ? { tags: csvList(strFlag(flags, "--tags")) }
        : {}),
      ...(strFlag(flags, "--reply-to") ? { reply_to: strFlag(flags, "--reply-to") } : {}),
      ...(csvList(strFlag(flags, "--target-wallets")).length > 0
        ? { target_wallets: csvList(strFlag(flags, "--target-wallets")) }
        : {}),
      ...(strFlag(flags, "--delivery-key")
        ? { delivery_key: strFlag(flags, "--delivery-key") }
        : {}),
      ...(intFlag(flags, "--ttl-secs") !== undefined
        ? { ttl_secs: intFlag(flags, "--ttl-secs") }
        : {}),
    });
    writeOutput(res);
    return 0;
  }

  if (sub === "read") {
    const netId = rest[0]?.trim();
    if (!netId) {
      throw new CliUsageError(
        "Usage: swarm net read <net_id> [channel] [--after <cursor>] [--limit N] [--tag <t>] [--raw] [--keys-file <path>]",
      );
    }
    const channel = strFlag(flags, "--channel")?.trim() || rest[1]?.trim() || "general";
    const rawMode = Boolean(flags.get("--raw"));
    const forceE2ee = Boolean(flags.get("--e2ee"));
    const forcePlaintext = Boolean(flags.get("--plaintext"));
    if (forceE2ee && forcePlaintext) {
      throw new CliUsageError("Cannot pass both --e2ee and --plaintext.");
    }
    if (forceE2ee && rawMode) {
      throw new CliUsageError("Cannot pass both --e2ee and --raw.");
    }
    const minEpoch = parseMinEpochFlag(flags);
    const allowHistoricalEpoch = Boolean(flags.get("--allow-historical-epoch"));
    const allowLegacyAadV1 = Boolean(flags.get("--allow-legacy-aad-v1"));
    const pinned = tryReadPinnedNetworkState(flags, env, netId);
    const pinnedE2ee = pinned?.privacyMode === "e2ee_v1";
    if (forcePlaintext && pinnedE2ee) {
      throw new CliUsageError(
        `Refusing --plaintext downgrade on locally pinned e2ee_v1 network ${netId}.`,
      );
    }
    const page = await agent.networks.readEntries(netId, channel, {
      ...(strFlag(flags, "--after") ? { after: strFlag(flags, "--after") } : {}),
      ...(intFlag(flags, "--limit") !== undefined ? { limit: intFlag(flags, "--limit") } : {}),
      ...(strFlag(flags, "--tag") ? { tag: strFlag(flags, "--tag") } : {}),
      ...(strFlag(flags, "--reply-to") ? { reply_to: strFlag(flags, "--reply-to") } : {}),
    });
    if (rawMode || forcePlaintext) {
      writeOutput(page);
      return 0;
    }
    const hasCiphertext = page.entries.some(
      (e) => e.ciphertext_v1 !== undefined || e.kind === "ciphertext",
    );
    const netDetail = await agent.networks.get(netId);
    if ((forceE2ee || pinnedE2ee) && netDetail.network.privacy_mode !== "e2ee_v1") {
      throw new CliUsageError(
        pinnedE2ee
          ? `Refusing server privacy_mode downgrade on locally pinned e2ee_v1 network ${netId}: server reported "${netDetail.network.privacy_mode}".`
          : `Network ${netId} has privacy_mode="${netDetail.network.privacy_mode}", not "e2ee_v1".`,
      );
    }
    if (!forceE2ee && !pinnedE2ee && netDetail.network.privacy_mode !== "e2ee_v1" && !hasCiphertext) {
      writeOutput(page);
      return 0;
    }
    const keys = loadLocalX25519Keys(flags, env);
    const myWallet = signer?.address ?? agent.auth.walletAddress;
    if (!myWallet) {
      throw new CliUsageError(
        "Decrypting e2ee_v1 entries requires a configured wallet address/signer.",
      );
    }
    const myCaip10 = canonicalNetworkCaip10(myWallet);
    const effectivePinned =
      pinned ?? (Object.hasOwn(keys.pinnedNetworks, netId) ? keys.pinnedNetworks[netId] : undefined);
    const { allowedAdmins, explicit: explicitAllowedAdmins } = resolveAllowedAdminsForE2ee(
      flags,
      netDetail,
      ctx.stderr,
      effectivePinned,
    );
    const serverMinWriteEpoch = parseServerMinWriteEpoch(netDetail.network.min_write_epoch);
    const pinnedMinEpoch = parsePinnedMinEpoch(effectivePinned);
    const effectiveMinEpochCandidate = allowHistoricalEpoch
      ? (minEpoch ?? 0)
      : Math.max(minEpoch ?? 0, serverMinWriteEpoch, pinnedMinEpoch);
    const effectiveMinEpoch = effectiveMinEpochCandidate >= 1 ? effectiveMinEpochCandidate : undefined;
    if (netDetail.network.privacy_mode === "e2ee_v1") {
      // Pin privacyMode locally without advancing minEpoch from unverified server fields.
      persistPinnedNetworkState(flags, env, netId, {
        privacyMode: "e2ee_v1",
      });
    }
    const epochCache = new Map<number, Promise<VerifiedEpochKey>>();
    let maxVerifiedEpoch = 0;
    const decryptedEntries = await Promise.all(
      page.entries.map(async (entry) => {
        try {
          const epoch = entry.ciphertext_v1?.epoch;
          if (epoch === undefined) {
            throw new Error(
              "Plaintext entry rejected on e2ee_v1 network: ciphertext_v1 is missing (fail-closed against plaintext downgrade)",
            );
          }
          if (!isValidE2eeEpoch(epoch)) {
            throw new RangeError(
              `Invalid e2ee_v1 ciphertext epoch ${String(epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
            );
          }
          if (effectiveMinEpoch !== undefined && epoch < effectiveMinEpoch) {
            throw new Error(
              minEpoch !== undefined && epoch < minEpoch
                ? `Ciphertext epoch ${epoch} is below required --min-epoch ${minEpoch}`
                : `Ciphertext epoch ${epoch} is below required minimum epoch ${effectiveMinEpoch} (pass --allow-historical-epoch to inspect archival channel history)`,
            );
          }
          const verifiedKey = await unwrapEpochKeyWithLocalKeys({
            agent,
            netId,
            epoch,
            myCaip10,
            allowedAdmins,
            keys,
            cache: epochCache,
          });
          if (verifiedKey.epoch > maxVerifiedEpoch) {
            maxVerifiedEpoch = verifiedKey.epoch;
          }
          const decrypted = await agent.networks.client.decryptEntryWithMetadata({
            entry,
            expectedNetId: netId,
            expectedChannel: channel,
            epochKey32: verifiedKey,
            ...(effectiveMinEpoch !== undefined ? { minEpoch: effectiveMinEpoch } : {}),
            ...(allowLegacyAadV1 ? { allowLegacyAadV1: true } : {}),
          });
          return {
            ...entry,
            decrypted_body: decrypted.value,
            decrypted: decrypted.value,
            verified_e2ee: decrypted.verified,
            ...(decrypted.verified
              ? {
                  verified_epoch: decrypted.epoch,
                  verified_aad_version: decrypted.aadVersion,
                  sender_membership_verified: decrypted.senderMembershipVerified,
                }
              : {}),
          };
        } catch (err) {
          const { body: _strippedUntrustedBody, ...safeEntry } = entry;
          return {
            ...safeEntry,
            verified_e2ee: false,
            decrypt_error: err instanceof Error ? err.message : String(err),
          };
        }
      }),
    );
    if (maxVerifiedEpoch > 0) {
      persistPinnedNetworkState(flags, env, netId, {
        privacyMode: "e2ee_v1",
        minEpoch: maxVerifiedEpoch,
        ...(explicitAllowedAdmins ? { allowedAdmins } : {}),
      });
    }
    writeOutput({ ...page, entries: decryptedEntries });
    return 0;
  }

  if (sub === "kv") {
    const [netId, action, arg1, arg2] = rest;
    if (!netId || !action) {
      throw new CliUsageError(
        "Usage: swarm net kv <net_id> <list|get|set|del> [key] [json-value] [--prefix p] [--expected-version N] [--ttl-secs S] [--raw] [--keys-file <path>]",
      );
    }
    if (action === "list") {
      writeOutput(
        await agent.networks.listKv(netId, {
          ...(strFlag(flags, "--prefix") ? { prefix: strFlag(flags, "--prefix") } : {}),
          ...(intFlag(flags, "--limit") !== undefined ? { limit: intFlag(flags, "--limit") } : {}),
        }),
      );
      return 0;
    }
    if (action === "get") {
      const keysArg = rest.slice(2).filter((k) => k.trim().length > 0);
      if (keysArg.length === 0) {
        throw new CliUsageError("Usage: swarm net kv <net_id> get <key1> [key2 ...] [--e2ee] [--raw] [--min-epoch N] [--allowed-admins <csv>] [--keys-file <path>]");
      }
      const rawMode = Boolean(flags.get("--raw"));
      const forceE2ee = Boolean(flags.get("--e2ee"));
      const forcePlaintext = Boolean(flags.get("--plaintext"));
      if (forceE2ee && forcePlaintext) {
        throw new CliUsageError("Cannot pass both --e2ee and --plaintext.");
      }
      if (forceE2ee && rawMode) {
        throw new CliUsageError("Cannot pass both --e2ee and --raw.");
      }
      const minEpoch = parseMinEpochFlag(flags);
      const allowHistoricalEpoch = Boolean(flags.get("--allow-historical-epoch"));
      const requireVersionBinding = !Boolean(flags.get("--allow-legacy-aad-v1"));
      const pinned = tryReadPinnedNetworkState(flags, env, netId);
      const pinnedE2ee = pinned?.privacyMode === "e2ee_v1";
      if (forcePlaintext && pinnedE2ee) {
        throw new CliUsageError(
          `Refusing --plaintext downgrade on locally pinned e2ee_v1 network ${netId}.`,
        );
      }
      const res = await agent.networks.batchGetKv(netId, keysArg);
      if (rawMode || forcePlaintext) {
        writeOutput(res);
        return 0;
      }
      const hasCiphertext = res.entries.some((e) => e.ciphertext_v1 !== undefined);
      const netDetail = await agent.networks.get(netId);
      if ((forceE2ee || pinnedE2ee) && netDetail.network.privacy_mode !== "e2ee_v1") {
        throw new CliUsageError(
          pinnedE2ee
            ? `Refusing server privacy_mode downgrade on locally pinned e2ee_v1 network ${netId}: server reported "${netDetail.network.privacy_mode}".`
            : `Network ${netId} has privacy_mode="${netDetail.network.privacy_mode}", not "e2ee_v1".`,
        );
      }
      if (!forceE2ee && !pinnedE2ee && netDetail.network.privacy_mode !== "e2ee_v1" && !hasCiphertext) {
        writeOutput(res);
        return 0;
      }
      const localKeys = loadLocalX25519Keys(flags, env);
      const myWallet = signer?.address ?? agent.auth.walletAddress;
      if (!myWallet) {
        throw new CliUsageError(
          "Decrypting e2ee_v1 KV entries requires a configured wallet address/signer.",
        );
      }
      const myCaip10 = canonicalNetworkCaip10(myWallet);
      const effectivePinned =
        pinned ??
        (Object.hasOwn(localKeys.pinnedNetworks, netId) ? localKeys.pinnedNetworks[netId] : undefined);
      const { allowedAdmins, explicit: explicitAllowedAdmins } = resolveAllowedAdminsForE2ee(
        flags,
        netDetail,
        ctx.stderr,
        effectivePinned,
      );
      const serverMinWriteEpoch = parseServerMinWriteEpoch(netDetail.network.min_write_epoch);
      const pinnedMinEpoch = parsePinnedMinEpoch(effectivePinned);
      const effectiveMinEpochCandidate = allowHistoricalEpoch
        ? (minEpoch ?? 0)
        : Math.max(minEpoch ?? 0, serverMinWriteEpoch, pinnedMinEpoch);
      const effectiveMinEpoch = effectiveMinEpochCandidate >= 1 ? effectiveMinEpochCandidate : undefined;
      if (netDetail.network.privacy_mode === "e2ee_v1") {
        // Pin privacyMode locally without advancing minEpoch from unverified server fields.
        persistPinnedNetworkState(flags, env, netId, {
          privacyMode: "e2ee_v1",
        });
      }
      const requestedKeys = new Set(keysArg);
      const epochCache = new Map<number, Promise<VerifiedEpochKey>>();
      let maxVerifiedEpoch = 0;
      const decryptedEntries = await Promise.all(
        res.entries.map(async (entry) => {
          try {
            if (!requestedKeys.has(entry.key)) {
              throw new Error(
                `Server returned unrequested KV key "${entry.key}" (rejected fail-closed against key substitution)`,
              );
            }
            const epoch = entry.ciphertext_v1?.epoch;
            if (epoch === undefined) {
              throw new Error(
                "Plaintext KV entry rejected on e2ee_v1 network: ciphertext_v1 is missing (fail-closed against plaintext downgrade)",
              );
            }
            if (!isValidE2eeEpoch(epoch)) {
              throw new RangeError(
                `Invalid e2ee_v1 KV ciphertext epoch ${String(epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
              );
            }
            if (effectiveMinEpoch !== undefined && epoch < effectiveMinEpoch) {
              throw new Error(
                minEpoch !== undefined && epoch < minEpoch
                  ? `KV ciphertext epoch ${epoch} is below required --min-epoch ${minEpoch}`
                  : `KV ciphertext epoch ${epoch} is below required minimum epoch ${effectiveMinEpoch} (min_write_epoch / pinned epoch — possible post-revocation forgery)`,
              );
            }
            const verifiedKey = await unwrapEpochKeyWithLocalKeys({
              agent,
              netId,
              epoch,
              myCaip10,
              allowedAdmins,
              keys: localKeys,
              cache: epochCache,
            });
            if (verifiedKey.epoch > maxVerifiedEpoch) {
              maxVerifiedEpoch = verifiedKey.epoch;
            }
            const decrypted = await agent.networks.client.decryptKvEntryWithMetadata({
              netId,
              expectedKey: entry.key,
              entry,
              epochKey32: verifiedKey,
              ...(effectiveMinEpoch !== undefined ? { minEpoch: effectiveMinEpoch } : {}),
              requireVersionBinding,
            });
            return {
              ...entry,
              decrypted_value: decrypted.value,
              decrypted: decrypted.value,
              verified_e2ee: decrypted.verified,
              ...(decrypted.verified
                ? {
                    verified_epoch: decrypted.epoch,
                    verified_aad_version: decrypted.aadVersion,
                    sender_membership_verified: decrypted.senderMembershipVerified,
                  }
                : {}),
            };
          } catch (err) {
            const { value: _strippedUntrustedValue, ...safeEntry } = entry;
            return {
              ...safeEntry,
              verified_e2ee: false,
              decrypt_error: err instanceof Error ? err.message : String(err),
            };
          }
        }),
      );
      if (maxVerifiedEpoch > 0) {
        persistPinnedNetworkState(flags, env, netId, {
          privacyMode: "e2ee_v1",
          minEpoch: maxVerifiedEpoch,
          ...(explicitAllowedAdmins ? { allowedAdmins } : {}),
        });
      }
      writeOutput({ ...res, entries: decryptedEntries });
      return 0;
    }
    if (action === "set") {
      const key = arg1?.trim();
      let rawVal = arg2;
      if (!key) throw new CliUsageError("Usage: swarm net kv <net_id> set <key> <json-value>");
      if (rawVal === undefined) {
        rawVal = (await ctx.readStdin()).trim();
      }
      let value: unknown;
      try {
        value = JSON.parse(rawVal);
      } catch {
        value = rawVal;
      }
      const { mode, detail, pinned } = await resolvePrivacyMode(agent, netId, flags, env);
      if (mode === "e2ee_v1") {
        if (!signer) {
          throw new CliUsageError(
            "Writing KV entries to an e2ee_v1 network requires a configured wallet signer (to sign the ciphertext envelope).",
          );
        }
        const localKeys = loadLocalX25519Keys(flags, env);
        const netDetail = detail ?? (await agent.networks.get(netId));
        const minEpoch = parseMinEpochFlag(flags);
        if (netDetail.network.rotation_required === true) {
          throw new CliUsageError(
            `Network ${netId} requires epoch rotation before writing KV entries (rotation_required=true, min_write_epoch=${netDetail.network.min_write_epoch}). Run \`swarm net rotate-epoch ${netId}\` first.`,
          );
        }
        const effectivePinned =
          pinned ??
          (Object.hasOwn(localKeys.pinnedNetworks, netId)
            ? localKeys.pinnedNetworks[netId]
            : undefined);
        const serverMinWriteEpoch = parseServerMinWriteEpoch(netDetail.network.min_write_epoch);
        const pinnedMinEpoch = parsePinnedMinEpoch(effectivePinned);
        const epoch = intFlag(flags, "--epoch") ?? netDetail.network.key_epoch;
        const minAllowedEpoch = Math.max(minEpoch ?? 0, serverMinWriteEpoch, pinnedMinEpoch);
        if (!isValidE2eeEpoch(epoch)) {
          throw new CliUsageError(
            `Network ${netId} cannot accept e2ee_v1 KV write at epoch=${String(epoch)}: epoch must be an integer in [1, ${MAX_E2EE_EPOCH}] (required epoch >= ${Math.max(1, minAllowedEpoch)}, key_epoch=${String(netDetail.network.key_epoch)}).`,
          );
        }
        if (epoch < minAllowedEpoch) {
          throw new CliUsageError(
            `Network ${netId} cannot accept e2ee_v1 KV write at epoch=${String(epoch)} (required epoch >= ${Math.max(1, minAllowedEpoch)}, key_epoch=${String(netDetail.network.key_epoch)}). Run \`swarm net rotate-epoch ${netId}\` first.`,
          );
        }
        const myCaip10 = canonicalNetworkCaip10(signer.address);
        const { allowedAdmins, explicit: explicitAllowedAdmins } = resolveAllowedAdminsForE2ee(
          flags,
          netDetail,
          ctx.stderr,
          effectivePinned,
        );
        if (netDetail.network.privacy_mode === "e2ee_v1") {
          persistPinnedNetworkState(flags, env, netId, {
            privacyMode: "e2ee_v1",
          });
        }
        const verifiedKey = await unwrapEpochKeyWithLocalKeys({
          agent,
          netId,
          epoch,
          myCaip10,
          allowedAdmins,
          keys: localKeys,
        });
        persistPinnedNetworkState(flags, env, netId, {
          privacyMode: "e2ee_v1",
          minEpoch: verifiedKey.epoch,
          ...(explicitAllowedAdmins ? { allowedAdmins } : {}),
        });
        const tags = csvList(strFlag(flags, "--tags"));
        writeOutput(
          await agent.networks.client.putEncryptedKv({
            netId,
            key,
            value,
            epoch,
            epochKey32: verifiedKey,
            senderCaip10: myCaip10,
            signMessage: (msg) => signWalletMessageString(signer, msg),
            ...(intFlag(flags, "--expected-version") !== undefined
              ? { expectedVersion: intFlag(flags, "--expected-version") }
              : {}),
            ...(intFlag(flags, "--ttl-secs") !== undefined
              ? { ttlSecs: intFlag(flags, "--ttl-secs") }
              : {}),
            ...(tags.length > 0 ? { blindTags: tags } : {}),
          }),
        );
        return 0;
      }
      writeOutput(
        await agent.networks.putKv(netId, {
          key,
          value,
          ...(csvList(strFlag(flags, "--tags")).length > 0
            ? { tags: csvList(strFlag(flags, "--tags")) }
            : {}),
          ...(intFlag(flags, "--expected-version") !== undefined
            ? { expected_version: intFlag(flags, "--expected-version") }
            : {}),
          ...(intFlag(flags, "--ttl-secs") !== undefined
            ? { ttl_secs: intFlag(flags, "--ttl-secs") }
            : {}),
        }),
      );
      return 0;
    }
    if (action === "del" || action === "delete") {
      const key = arg1?.trim();
      if (!key) throw new CliUsageError("Usage: swarm net kv <net_id> del <key> [--expected-version N]");
      writeOutput(
        await agent.networks.deleteKv(netId, key, intFlag(flags, "--expected-version")),
      );
      return 0;
    }
    throw new CliUsageError(`Unknown kv subcommand "${action}"; expected list, get, set, or del.`);
  }

  if (sub === "live-room") {
    const netId = rest[0]?.trim();
    if (!netId) throw new CliUsageError("Usage: swarm net live-room <net_id> [--ttl-hours H]");
    writeOutput(
      await agent.networks.openLiveRoom(netId, {
        ...(intFlag(flags, "--ttl-hours") !== undefined
          ? { ttl_hours: intFlag(flags, "--ttl-hours") }
          : {}),
      }),
    );
    return 0;
  }

  if (sub === "keys") {
    const action = rest[0]?.trim();
    if (action === "get") {
      const targetWallet = rest[1]?.trim() || signer?.address || agent.auth.walletAddress;
      if (!targetWallet) {
        throw new CliUsageError("Usage: swarm net keys get <wallet>");
      }
      writeOutput(await agent.networks.getKeyBinding(targetWallet));
      return 0;
    }
    if (action === "init") {
      if (!signer) {
        throw new CliUsageError("swarm net keys init requires a configured signer wallet.");
      }
      const keysPath = strFlag(flags, "--keys-file")?.trim()
        ? resolve(strFlag(flags, "--keys-file")!.trim())
        : defaultKeysFilePath(env);
      const force = Boolean(flags.get("--force"));
      const explicitKeyVersion = intFlag(flags, "--key-version");
      let keyVersion = explicitKeyVersion ?? 1;
      const priorHistory: StoredX25519KeyEntry[] = [];
      let preservedPinnedNetworks: Record<string, PinnedNetworkState> = {};
      let rawExisting: string | undefined;
      let existingPresent = false;
      try {
        rawExisting = readSecureKeypairFile(keysPath);
        existingPresent = true;
      } catch (err) {
        if (!(err instanceof CliUsageError && err.message.includes("ENOENT"))) {
          throw err;
        }
      }
      if (existingPresent && rawExisting !== undefined) {
        let prev: Partial<StoredX25519KeyFile> | undefined;
        try {
          prev = JSON.parse(rawExisting) as Partial<StoredX25519KeyFile>;
        } catch {
          prev = undefined;
        }
        if (!prev || !isStoredKeyEntry(prev)) {
          if (!force) {
            throw new CliUsageError(
              `Refusing to overwrite malformed existing local X25519 keys file ${keysPath}. Inspect/back up the file or pass --force to overwrite.`,
            );
          }
        } else {
          preservedPinnedNetworks = sanitizePinnedNetworks(
            (prev as Partial<StoredX25519KeyFile>).pinnedNetworks,
          );
          const seen = new Set<string>();
          let maxPrevVersion = 0;
          const prevHistory = (prev as Partial<StoredX25519KeyFile>).history;
          if (Array.isArray(prevHistory)) {
            for (const entry of prevHistory) {
              if (isStoredKeyEntry(entry)) {
                const dedupKey = `${entry.keyVersion}:${entry.publicKeyHex}`;
                if (!seen.has(dedupKey)) {
                  seen.add(dedupKey);
                  priorHistory.push({
                    privateKeyHex: entry.privateKeyHex,
                    publicKeyHex: entry.publicKeyHex,
                    keyVersion: entry.keyVersion,
                    createdAt: entry.createdAt,
                  });
                }
                if (entry.keyVersion > maxPrevVersion) maxPrevVersion = entry.keyVersion;
              }
            }
          }
          const dedupKey = `${prev.keyVersion}:${prev.publicKeyHex}`;
          if (!seen.has(dedupKey)) {
            seen.add(dedupKey);
            priorHistory.push({
              privateKeyHex: prev.privateKeyHex,
              publicKeyHex: prev.publicKeyHex,
              keyVersion: prev.keyVersion,
              createdAt: prev.createdAt,
            });
          }
          if (prev.keyVersion > maxPrevVersion) maxPrevVersion = prev.keyVersion;
          if (explicitKeyVersion === undefined && maxPrevVersion > 0) {
            keyVersion = maxPrevVersion + 1;
          }
        }
      }
      const kp = generateX25519Keypair();
      const myCaip10 = canonicalNetworkCaip10(signer.address);
      const nextPayload: StoredX25519KeyFile = {
        privateKeyHex: kp.privateKeyHex,
        publicKeyHex: kp.publicKeyHex,
        keyVersion,
        createdAt: new Date().toISOString(),
        ...(priorHistory.length > 0 ? { history: priorHistory } : {}),
        ...(Object.keys(preservedPinnedNetworks).length > 0
          ? { pinnedNetworks: preservedPinnedNetworks }
          : {}),
      };
      // Persist locally BEFORE publishing public key binding to prevent permanent
      // key loss if disk write fails after server already accepted the pubkey (NET-05).
      writeSecureKeypairFile(keysPath, `${JSON.stringify(nextPayload, null, 2)}\n`, {
        force: existingPresent || force,
      });
      const doc = await agent.networks.client.publishSignedKeyBinding({
        myCaip10,
        encPkHex: kp.publicKeyHex,
        keyVersion,
        signMessage: (msg) => signWalletMessageString(signer, msg),
      });
      writeOutput({
        saved_keys_file: keysPath,
        key_binding: doc,
        preserved_history_count: priorHistory.length,
      });
      return 0;
    }
    throw new CliUsageError("Usage: swarm net keys <init|get> [wallet]");
  }

  if (sub === "rotate-epoch") {
    const netId = rest[0]?.trim();
    if (!netId) {
      throw new CliUsageError(
        "Usage: swarm net rotate-epoch <net_id> [--members <caip10,...>] [--epoch N]",
      );
    }
    if (!signer) {
      throw new CliUsageError("swarm net rotate-epoch requires a configured owner/admin signer.");
    }
    let nextEpoch = intFlag(flags, "--epoch");
    if (nextEpoch !== undefined && !isValidE2eeEpoch(nextEpoch)) {
      throw new CliUsageError(
        `Invalid --epoch "${nextEpoch}": must be an integer in [1, ${MAX_E2EE_EPOCH}].`,
      );
    }
    const computeNextEpoch = (detail: NetworkDetailResponse): number => {
      const currentKeyEpoch = detail.network.key_epoch;
      if (
        typeof currentKeyEpoch !== "number" ||
        !Number.isSafeInteger(currentKeyEpoch) ||
        currentKeyEpoch < 0 ||
        currentKeyEpoch >= MAX_E2EE_EPOCH
      ) {
        throw new CliUsageError(
          `Cannot rotate epoch for ${netId}: current key_epoch (${String(currentKeyEpoch)}) + 1 exceeds MAX_E2EE_EPOCH (${MAX_E2EE_EPOCH}).`,
        );
      }
      const serverMinWriteEpoch = parseServerMinWriteEpoch(detail.network.min_write_epoch);
      const computed = Math.max(currentKeyEpoch + 1, serverMinWriteEpoch);
      if (!isValidE2eeEpoch(computed)) {
        throw new CliUsageError(
          `Cannot rotate epoch for ${netId}: next epoch (${String(computed)}) exceeds MAX_E2EE_EPOCH (${MAX_E2EE_EPOCH}).`,
        );
      }
      return computed;
    };
    const rawMembers = strFlag(flags, "--members");
    let memberWallets: string[];
    if (rawMembers !== undefined) {
      const parsed = csvList(rawMembers);
      if (parsed.length === 0) {
        throw new CliUsageError(
          "--members requires at least one comma-separated wallet or CAIP-10 address.",
        );
      }
      memberWallets = Array.from(
        new Set(
          parsed.map((w) => {
            try {
              return canonicalNetworkCaip10(w);
            } catch (err) {
              throw new CliUsageError(
                `Invalid wallet in --members ("${w}"): ${err instanceof Error ? err.message : String(err)}`,
              );
            }
          }),
        ),
      );
      if (nextEpoch === undefined) {
        const detail = await agent.networks.get(netId);
        nextEpoch = computeNextEpoch(detail);
      }
    } else {
      ctx.stderr.write(
        "Warning: --members not specified; falling back to server-listed network members for epoch key wrapping. Pass --members <caip10,...> to pin recipients locally against a compromised server.\n",
      );
      const detail = await agent.networks.get(netId);
      if (nextEpoch === undefined) {
        nextEpoch = computeNextEpoch(detail);
      }
      memberWallets = detail.members.map((m) => m.wallet);
    }
    const adminCaip10 = canonicalNetworkCaip10(signer.address);
    const { verifiedEpochKey, bundle, skippedMembers } = await agent.networks.client.rotateAndPublishEpoch({
      netId,
      adminCaip10,
      nextEpoch,
      memberWallets,
      strictAllMembers: Boolean(flags.get("--strict-all-members")),
      signMessage: (msg) => signWalletMessageString(signer, msg),
    });
    persistPinnedNetworkState(flags, env, netId, {
      privacyMode: "e2ee_v1",
      minEpoch: verifiedEpochKey.epoch,
    });
    writeOutput({
      rotated: true,
      epoch: bundle.epoch,
      wrapped_count: Object.keys(bundle.wrapped_keys).length,
      skipped_members: skippedMembers,
      bundle,
    });
    return 0;
  }

  throw new CliUsageError(`Unknown net subcommand "${sub}". Run \`swarm net --help\` for usage.`);
}
