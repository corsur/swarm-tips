import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, resolve } from "node:path";
import type { SwarmAgent } from "../agent.js";
import type { SwarmSigner } from "../signer/types.js";
import {
  canonicalNetworkCaip10,
  generateX25519Keypair,
  type EntryKind,
  type MinAdmissionTier,
  type NetworkRole,
  type PrivacyMode,
} from "../networks/index.js";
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
  post <net_id> [channel] <body?>   Post an entry to a channel (--channel, --kind, --tags, --reply-to, --target-wallets, --delivery-key, --ttl-secs)
  read <net_id> [channel]           Read cursor-paged entries (--after, --limit, --tag, --reply-to)
  kv <net_id> <list|get|set|del>    Shared versioned CAS KV memory (--prefix, --expected-version, --ttl-secs, --tags)
  keys <init|get> [wallet]          Generate/publish 0o600 local X25519 key binding or fetch peer key binding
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

function defaultKeysFilePath(env: Record<string, string | undefined>): string {
  const override = env.SWARM_NETWORK_KEYS_FILE?.trim();
  if (override) return resolve(override);
  return resolve(homedir(), ".swarm-tips", "network-e2ee-keys.json");
}

function assertFileMode0600(filePath: string, label: string): void {
  const st = lstatSync(filePath);
  if (st.isSymbolicLink() || !st.isFile()) {
    throw new CliUsageError(
      `Refusing to read ${label} ${filePath}: must be a regular file (symlinks and special files are not allowed).`,
    );
  }
  if (process.platform === "win32") return;
  if ((st.mode & 0o077) !== 0) {
    throw new CliUsageError(
      `Refusing to read ${label} ${filePath}: permissions are too open (${(st.mode & 0o777).toString(8)}). Run \`chmod 600 ${filePath}\`.`,
    );
  }
}

interface StoredX25519KeyEntry {
  privateKeyHex: string;
  publicKeyHex: string;
  keyVersion: number;
  createdAt: string;
}

interface StoredX25519KeyFile extends StoredX25519KeyEntry {
  history?: StoredX25519KeyEntry[];
}

function isStoredKeyEntry(v: unknown): v is StoredX25519KeyEntry {
  if (!v || typeof v !== "object") return false;
  const o = v as Record<string, unknown>;
  return (
    typeof o.privateKeyHex === "string" &&
    typeof o.publicKeyHex === "string" &&
    typeof o.keyVersion === "number" &&
    Number.isSafeInteger(o.keyVersion) &&
    o.keyVersion >= 1 &&
    typeof o.createdAt === "string"
  );
}

function writeStrict0600Json(filePath: string, payload: unknown): void {
  try {
    const existing = lstatSync(filePath);
    if (existing.isSymbolicLink() || !existing.isFile()) {
      throw new CliUsageError(
        `Refusing to write ${filePath}: target must be a regular file (symlinks and special files are not allowed).`,
      );
    }
  } catch (err) {
    if ((err as NodeJS.ErrnoException)?.code !== "ENOENT") {
      throw err;
    }
  }
  const dir = dirname(filePath);
  if (!existsSync(dir)) {
    mkdirSync(dir, { recursive: true, mode: 0o700 });
  }
  writeFileSync(filePath, `${JSON.stringify(payload, null, 2)}\n`, {
    encoding: "utf8",
    mode: 0o600,
  });
  if (process.platform !== "win32") {
    chmodSync(filePath, 0o600);
  }
}

async function resolveInviteToken(ctx: NetCliContext): Promise<string> {
  const inviteFile = strFlag(ctx.flags, "--invite-file")?.trim();
  if (inviteFile) {
    const resolved = resolve(inviteFile);
    assertFileMode0600(resolved, "--invite-file");
    const token = readFileSync(resolved, "utf8").trim();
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
        "Usage: swarm net post <net_id> [channel] <body> [--channel general] [--kind note|finding|signal|artifact_ref|alert] [--tags a,b]",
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
        "Usage: swarm net read <net_id> [channel] [--after <cursor>] [--limit N] [--tag <t>]",
      );
    }
    const channel = strFlag(flags, "--channel")?.trim() || rest[1]?.trim() || "general";
    writeOutput(
      await agent.networks.readEntries(netId, channel, {
        ...(strFlag(flags, "--after") ? { after: strFlag(flags, "--after") } : {}),
        ...(intFlag(flags, "--limit") !== undefined ? { limit: intFlag(flags, "--limit") } : {}),
        ...(strFlag(flags, "--tag") ? { tag: strFlag(flags, "--tag") } : {}),
        ...(strFlag(flags, "--reply-to") ? { reply_to: strFlag(flags, "--reply-to") } : {}),
      }),
    );
    return 0;
  }

  if (sub === "kv") {
    const [netId, action, arg1, arg2] = rest;
    if (!netId || !action) {
      throw new CliUsageError(
        "Usage: swarm net kv <net_id> <list|get|set|del> [key] [json-value] [--prefix p] [--expected-version N] [--ttl-secs S]",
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
      const keys = rest.slice(2).filter((k) => k.trim().length > 0);
      if (keys.length === 0) {
        throw new CliUsageError("Usage: swarm net kv <net_id> get <key1> [key2 ...]");
      }
      writeOutput(await agent.networks.batchGetKv(netId, keys));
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
      const explicitKeyVersion = intFlag(flags, "--key-version");
      let keyVersion = explicitKeyVersion ?? 1;
      const priorHistory: StoredX25519KeyEntry[] = [];
      let existingPresent = false;
      try {
        lstatSync(keysPath);
        existingPresent = true;
      } catch (err) {
        if ((err as NodeJS.ErrnoException)?.code !== "ENOENT") {
          throw err;
        }
      }
      if (existingPresent) {
        assertFileMode0600(keysPath, "keys file");
        try {
          const prev = JSON.parse(readFileSync(keysPath, "utf8")) as Partial<StoredX25519KeyFile>;
          const seen = new Set<string>();
          let maxPrevVersion = 0;
          if (Array.isArray(prev.history)) {
            for (const entry of prev.history) {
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
          if (isStoredKeyEntry(prev)) {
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
          } else if (typeof prev.keyVersion === "number" && prev.keyVersion > maxPrevVersion) {
            maxPrevVersion = prev.keyVersion;
          }
          if (explicitKeyVersion === undefined && maxPrevVersion > 0) {
            keyVersion = maxPrevVersion + 1;
          }
        } catch {
          // overwrite malformed file on explicit init
        }
      }
      const kp = generateX25519Keypair();
      const myCaip10 = canonicalNetworkCaip10(signer.address);
      const doc = await agent.networks.client.publishSignedKeyBinding({
        myCaip10,
        encPkHex: kp.publicKeyHex,
        keyVersion,
        signMessage: (msg) => signWalletMessageString(signer, msg),
      });
      const nextPayload: StoredX25519KeyFile = {
        privateKeyHex: kp.privateKeyHex,
        publicKeyHex: kp.publicKeyHex,
        keyVersion,
        createdAt: new Date().toISOString(),
        ...(priorHistory.length > 0 ? { history: priorHistory } : {}),
      };
      writeStrict0600Json(keysPath, nextPayload);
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
        nextEpoch = Math.max(detail.network.key_epoch + 1, detail.network.min_write_epoch);
      }
    } else {
      ctx.stderr.write(
        "Warning: --members not specified; falling back to server-listed network members for epoch key wrapping. Pass --members <caip10,...> to pin recipients locally against a compromised server.\n",
      );
      const detail = await agent.networks.get(netId);
      if (nextEpoch === undefined) {
        nextEpoch = Math.max(detail.network.key_epoch + 1, detail.network.min_write_epoch);
      }
      memberWallets = detail.members.map((m) => m.wallet);
    }
    const adminCaip10 = canonicalNetworkCaip10(signer.address);
    const { bundle, skippedMembers } = await agent.networks.client.rotateAndPublishEpoch({
      netId,
      adminCaip10,
      nextEpoch,
      memberWallets,
      strictAllMembers: Boolean(flags.get("--strict-all-members")),
      signMessage: (msg) => signWalletMessageString(signer, msg),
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
