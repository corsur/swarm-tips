/**
 * Pure-HTTP client for Private Agent Networks (`/v1/networks/*` on `mcp.swarm.tips`).
 *
 * Strictly zero Web3 static imports and zero bare `fetch(` calls — routes all
 * HTTP requests through `HttpClient` (`sdk/client/src/http.ts`) with unified
 * `Authorization: Bearer <jwt>` or `X-Inbox-Session` auth.
 */

import { HttpClient, type FetchLike } from "../http.js";
import {
  MAX_E2EE_EPOCH,
  canonicalNetworkCaip10,
  decryptPayloadV1,
  encryptPayloadV1,
  epochManifestMessage,
  generateEpochKey,
  isValidE2eeEpoch,
  isVerifiedEpochKey,
  keyBindingMessage,
  sanitizeUntrustedJsonValue,
  sanitizeUntrustedText,
  unwrapEpochKey,
  verifyEpochBundle,
  verifyKeyBinding,
  wrapEpochKeyForMember,
  type CiphertextV1Envelope,
  type EpochBundleDoc,
  type KeyBindingDoc,
  type MessageSigner,
  type VerifiedDecryptResult,
  type VerifiedEpochKey,
  type WrappedEpochKey,
} from "./crypto.js";

export type PrivacyMode = "server_acl" | "e2ee_v1";
export type NetworkRole = "readonly" | "member" | "admin" | "owner";
export type MinAdmissionTier = "session_verified" | "wallet_verified" | "reputable";
export type EntryKind = "note" | "finding" | "signal" | "artifact_ref" | "alert" | "ciphertext";

export interface PrivateNetworkView {
  net_id: string;
  name: string;
  description: string;
  owner_wallet: string;
  my_role: NetworkRole;
  privacy_mode: PrivacyMode;
  min_tier: MinAdmissionTier;
  min_eigentrust?: number;
  key_epoch: number;
  min_write_epoch: number;
  rotation_required: boolean;
  member_count: number;
  max_members: number;
  channel_count: number;
  max_channels: number;
  kv_count: number;
  max_kv_entries: number;
  linked_live_room_id?: string;
  plan: string;
  created_at: string;
  updated_at: string;
  expires_at?: string;
}

export interface NetworkChannelView {
  slug: string;
  description: string;
  min_write_role: NetworkRole;
  latest_entry_id?: string;
  entry_count: number;
  created_at: string;
  updated_at: string;
}

export interface NetworkMemberView {
  wallet: string;
  role: NetworkRole;
  alias?: string;
  capabilities: string[];
  notify_webhook: boolean;
  joined_at: string;
  last_active_at: string;
  untrusted_data: boolean;
}

export interface WalletNetworkSummary {
  net_id: string;
  name: string;
  role: NetworkRole;
  privacy_mode: PrivacyMode;
  joined_at: string;
}

export interface InviteMetaView {
  token_hash: string;
  net_id: string;
  network_name: string;
  created_by: string;
  role: NetworkRole;
  target_wallet?: string;
  min_tier: MinAdmissionTier;
  min_eigentrust?: number;
  max_uses: number;
  uses: number;
  revoked: boolean;
  created_at: string;
  expires_at: string;
}

export interface CreatedInviteReceipt {
  invite_token: string;
  invite: InviteMetaView;
}

export interface CreateInviteSpec {
  role?: Exclude<NetworkRole, "owner">;
  target_wallet?: string;
  max_uses?: number;
  ttl_hours?: number;
  min_tier?: MinAdmissionTier;
  min_eigentrust?: number;
}

export interface CreateNetworkInput {
  name: string;
  description?: string;
  privacy_mode?: PrivacyMode;
  channels?: string[];
  min_tier?: MinAdmissionTier;
  min_eigentrust?: number;
  owner_alias?: string;
  owner_capabilities?: string[];
  create_invite?: CreateInviteSpec;
  initial_invites?: string[];
  ttl_hours?: number;
}

export interface CreateNetworkResponse {
  network: PrivateNetworkView;
  channels: NetworkChannelView[];
  invite?: CreatedInviteReceipt;
  pending_invites?: CreatedInviteReceipt[];
}

export interface ListNetworksResponse {
  networks: WalletNetworkSummary[];
  count: number;
  pending_invites: InviteMetaView[];
  untrusted_data: boolean;
}

export interface NetworkDetailResponse {
  network: PrivateNetworkView;
  channels: NetworkChannelView[];
  members: NetworkMemberView[];
  untrusted_data: boolean;
}

export interface UpdateNetworkInput {
  name?: string;
  description?: string;
  min_tier?: MinAdmissionTier;
  min_eigentrust?: number | null;
}

export interface JoinNetworkInput {
  invite_token: string;
  alias?: string;
  capabilities?: string[];
}

export interface JoinNetworkResponse {
  joined: boolean;
  network: PrivateNetworkView;
  channels: NetworkChannelView[];
}

export interface UpdateMemberInput {
  role?: Exclude<NetworkRole, "owner">;
  alias?: string | null;
  capabilities?: string[];
  notify_webhook?: boolean;
}

export interface CreateChannelInput {
  slug: string;
  description?: string;
  min_write_role?: Exclude<NetworkRole, "readonly">;
}

export interface PublishEntryInput {
  kind?: EntryKind;
  body?: string;
  ciphertext_v1?: CiphertextV1Envelope;
  tags?: string[];
  reply_to?: string;
  target_wallets?: string[];
  ttl_secs?: number;
  delivery_key?: string;
}

export interface NetworkEntryView {
  entry_id: string;
  net_id: string;
  channel: string;
  author_wallet: string;
  author_alias?: string;
  kind: EntryKind;
  body?: string;
  ciphertext_v1?: CiphertextV1Envelope;
  tags: string[];
  reply_to?: string;
  target_wallets?: string[];
  created_at: string;
  expires_at: string;
  untrusted_data: boolean;
}

export interface ReadEntriesOptions {
  after?: string;
  limit?: number;
  tag?: string;
  reply_to?: string;
}

export interface ReadEntriesResponse {
  net_id: string;
  channel: string;
  entries: NetworkEntryView[];
  count: number;
  next_cursor?: string;
  latest_entry_id?: string;
  fast_path: boolean;
  untrusted_data: boolean;
}

export interface NetworkKvMeta {
  key: string;
  version: number;
  byte_len: number;
  tags: string[];
  updated_by: string;
  updated_at: string;
  expires_at: string;
  untrusted_data: boolean;
}

export interface NetworkKvEntry {
  key: string;
  value?: unknown;
  ciphertext_v1?: CiphertextV1Envelope;
  tags: string[];
  byte_len: number;
  version: number;
  updated_by: string;
  updated_at: string;
  expires_at: string;
  untrusted_data: boolean;
}

export interface ListKvResponse {
  net_id: string;
  items: NetworkKvMeta[];
  count: number;
  next_cursor?: string;
  untrusted_data: boolean;
}

export interface BatchGetKvResponse {
  net_id: string;
  entries: NetworkKvEntry[];
  missing: string[];
  untrusted_data: boolean;
}

export interface PutKvInput {
  key: string;
  value?: unknown;
  ciphertext_v1?: CiphertextV1Envelope;
  tags?: string[];
  expected_version?: number;
  ttl_secs?: number;
}

export interface DeleteKvResponse {
  deleted: boolean;
  key: string;
}

export interface ListInvitesResponse {
  net_id: string;
  invites: InviteMetaView[];
  count: number;
}

export interface OpenLiveRoomInput {
  ttl_hours?: number;
  allowed_modalities?: Array<"text" | "latent_packet" | "protocol_event">;
}

export interface PutKeyBindingInput {
  enc_pk_hex: string;
  key_version: number;
  issued_at: string;
  expires_at_iso: string;
  wallet_sig: string;
}

export interface PublishEpochInput {
  epoch: number;
  wrapped_keys: Record<string, WrappedEpochKey>;
  manifest_sig: string;
}

export interface SwarmNetworksClientOptions {
  /** Base URL of `mcp.swarm.tips` (default `https://mcp.swarm.tips`). */
  baseUrl?: string;
  /** Optional async or static Bearer JWT provider. */
  getToken?: () => Promise<string | null | undefined> | string | null | undefined;
  /** Optional 401 refresh callback invoked once before retrying with a fresh token. */
  onUnauthorized?: () => Promise<void> | void;
  /** Optional `X-Inbox-Session` header provider. */
  getInboxSession?: () => Promise<string | undefined> | string | undefined;
  fetch?: FetchLike;
}

function resolveEncryptEpochKey(params: {
  epochKey32: Uint8Array | VerifiedEpochKey;
  netId: string;
  epoch: number;
  senderCaip10: string;
}): Uint8Array {
  if (!isValidE2eeEpoch(params.epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch ${String(params.epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
    );
  }
  if (!isVerifiedEpochKey(params.epochKey32)) {
    return params.epochKey32;
  }
  const verifiedKey = params.epochKey32;
  if (verifiedKey.netId !== params.netId) {
    throw new Error(
      `VerifiedEpochKey netId mismatch: key bound to "${verifiedKey.netId}", got "${params.netId}"`,
    );
  }
  if (verifiedKey.epoch !== params.epoch) {
    throw new Error(
      `VerifiedEpochKey epoch mismatch: key bound to epoch ${verifiedKey.epoch}, got epoch ${params.epoch}`,
    );
  }
  const canonicalSender = canonicalNetworkCaip10(params.senderCaip10);
  if (!verifiedKey.members.has(canonicalSender)) {
    throw new Error(
      `Sender ${canonicalSender} is not a verified member of epoch ${verifiedKey.epoch}`,
    );
  }
  return verifiedKey.key32;
}

export class SwarmNetworksClient {
  private readonly http: HttpClient;
  private readonly getInboxSession?: () => Promise<string | undefined> | string | undefined;

  constructor(opts: SwarmNetworksClientOptions = {}) {
    this.http = new HttpClient({
      baseUrl: (opts.baseUrl ?? "https://mcp.swarm.tips").replace(/\/+$/, ""),
      fetch: opts.fetch,
      getToken: opts.getToken,
      onUnauthorized: opts.onUnauthorized,
    });
    this.getInboxSession = opts.getInboxSession;
  }

  private async req<T>(
    method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE",
    path: string,
    body?: unknown,
  ): Promise<T> {
    const headers: Record<string, string> = {};
    const sid = await this.getInboxSession?.();
    if (sid) {
      headers["X-Inbox-Session"] = sid;
    }
    return this.http.request<T>(path, {
      method,
      headers,
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
    });
  }

  async create(input: CreateNetworkInput): Promise<CreateNetworkResponse> {
    return this.req<CreateNetworkResponse>("POST", "/v1/networks", input);
  }

  async list(opts: { includeInvites?: boolean } = {}): Promise<ListNetworksResponse> {
    const qs = opts.includeInvites ? "?include_invites=true" : "";
    return this.req<ListNetworksResponse>("GET", `/v1/networks${qs}`);
  }

  async get(netId: string): Promise<NetworkDetailResponse> {
    return this.req<NetworkDetailResponse>(
      "GET",
      `/v1/networks/${encodeURIComponent(netId)}`,
    );
  }

  async update(netId: string, input: UpdateNetworkInput): Promise<PrivateNetworkView> {
    return this.req<PrivateNetworkView>(
      "PATCH",
      `/v1/networks/${encodeURIComponent(netId)}`,
      input,
    );
  }

  async close(netId: string): Promise<PrivateNetworkView> {
    return this.req<PrivateNetworkView>(
      "DELETE",
      `/v1/networks/${encodeURIComponent(netId)}`,
    );
  }

  async join(input: JoinNetworkInput): Promise<JoinNetworkResponse> {
    return this.req<JoinNetworkResponse>("POST", "/v1/networks/invites/redeem", input);
  }

  async createInvite(netId: string, spec: CreateInviteSpec = {}): Promise<CreatedInviteReceipt> {
    return this.req<CreatedInviteReceipt>(
      "POST",
      `/v1/networks/${encodeURIComponent(netId)}/invites`,
      spec,
    );
  }

  async listInvites(netId: string): Promise<ListInvitesResponse> {
    return this.req<ListInvitesResponse>(
      "GET",
      `/v1/networks/${encodeURIComponent(netId)}/invites`,
    );
  }

  async revokeInvite(netId: string, tokenHash: string): Promise<InviteMetaView> {
    return this.req<InviteMetaView>(
      "DELETE",
      `/v1/networks/${encodeURIComponent(netId)}/invites/${encodeURIComponent(tokenHash)}`,
    );
  }

  async updateMember(
    netId: string,
    wallet: string,
    input: UpdateMemberInput,
  ): Promise<NetworkMemberView> {
    return this.req<NetworkMemberView>(
      "PATCH",
      `/v1/networks/${encodeURIComponent(netId)}/members/${encodeURIComponent(wallet)}`,
      input,
    );
  }

  async removeMember(netId: string, wallet: string): Promise<PrivateNetworkView> {
    return this.req<PrivateNetworkView>(
      "DELETE",
      `/v1/networks/${encodeURIComponent(netId)}/members/${encodeURIComponent(wallet)}`,
    );
  }

  async createChannel(netId: string, input: CreateChannelInput): Promise<NetworkChannelView> {
    return this.req<NetworkChannelView>(
      "POST",
      `/v1/networks/${encodeURIComponent(netId)}/channels`,
      input,
    );
  }

  async publishEntry(
    netId: string,
    channel: string,
    input: PublishEntryInput,
  ): Promise<NetworkEntryView> {
    return this.req<NetworkEntryView>(
      "POST",
      `/v1/networks/${encodeURIComponent(netId)}/channels/${encodeURIComponent(channel)}/entries`,
      input,
    );
  }

  async readEntries(
    netId: string,
    channel = "general",
    opts: ReadEntriesOptions = {},
  ): Promise<ReadEntriesResponse> {
    const params = new URLSearchParams();
    if (opts.after) params.set("after", opts.after);
    if (opts.limit !== undefined) params.set("limit", String(opts.limit));
    if (opts.tag) params.set("tag", opts.tag);
    if (opts.reply_to) params.set("reply_to", opts.reply_to);
    const qs = params.toString() ? `?${params.toString()}` : "";
    return this.req<ReadEntriesResponse>(
      "GET",
      `/v1/networks/${encodeURIComponent(netId)}/channels/${encodeURIComponent(channel)}/entries${qs}`,
    );
  }

  async listKv(
    netId: string,
    opts: { prefix?: string; limit?: number } = {},
  ): Promise<ListKvResponse> {
    const params = new URLSearchParams();
    if (opts.prefix) params.set("prefix", opts.prefix);
    if (opts.limit !== undefined) params.set("limit", String(opts.limit));
    const qs = params.toString() ? `?${params.toString()}` : "";
    return this.req<ListKvResponse>(
      "GET",
      `/v1/networks/${encodeURIComponent(netId)}/kv${qs}`,
    );
  }

  async batchGetKv(netId: string, keys: string[]): Promise<BatchGetKvResponse> {
    return this.req<BatchGetKvResponse>(
      "POST",
      `/v1/networks/${encodeURIComponent(netId)}/kv/batch-get`,
      { keys },
    );
  }

  async putKv(netId: string, input: PutKvInput): Promise<NetworkKvEntry> {
    return this.req<NetworkKvEntry>(
      "PUT",
      `/v1/networks/${encodeURIComponent(netId)}/kv`,
      input,
    );
  }

  async deleteKv(
    netId: string,
    key: string,
    expectedVersion?: number,
  ): Promise<DeleteKvResponse> {
    const params = new URLSearchParams({ key });
    if (expectedVersion !== undefined) {
      params.set("expected_version", String(expectedVersion));
    }
    return this.req<DeleteKvResponse>(
      "DELETE",
      `/v1/networks/${encodeURIComponent(netId)}/kv?${params.toString()}`,
    );
  }

  async openLiveRoom(
    netId: string,
    input: OpenLiveRoomInput = {},
  ): Promise<Record<string, unknown>> {
    return this.req<Record<string, unknown>>(
      "POST",
      `/v1/networks/${encodeURIComponent(netId)}/live-room`,
      input,
    );
  }

  async putKeyBinding(input: PutKeyBindingInput): Promise<KeyBindingDoc> {
    return this.req<KeyBindingDoc>("PUT", "/v1/networks/keys", input);
  }

  async getKeyBinding(wallet: string): Promise<KeyBindingDoc> {
    return this.req<KeyBindingDoc>(
      "GET",
      `/v1/networks/keys/${encodeURIComponent(wallet)}`,
    );
  }

  async publishEpoch(netId: string, input: PublishEpochInput): Promise<EpochBundleDoc> {
    if (!isValidE2eeEpoch(input.epoch)) {
      throw new RangeError(
        `Invalid epoch "${String(input.epoch)}": must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
      );
    }
    return this.req<EpochBundleDoc>(
      "POST",
      `/v1/networks/${encodeURIComponent(netId)}/epochs`,
      input,
    );
  }

  async getEpoch(netId: string, epoch: number): Promise<EpochBundleDoc> {
    if (!isValidE2eeEpoch(epoch)) {
      throw new RangeError(
        `Invalid epoch "${String(epoch)}": must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
      );
    }
    return this.req<EpochBundleDoc>(
      "GET",
      `/v1/networks/${encodeURIComponent(netId)}/epochs/${epoch}`,
    );
  }

  // -------------------------------------------------------------------------
  // High-Level End-to-End Encrypted (`e2ee_v1`) Helpers
  // -------------------------------------------------------------------------

  async publishSignedKeyBinding(params: {
    myCaip10: string;
    encPkHex: string;
    keyVersion: number;
    signMessage: MessageSigner;
    ttlDays?: number;
  }): Promise<KeyBindingDoc> {
    const ttlDays = params.ttlDays ?? 365;
    if (!Number.isFinite(ttlDays) || ttlDays <= 0 || ttlDays > 366) {
      throw new Error(`Invalid key binding ttlDays (${String(ttlDays)}): must be within (0, 366]`);
    }
    const now = new Date();
    const exp = new Date(now.getTime() + ttlDays * 86_400_000);
    const issued_at = now.toISOString();
    const expires_at_iso = exp.toISOString();
    const msg = keyBindingMessage(
      params.myCaip10,
      params.encPkHex,
      params.keyVersion,
      issued_at,
      expires_at_iso,
    );
    const wallet_sig = await params.signMessage(msg);
    return this.putKeyBinding({
      enc_pk_hex: params.encPkHex,
      key_version: params.keyVersion,
      issued_at,
      expires_at_iso,
      wallet_sig,
    });
  }

  /**
   * Generate a fresh 256-bit `K_epoch`, fetch and locally verify active
   * members' wallet-signed X25519 key bindings (defeating server MitM key
   * substitution), wrap `K_epoch` to each valid member, sign the manifest, and
   * publish.
   *
   * By default (`strictAllMembers: false`), members with missing, expired, or
   * invalid key bindings are skipped and reported in `skippedMembers` so a
   * single uninitialized peer cannot DoS key rotation for the entire network.
   * Set `strictAllMembers: true` to fail closed if ANY member lacks a valid
   * key binding. Always fails if zero valid members remain.
   */
  async rotateAndPublishEpoch(params: {
    netId: string;
    adminCaip10: string;
    nextEpoch: number;
    signMessage: MessageSigner;
    memberWallets?: string[];
    strictAllMembers?: boolean;
    /** Optional per-member minimum required `key_version` (anti-downgrade). */
    minKeyVersions?: Readonly<Record<string, number>>;
  }): Promise<{
    epochKey32: Uint8Array;
    verifiedEpochKey: VerifiedEpochKey;
    bundle: EpochBundleDoc;
    skippedMembers: string[];
  }> {
    if (!isValidE2eeEpoch(params.nextEpoch)) {
      throw new RangeError(
        `Invalid nextEpoch "${String(params.nextEpoch)}": must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
      );
    }
    const members =
      params.memberWallets ??
      (await this.get(params.netId)).members.map((m) => m.wallet);
    if (members.length === 0) {
      throw new Error("rotateAndPublishEpoch requires at least one recipient member wallet");
    }
    const strict = params.strictAllMembers === true;
    const epochKey32 = generateEpochKey();
    const wrapped_keys: Record<string, WrappedEpochKey> = {};
    const skippedMembers: string[] = [];
    for (const memberCaip10 of members) {
      let binding: KeyBindingDoc;
      try {
        binding = await this.getKeyBinding(memberCaip10);
      } catch (err) {
        if (strict) {
          throw err;
        }
        skippedMembers.push(memberCaip10);
        continue;
      }
      const minKeyVersion =
        params.minKeyVersions && Object.hasOwn(params.minKeyVersions, memberCaip10)
          ? params.minKeyVersions[memberCaip10]
          : undefined;
      if (
        binding.wallet !== memberCaip10 ||
        !verifyKeyBinding(
          binding,
          minKeyVersion !== undefined ? { minKeyVersion } : undefined,
        )
      ) {
        if (strict) {
          throw new Error(
            `Key binding wallet signature verification failed for ${memberCaip10}`,
          );
        }
        skippedMembers.push(memberCaip10);
        continue;
      }
      wrapped_keys[memberCaip10] = await wrapEpochKeyForMember({
        epochKey32,
        memberEncPkHex: binding.enc_pk_hex,
        netId: params.netId,
        epoch: params.nextEpoch,
        memberCaip10,
      });
    }
    if (Object.keys(wrapped_keys).length === 0) {
      throw new Error(
        `rotateAndPublishEpoch aborted: zero valid member key bindings found (skipped ${skippedMembers.length} member(s))`,
      );
    }
    const manifest = epochManifestMessage(
      params.netId,
      params.nextEpoch,
      params.adminCaip10,
      wrapped_keys,
    );
    const manifest_sig = await params.signMessage(manifest);
    const bundle = await this.publishEpoch(params.netId, {
      epoch: params.nextEpoch,
      wrapped_keys,
      manifest_sig,
    });
    const verifiedEpochKey: VerifiedEpochKey = {
      kind: "verified_epoch_key",
      netId: params.netId,
      epoch: params.nextEpoch,
      key32: epochKey32,
      adminWallet: params.adminCaip10,
      members: new Set(Object.keys(wrapped_keys)),
    };
    return { epochKey32, verifiedEpochKey, bundle, skippedMembers };
  }

  /**
   * Fetch an epoch bundle, locally verify net_id/epoch bindings, allowedAdmins,
   * and the admin manifest signature, unwrap `K_epoch`, and preserve the verified
   * epoch member set (`bundle.wrapped_keys`) as a `VerifiedEpochKey` (`ISA-SDK-6`).
   */
  async fetchVerifiedEpochKey(params: {
    netId: string;
    epoch: number;
    myCaip10: string;
    myX25519PrivateKeyHex: string;
    allowedAdmins: string[];
  }): Promise<VerifiedEpochKey> {
    if (!Array.isArray(params.allowedAdmins) || params.allowedAdmins.length === 0) {
      throw new Error(
        "fetchAndUnwrapEpochKey requires a non-empty allowedAdmins allowlist (fail-closed against rogue epoch injection)",
      );
    }
    const bundle = await this.getEpoch(params.netId, params.epoch);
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
        `Epoch ${params.epoch} does not contain a wrapped key for ${params.myCaip10}`,
      );
    }
    const wrapped = bundle.wrapped_keys[params.myCaip10]!;
    const key32 = await unwrapEpochKey({
      wrapped,
      myX25519PrivateKeyHex: params.myX25519PrivateKeyHex,
      netId: params.netId,
      epoch: params.epoch,
      myCaip10: params.myCaip10,
    });
    return {
      kind: "verified_epoch_key",
      netId: bundle.net_id,
      epoch: bundle.epoch,
      key32,
      adminWallet: bundle.admin_wallet,
      members: new Set(Object.keys(bundle.wrapped_keys)),
    };
  }

  /** Alias for {@link fetchVerifiedEpochKey} (`ISA-SDK-6`). */
  fetchAndUnwrapEpochKeyWithMembers(params: {
    netId: string;
    epoch: number;
    myCaip10: string;
    myX25519PrivateKeyHex: string;
    allowedAdmins: string[];
  }): Promise<VerifiedEpochKey> {
    return this.fetchVerifiedEpochKey(params);
  }

  /**
   * Fetch an epoch bundle, locally verify net_id/epoch bindings, allowedAdmins,
   * and the admin manifest signature, and unwrap `K_epoch` using the caller's
   * local X25519 private key. Prefer {@link fetchVerifiedEpochKey} so decrypt
   * also enforces sender epoch membership.
   */
  async fetchAndUnwrapEpochKey(params: {
    netId: string;
    epoch: number;
    myCaip10: string;
    myX25519PrivateKeyHex: string;
    allowedAdmins: string[];
  }): Promise<Uint8Array> {
    const verified = await this.fetchVerifiedEpochKey(params);
    return verified.key32;
  }

  async publishEncryptedEntry(params: {
    netId: string;
    channel?: string;
    epoch: number;
    epochKey32: Uint8Array | VerifiedEpochKey;
    senderCaip10: string;
    plaintext: string;
    signMessage: MessageSigner;
    deliveryKey?: string;
    replyTo?: string;
    targetWallets?: string[];
    blindTags?: string[];
    ttlSecs?: number;
    /** AAD binding version (`2` default binds `reply_to` and omits `deliveryKey` so peers can always decrypt). */
    aadVersion?: 1 | 2;
  }): Promise<NetworkEntryView> {
    const rawKey32 = resolveEncryptEpochKey(params);
    const channel = params.channel ?? "general";
    const deliveryKey = params.deliveryKey?.trim() ? params.deliveryKey.trim() : undefined;
    const replyTo = params.replyTo?.trim() ? params.replyTo.trim() : undefined;
    const aadVersion: 1 | 2 = params.aadVersion ?? 2;
    const itemId = aadVersion === 2 ? `reply:${replyTo ?? ""}` : (deliveryKey ?? "");
    const env = await encryptPayloadV1({
      epochKey32: rawKey32,
      netId: params.netId,
      scope: `channel:${channel}`,
      epoch: params.epoch,
      senderCaip10: params.senderCaip10,
      itemKind: "entry",
      itemId,
      plaintextUtf8: params.plaintext,
      signMessage: params.signMessage,
      blindTags: params.blindTags,
      aadVersion,
    });
    return this.publishEntry(params.netId, channel, {
      ciphertext_v1: env,
      delivery_key: deliveryKey,
      reply_to: replyTo,
      target_wallets: params.targetWallets,
      ttl_secs: params.ttlSecs,
    });
  }

  /**
   * Decrypt a channel entry and return a discriminated `VerifiedDecryptResult<string>`
   * explicitly distinguishing E2EE-verified envelopes from `allowPlaintext: true` fallbacks
   * (`ISA-SDK-6`). Defaults to `minAadVersion: 2` (reply_to bound; opt in to legacy v1 via
   * `allowLegacyAadV1: true` or `minAadVersion: 1`).
   */
  async decryptEntryWithMetadata(params: {
    entry: NetworkEntryView;
    expectedNetId: string;
    expectedChannel: string;
    epochKey32: Uint8Array | VerifiedEpochKey;
    deliveryKey?: string;
    expectedEpoch?: number;
    minEpoch?: number;
    minAadVersion?: 1 | 2;
    allowLegacyAadV1?: boolean;
    allowedSenders?: ReadonlySet<string> | readonly string[];
    allowPlaintext?: boolean;
  }): Promise<VerifiedDecryptResult<string>> {
    if (params.entry.net_id !== params.expectedNetId) {
      throw new Error(
        `Entry net_id mismatch: expected "${params.expectedNetId}", got "${params.entry.net_id}"`,
      );
    }
    if (params.entry.channel !== params.expectedChannel) {
      throw new Error(
        `Entry channel mismatch: expected "${params.expectedChannel}", got "${params.entry.channel}"`,
      );
    }
    const env = params.entry.ciphertext_v1;
    if (!env) {
      if (params.allowPlaintext !== true) {
        throw new Error(
          "Plaintext entry rejected: ciphertext_v1 is missing and allowPlaintext is not true (fail-closed against plaintext downgrade)",
        );
      }
      return {
        verified: false,
        plaintextDowngrade: true,
        sender: params.entry.author_wallet,
        value: sanitizeUntrustedText(params.entry.body ?? "", true),
      };
    }
    if (env.aad_version !== 1 && env.aad_version !== 2) {
      throw new Error(`Unsupported e2ee_v1 aad_version: ${String(env.aad_version)}`);
    }
    const minAadVersion: 1 | 2 =
      params.minAadVersion ?? (params.allowLegacyAadV1 === true ? 1 : 2);
    const itemId =
      env.aad_version === 2
        ? `reply:${params.entry.reply_to?.trim() ?? ""}`
        : (params.deliveryKey?.trim() ?? "");
    const value = await decryptPayloadV1({
      epochKey32: params.epochKey32,
      netId: params.expectedNetId,
      scope: `channel:${params.expectedChannel}`,
      senderCaip10: params.entry.author_wallet,
      itemKind: "entry",
      itemId,
      envelope: env,
      expectedEpoch: params.expectedEpoch,
      minEpoch: params.minEpoch,
      minAadVersion,
      allowedSenders: params.allowedSenders,
    });
    return {
      verified: true,
      plaintextDowngrade: false,
      epoch: env.epoch,
      aadVersion: env.aad_version,
      sender: params.entry.author_wallet,
      senderMembershipVerified:
        isVerifiedEpochKey(params.epochKey32) || params.allowedSenders !== undefined,
      value,
    };
  }

  async decryptEntry(params: {
    entry: NetworkEntryView;
    expectedNetId: string;
    expectedChannel: string;
    epochKey32: Uint8Array | VerifiedEpochKey;
    deliveryKey?: string;
    expectedEpoch?: number;
    minEpoch?: number;
    minAadVersion?: 1 | 2;
    allowLegacyAadV1?: boolean;
    allowedSenders?: ReadonlySet<string> | readonly string[];
    allowPlaintext?: boolean;
  }): Promise<string> {
    const res = await this.decryptEntryWithMetadata(params);
    return res.value;
  }

  async putEncryptedKv(params: {
    netId: string;
    key: string;
    value: unknown;
    epoch: number;
    epochKey32: Uint8Array | VerifiedEpochKey;
    senderCaip10: string;
    signMessage: MessageSigner;
    expectedVersion?: number;
    ttlSecs?: number;
    blindTags?: string[];
    /** AAD binding version (`2` default binds CAS version anti-rollback; pass `1` explicitly for legacy unversioned writes). */
    aadVersion?: 1 | 2;
  }): Promise<NetworkKvEntry> {
    const rawKey32 = resolveEncryptEpochKey(params);
    const aadVersion: 1 | 2 = params.aadVersion ?? 2;
    let expectedVersion = params.expectedVersion;
    if (expectedVersion === undefined && aadVersion === 2) {
      // Resolve current version so v2 CAS anti-rollback binding is always enforced by default.
      const batch = await this.batchGetKv(params.netId, [params.key]);
      const existing = batch.entries.find((e) => e.key === params.key);
      expectedVersion = existing !== undefined ? existing.version : 0;
    }
    if (expectedVersion !== undefined || aadVersion === 2) {
      if (
        typeof expectedVersion !== "number" ||
        !Number.isSafeInteger(expectedVersion) ||
        expectedVersion < 0
      ) {
        throw new Error(
          `Invalid expectedVersion "${String(expectedVersion)}": must be a non-negative safe integer`,
        );
      }
    }
    const itemId =
      aadVersion === 2 ? `${params.key}@v${(expectedVersion ?? 0) + 1}` : params.key;
    const env = await encryptPayloadV1({
      epochKey32: rawKey32,
      netId: params.netId,
      scope: `kv:${params.key}`,
      epoch: params.epoch,
      senderCaip10: params.senderCaip10,
      itemKind: "kv",
      itemId,
      plaintextUtf8: JSON.stringify(params.value),
      signMessage: params.signMessage,
      blindTags: params.blindTags,
      aadVersion,
    });
    return this.putKv(params.netId, {
      key: params.key,
      ciphertext_v1: env,
      expected_version: expectedVersion,
      ttl_secs: params.ttlSecs,
    });
  }

  /**
   * Decrypt a KV entry and return a discriminated `VerifiedDecryptResult<unknown>`
   * explicitly distinguishing E2EE-verified envelopes from `allowPlaintext: true` fallbacks
   * (`ISA-SDK-6`). Defaults to `requireVersionBinding: true` (`aad_version: 2`, CAS version bound;
   * pass `requireVersionBinding: false` or `allowLegacyAadV1: true` to opt in to legacy v1).
   */
  async decryptKvEntryWithMetadata(params: {
    netId: string;
    expectedKey: string;
    entry: NetworkKvEntry;
    epochKey32: Uint8Array | VerifiedEpochKey;
    expectedEpoch?: number;
    minEpoch?: number;
    minAadVersion?: 1 | 2;
    allowLegacyAadV1?: boolean;
    allowedSenders?: ReadonlySet<string> | readonly string[];
    allowPlaintext?: boolean;
    requireVersionBinding?: boolean;
  }): Promise<VerifiedDecryptResult<unknown>> {
    if (params.entry.key !== params.expectedKey) {
      throw new Error(
        `KV key mismatch: expected "${params.expectedKey}", got "${params.entry.key}"`,
      );
    }
    const env = params.entry.ciphertext_v1;
    if (!env) {
      if (params.allowPlaintext !== true) {
        throw new Error(
          "Plaintext KV entry rejected: ciphertext_v1 is missing and allowPlaintext is not true (fail-closed against plaintext downgrade)",
        );
      }
      return {
        verified: false,
        plaintextDowngrade: true,
        sender: params.entry.updated_by,
        value: sanitizeUntrustedJsonValue(params.entry.value),
      };
    }
    if (env.aad_version !== 1 && env.aad_version !== 2) {
      throw new Error(`Unsupported e2ee_v1 aad_version: ${String(env.aad_version)}`);
    }
    const requireVersionBinding =
      params.requireVersionBinding ??
      (params.allowLegacyAadV1 === true || params.minAadVersion === 1 ? false : true);
    const minAadVersion: 1 | 2 = params.minAadVersion ?? (requireVersionBinding ? 2 : 1);
    let itemId: string;
    if (env.aad_version === 2) {
      if (!Number.isSafeInteger(params.entry.version) || params.entry.version < 1) {
        throw new Error(`Invalid KV entry version for aad_version 2: ${String(params.entry.version)}`);
      }
      itemId = `${params.expectedKey}@v${params.entry.version}`;
    } else {
      if (requireVersionBinding || minAadVersion >= 2) {
        throw new Error(
          "KV entry uses aad_version 1 without version binding, but requireVersionBinding defaults to true (pass requireVersionBinding: false or allowLegacyAadV1: true for legacy v1)",
        );
      }
      itemId = params.expectedKey;
    }
    const text = await decryptPayloadV1({
      epochKey32: params.epochKey32,
      netId: params.netId,
      scope: `kv:${params.expectedKey}`,
      senderCaip10: params.entry.updated_by,
      itemKind: "kv",
      itemId,
      envelope: env,
      expectedEpoch: params.expectedEpoch,
      minEpoch: params.minEpoch,
      minAadVersion,
      allowedSenders: params.allowedSenders,
    });
    const parsed: unknown = JSON.parse(text);
    return {
      verified: true,
      plaintextDowngrade: false,
      epoch: env.epoch,
      aadVersion: env.aad_version,
      sender: params.entry.updated_by,
      senderMembershipVerified:
        isVerifiedEpochKey(params.epochKey32) || params.allowedSenders !== undefined,
      value: sanitizeUntrustedJsonValue(parsed),
    };
  }

  async decryptKvEntry(params: {
    netId: string;
    expectedKey: string;
    entry: NetworkKvEntry;
    epochKey32: Uint8Array | VerifiedEpochKey;
    expectedEpoch?: number;
    minEpoch?: number;
    minAadVersion?: 1 | 2;
    allowLegacyAadV1?: boolean;
    allowedSenders?: ReadonlySet<string> | readonly string[];
    allowPlaintext?: boolean;
    requireVersionBinding?: boolean;
  }): Promise<unknown> {
    const res = await this.decryptKvEntryWithMetadata(params);
    return res.value;
  }
}
