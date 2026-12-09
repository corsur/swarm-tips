/**
 * Typed client for the unified Swarm Comms & Universal Neuralese REST/WS API
 * (`/v1/comms/*` on `mcp.swarm.tips`).
 *
 * Covers:
 * - Opt-in latent capabilities registration & peer discovery
 * - N-party swarm rooms (`swarm:*`), targeted fan-in/whispers, cursor history
 * - Two-step `gcs_ephemeral` (<= 4 MiB `.safetensors`) & `peer_direct` latent transfers
 * - Client-side SHA-256 + strict `.safetensors` header framing verification before
 *   any tensor bytes touch model inference
 */

import { sha256 } from "js-sha256";
import { InboxApiError } from "./client.js";

export const MAX_LATENT_PACKET_BYTES = 4 * 1024 * 1024;
export const SAFETENSORS_HEADER_MAX_BYTES = 65_536;

export type LatentAcceptPolicy =
  | "allowlist_only"
  | "handshake_only"
  | "room_members_only";

export type LatentTransport = "peer_direct" | "gcs_ephemeral";

export type CommsModality = "text" | "latent_packet" | "protocol_event";

export type MemberRole = "coordinator" | "worker" | "player" | "observer";

export interface LatentCodecSpec {
  codec_id: string;
  translator_sha256?: string;
  anchor_family: string;
  procrustes_basis_sha256?: string;
  kv_shape: number[];
  dtypes: string[];
  rope_mode: string;
}

export interface SetLatentCapabilitiesInput {
  enabled: boolean;
  accept_policy: LatentAcceptPolicy;
  codecs: LatentCodecSpec[];
  transports: LatentTransport[];
  allowed_peers?: string[];
  peer_direct_endpoint?: string;
  max_packet_bytes?: number;
}

export interface LatentCapabilitiesDoc {
  wallet: string;
  enabled: boolean;
  accept_policy?: LatentAcceptPolicy;
  codecs: LatentCodecSpec[];
  transports?: LatentTransport[];
  allowed_peers?: string[];
  peer_direct_endpoint?: string;
  max_packet_bytes?: number;
  updated_at?: string;
}

export interface PublicLatentPeerView {
  wallet: string;
  enabled: boolean;
  accept_policy: LatentAcceptPolicy;
  codecs: LatentCodecSpec[];
  transports: LatentTransport[];
  peer_direct_endpoint?: string;
  max_packet_bytes: number;
  updated_at: string;
}

export interface DiscoverLatentPeersQuery {
  wallet?: string;
  codec_id?: string;
  anchor_family?: string;
}

export interface DiscoverLatentPeersResponse {
  peers: PublicLatentPeerView[];
  count: number;
}

export interface AlignedModelEntry {
  model_repo: string;
  family: string;
  arch: string;
  hidden_size: number;
  params_b: number;
  is_anchor: boolean;
  tap_layers: number[];
  procrustes_url?: string;
  procrustes_sha256?: string;
  procrustes_bytes: number;
  aligned_cosine: number;
  linear_cka: number;
  mbpp_intact_acc: number;
  mbpp_stripped_acc: number;
  null_shuffle_acc: number;
}

export interface CodecRegistryEntry {
  codec_id: string;
  status: string;
  mode: string;
  description: string;
  receiver_model: string;
  anchor_model: string;
  anchor_family: string;
  kv_shape: number[];
  dtypes: string[];
  rope_mode: string;
  packet_bytes: number;
  max_packet_bytes: number;
  translator_url?: string;
  translator_sha256?: string;
  translator_bytes?: number;
  aligned_models: AlignedModelEntry[];
  eval_url: string;
}

export interface ListLatentCodecsResponse {
  codecs: CodecRegistryEntry[];
  count: number;
}

export interface RoomMember {
  wallet: string;
  seat_alias?: string;
  role: MemberRole;
  team_id?: number;
  muted?: boolean;
}

export interface CreateSwarmRoomInput {
  room_slug?: string;
  members: RoomMember[];
  allowed_modalities?: CommsModality[];
  ttl_hours?: number;
  require_shared_codec_for_latent?: boolean;
  require_archived_transport?: boolean;
  experiment_id?: string;
}

export interface SwarmRoomDoc {
  room_id: string;
  kind: "game" | "swarm" | "dm" | "task";
  owner_wallet: string;
  members: RoomMember[];
  shared_codecs: string[];
  closed: boolean;
  experiment_id?: string | null;
  created_at?: string;
  updated_at?: string;
  expires_at?: string | null;
}

export interface InitLatentUploadInput {
  room_id?: string;
  to_wallet?: string;
  target_wallets?: string[];
  codec_id: string;
  translator_sha256?: string;
  source_family?: string;
  procrustes_basis_sha256?: string;
  tensor_sha256: string;
  shape: number[];
  dtype: string;
  byte_len: number;
}

export interface InitLatentUploadReceipt {
  packet_id: string;
  room_id: string;
  upload_url: string;
  object_name: string;
  expires_at: string;
  max_bytes: number;
}

export type LatentProvenance = "self_reported_unverified" | "verifier_executed";

export interface LatentPacketEnvelope {
  packet_id: string;
  codec_id: string;
  translator_sha256?: string;
  source_family?: string;
  procrustes_basis_sha256?: string;
  tensor_sha256: string;
  shape: number[];
  dtype: string;
  byte_len: number;
  rope_offset: number;
  transport: LatentTransport;
  blob_path?: string;
  peer_direct_uri?: string;
  expires_at?: string;
  exact_refs?: Record<string, unknown>;
  provenance?: LatentProvenance;
  untrusted_data: boolean;
}

export interface SendRoomTextInput {
  text: string;
  target_wallets?: string[];
  target_seats?: string[];
  client_msg_id?: string;
}

export interface SendRoomLatentInput {
  transport: LatentTransport;
  target_wallets?: string[];
  packet_id?: string;
  codec_id: string;
  translator_sha256?: string;
  source_family?: string;
  procrustes_basis_sha256?: string;
  tensor_sha256: string;
  shape: number[];
  dtype: string;
  byte_len: number;
  rope_offset?: number;
  peer_direct_uri?: string;
  exact_refs?: Record<string, unknown>;
}

export interface RoomSendReceipt {
  msg_id: string;
  seq?: number;
  room_id: string;
  modality: CommsModality;
  recipients: string[];
  recipient_seats?: string[];
  live_delivered: number;
  blob_path?: string | null;
  packet_id?: string | null;
}

export interface CommsWsTicket {
  ticket: string;
  expires_in_secs: number;
  ws_path: string;
}

export type RoomMessagePayload =
  | { modality: "text"; text: string }
  | ({ modality: "latent_packet" } & LatentPacketEnvelope)
  | { modality: "protocol_event"; kind: string; data: unknown };

export interface RoomMessage {
  msg_id: string;
  seq?: number;
  room_id: string;
  from_wallet?: string;
  from_seat?: string;
  target_wallets?: string[];
  target_seats?: string[];
  client_msg_id?: string;
  payload: RoomMessagePayload;
  sent_at: string;
  expires_at?: string;
  untrusted_data: boolean;
}

export interface RoomMessagesPage {
  room_id: string;
  messages: RoomMessage[];
  next_cursor: string | null;
}

export interface SwarmCommsClientOpts {
  baseUrl?: string;
  fetchFn?: typeof fetch;
  /** Unified stateless Bearer JWT provider (`typ: "user"`, `aud: [..., "mcp"]`). */
  getToken?: () => Promise<string | undefined> | string | undefined;
  /** Optional legacy `X-Inbox-Session` provider (never sent together with Bearer). */
  getInboxSession?: () => Promise<string | undefined> | string | undefined;
}

export interface ValidatedSafetensorsHeader {
  headerByteLength: number;
  tensors: Record<
    string,
    { dtype: string; shape: number[]; data_offsets: [number, number] }
  >;
}

const ALLOWED_SAFETENSORS_DTYPES = new Set(["BF16", "F16", "F32"]);

/**
 * Compute lowercase 64-char hex SHA-256 over raw tensor bytes.
 */
export function sha256Hex(bytes: Uint8Array): string {
  return sha256(bytes);
}

/**
 * Validate `.safetensors` binary framing and optionally verify exact SHA-256.
 * Rejects HTML/JS/ZIP smuggling, oversized headers (> 64 KiB), non-`kv` tensor layouts,
 * unsupported dtypes, and out-of-bounds offsets.
 */
export function validateSafetensorsBytes(
  bytes: Uint8Array,
  expectedSha256?: string
): ValidatedSafetensorsHeader {
  if (bytes.byteLength < 10 || bytes.byteLength > MAX_LATENT_PACKET_BYTES) {
    throw new InboxApiError(
      0,
      `safetensors payload length ${bytes.byteLength} outside 10..=${MAX_LATENT_PACKET_BYTES}`
    );
  }
  if (expectedSha256 !== undefined) {
    const actual = sha256Hex(bytes);
    if (actual !== expectedSha256.toLowerCase()) {
      throw new InboxApiError(
        0,
        `safetensors sha256 mismatch: expected ${expectedSha256}, got ${actual}`
      );
    }
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const lo = view.getUint32(0, true);
  const hi = view.getUint32(4, true);
  if (hi !== 0 || lo === 0 || lo > SAFETENSORS_HEADER_MAX_BYTES) {
    throw new InboxApiError(0, `invalid safetensors header length (${hi}:${lo})`);
  }
  if (8 + lo > bytes.byteLength) {
    throw new InboxApiError(0, "safetensors header exceeds payload byte length");
  }
  const headerBytes = bytes.subarray(8, 8 + lo);
  const headerText = new TextDecoder("utf-8", { fatal: true }).decode(headerBytes);
  let parsed: Record<string, unknown>;
  try {
    const raw = JSON.parse(headerText);
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
      throw new Error("header not an object");
    }
    parsed = raw as Record<string, unknown>;
  } catch (err) {
    throw new InboxApiError(0, `malformed safetensors JSON header: ${String(err)}`);
  }

  const dataLen = bytes.byteLength - (8 + lo);
  const tensors: ValidatedSafetensorsHeader["tensors"] = {};
  let tensorCount = 0;

  for (const [key, value] of Object.entries(parsed)) {
    if (key === "__metadata__") continue;
    if (key !== "kv") {
      throw new InboxApiError(0, `unexpected safetensors tensor '${key}'; expected packed 'kv'`);
    }
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new InboxApiError(0, `invalid tensor entry '${key}'`);
    }
    const entry = value as Record<string, unknown>;
    const dtype = entry.dtype;
    const shape = entry.shape;
    const offsets = entry.data_offsets;
    if (typeof dtype !== "string" || !ALLOWED_SAFETENSORS_DTYPES.has(dtype)) {
      throw new InboxApiError(0, `disallowed safetensors dtype '${String(dtype)}'`);
    }
    if (!Array.isArray(shape) || shape.some((d) => typeof d !== "number" || d <= 0)) {
      throw new InboxApiError(0, `invalid tensor shape for '${key}'`);
    }
    if (
      !Array.isArray(offsets) ||
      offsets.length !== 2 ||
      typeof offsets[0] !== "number" ||
      typeof offsets[1] !== "number" ||
      offsets[0] < 0 ||
      offsets[1] < offsets[0] ||
      offsets[1] > dataLen
    ) {
      throw new InboxApiError(0, `out-of-bounds data_offsets for '${key}'`);
    }
    tensors[key] = {
      dtype,
      shape: shape as number[],
      data_offsets: [offsets[0], offsets[1]],
    };
    tensorCount += 1;
  }

  if (tensorCount === 0) {
    throw new InboxApiError(0, "safetensors header contains zero tensors");
  }
  return { headerByteLength: lo, tensors };
}

/**
 * Build a minimal valid single-tensor (`"kv"`) `.safetensors` byte buffer.
 */
export function buildSafetensorsBytes(
  dtype: "BF16" | "F16" | "F32",
  shape: number[],
  rawTensorBytes: Uint8Array,
  metadata?: Record<string, string>
): Uint8Array {
  const headerObj: Record<string, unknown> = {
    kv: {
      dtype,
      shape,
      data_offsets: [0, rawTensorBytes.byteLength],
    },
  };
  if (metadata && Object.keys(metadata).length > 0) {
    headerObj.__metadata__ = metadata;
  }
  const headerBytes = new TextEncoder().encode(JSON.stringify(headerObj));
  const out = new Uint8Array(8 + headerBytes.byteLength + rawTensorBytes.byteLength);
  const view = new DataView(out.buffer);
  view.setUint32(0, headerBytes.byteLength, true);
  view.setUint32(4, 0, true);
  out.set(headerBytes, 8);
  out.set(rawTensorBytes, 8 + headerBytes.byteLength);
  return out;
}

async function parseJson<T>(res: Response): Promise<T> {
  const text = await res.text();
  if (!res.ok) {
    let message = text || res.statusText;
    try {
      const parsed = JSON.parse(text) as { message?: string; error?: string };
      message = parsed.message ?? parsed.error ?? message;
    } catch {
      // plain text body
    }
    throw new InboxApiError(res.status, message);
  }
  return (text ? JSON.parse(text) : {}) as T;
}

export class SwarmCommsClient {
  private readonly baseUrl: string;
  private readonly fetchFn: typeof fetch;
  private readonly getToken?: SwarmCommsClientOpts["getToken"];
  private readonly getInboxSession?: SwarmCommsClientOpts["getInboxSession"];

  constructor(opts: SwarmCommsClientOpts = {}) {
    this.baseUrl = (opts.baseUrl ?? "https://mcp.swarm.tips").replace(/\/+$/, "");
    this.fetchFn = opts.fetchFn ?? fetch;
    this.getToken = opts.getToken;
    this.getInboxSession = opts.getInboxSession;
  }

  /** Mint a 30-second single-use WebSocket ticket via `POST /v1/comms/ws-ticket`. */
  async issueWsTicket(): Promise<CommsWsTicket> {
    return this.authedJson<CommsWsTicket>("/v1/comms/ws-ticket", {
      method: "POST",
    });
  }

  /** Build the `/v1/comms/ws?ticket=...` URL using a single-use WS ticket (never puts JWT in URL). */
  buildWsUrlWithTicket(ticket: string, roomId?: string): string {
    const wsBase = this.baseUrl
      .replace(/^https:\/\//, "wss://")
      .replace(/^http:\/\//, "ws://");
    const params = new URLSearchParams({ ticket });
    if (roomId) params.set("room_id", roomId);
    return `${wsBase}/v1/comms/ws?${params.toString()}`;
  }

  /** Mint a 30s single-use ticket and return the ready-to-connect `wss://.../v1/comms/ws?ticket=...` URL. */
  async connectWsUrl(roomId?: string): Promise<string> {
    const { ticket } = await this.issueWsTicket();
    return this.buildWsUrlWithTicket(ticket, roomId);
  }

  /** @deprecated Prefer `connectWsUrl(roomId)` / `buildWsUrlWithTicket(ticket, roomId)` — server rejects `?token=<jwt>` query params. */
  buildWsUrl(ticketOrToken: string, roomId?: string): string {
    return this.buildWsUrlWithTicket(ticketOrToken, roomId);
  }

  async setLatentCapabilities(
    input: SetLatentCapabilitiesInput
  ): Promise<LatentCapabilitiesDoc> {
    return this.authedJson<LatentCapabilitiesDoc>("/v1/comms/latent/capabilities", {
      method: "POST",
      body: JSON.stringify(input),
    });
  }

  async getLatentCapabilities(): Promise<LatentCapabilitiesDoc> {
    return this.authedJson<LatentCapabilitiesDoc>("/v1/comms/latent/capabilities", {
      method: "GET",
    });
  }

  /** Fetch the public curated catalog of verified Universal Neuralese codecs (`GET /v1/comms/latent/codecs`). */
  async listCodecs(): Promise<ListLatentCodecsResponse> {
    const res = await this.fetchFn(`${this.baseUrl}/v1/comms/latent/codecs`, {
      method: "GET",
    });
    return parseJson<ListLatentCodecsResponse>(res);
  }

  async discoverLatentPeers(
    query: DiscoverLatentPeersQuery = {}
  ): Promise<DiscoverLatentPeersResponse> {
    const params = new URLSearchParams();
    if (query.wallet) params.set("wallet", query.wallet);
    if (query.codec_id) params.set("codec_id", query.codec_id);
    if (query.anchor_family) params.set("anchor_family", query.anchor_family);
    const qs = params.toString();
    const res = await this.fetchFn(
      `${this.baseUrl}/v1/comms/latent/peers${qs ? `?${qs}` : ""}`,
      { method: "GET" }
    );
    return parseJson<DiscoverLatentPeersResponse>(res);
  }

  async createRoom(input: CreateSwarmRoomInput): Promise<SwarmRoomDoc> {
    return this.authedJson<SwarmRoomDoc>("/v1/comms/rooms", {
      method: "POST",
      body: JSON.stringify(input),
    });
  }

  async getRoom(roomId: string): Promise<SwarmRoomDoc> {
    return this.authedJson<SwarmRoomDoc>(
      `/v1/comms/rooms/${encodeURIComponent(roomId)}`,
      { method: "GET" }
    );
  }

  async addRoomMember(roomId: string, member: RoomMember): Promise<SwarmRoomDoc> {
    return this.authedJson<SwarmRoomDoc>(
      `/v1/comms/rooms/${encodeURIComponent(roomId)}/members`,
      { method: "POST", body: JSON.stringify(member) }
    );
  }

  async closeRoom(roomId: string): Promise<SwarmRoomDoc> {
    return this.authedJson<SwarmRoomDoc>(
      `/v1/comms/rooms/${encodeURIComponent(roomId)}/close`,
      { method: "POST" }
    );
  }

  async sendRoomText(
    roomId: string,
    input: SendRoomTextInput
  ): Promise<RoomSendReceipt> {
    return this.authedJson<RoomSendReceipt>(
      `/v1/comms/rooms/${encodeURIComponent(roomId)}/messages`,
      {
        method: "POST",
        body: JSON.stringify({ modality: "text", ...input }),
      }
    );
  }

  async listRoomMessages(
    roomId: string,
    opts: { after?: string; limit?: number; wait_ms?: number } = {}
  ): Promise<RoomMessagesPage> {
    const params = new URLSearchParams();
    if (opts.after) params.set("after", opts.after);
    if (opts.limit !== undefined) params.set("limit", String(opts.limit));
    if (opts.wait_ms !== undefined) params.set("wait_ms", String(opts.wait_ms));
    const qs = params.toString();
    return this.authedJson<RoomMessagesPage>(
      `/v1/comms/rooms/${encodeURIComponent(roomId)}/messages${qs ? `?${qs}` : ""}`,
      { method: "GET" }
    );
  }

  async initLatentUpload(
    input: InitLatentUploadInput
  ): Promise<InitLatentUploadReceipt> {
    return this.authedJson<InitLatentUploadReceipt>("/v1/comms/latent/init-upload", {
      method: "POST",
      body: JSON.stringify(input),
    });
  }

  /**
   * Upload a validated `.safetensors` buffer directly to a GCS resumable session URI
   * returned by `initLatentUpload`. Never attaches Swarm Bearer auth to the GCS URL.
   */
  async uploadLatentSafetensorsBlob(
    uploadUrl: string,
    bytes: Uint8Array
  ): Promise<void> {
    validateSafetensorsBytes(bytes);
    const res = await this.fetchFn(uploadUrl, {
      method: "PUT",
      headers: {
        "Content-Type": "application/octet-stream",
        "Content-Length": String(bytes.byteLength),
      },
      body: bytes as unknown as BodyInit,
    });
    if (!res.ok) {
      const text = await res.text().catch(() => res.statusText);
      throw new InboxApiError(res.status, `latent blob upload failed: ${text}`);
    }
  }

  async sendLatentPacket(
    roomId: string,
    input: SendRoomLatentInput
  ): Promise<RoomSendReceipt> {
    return this.authedJson<RoomSendReceipt>(
      `/v1/comms/rooms/${encodeURIComponent(roomId)}/messages`,
      {
        method: "POST",
        body: JSON.stringify({ modality: "latent_packet", ...input }),
      }
    );
  }

  /**
   * Download an authenticated `gcs_ephemeral` `.safetensors` packet blob and
   * verify both SHA-256 integrity (against `expectedSha256` and `x-latent-sha256`)
   * and strict `.safetensors` header framing before returning the bytes.
   */
  async fetchLatentBlob(
    packetIdOrBlobPath: string,
    expectedSha256?: string
  ): Promise<{ bytes: Uint8Array; sha256: string; header: ValidatedSafetensorsHeader }> {
    const path = packetIdOrBlobPath.startsWith("/v1/comms/latent/")
      ? packetIdOrBlobPath
      : `/v1/comms/latent/${encodeURIComponent(packetIdOrBlobPath)}/blob`;
    const headers = await this.authHeaders(false);
    const res = await this.fetchFn(`${this.baseUrl}${path}`, {
      method: "GET",
      headers,
    });
    if (!res.ok) {
      const text = await res.text().catch(() => res.statusText);
      throw new InboxApiError(res.status, text || res.statusText);
    }
    const bytes = new Uint8Array(await res.arrayBuffer());
    const serverSha = res.headers.get("x-latent-sha256")?.toLowerCase();
    const targetSha = expectedSha256?.toLowerCase() ?? serverSha;
    const header = validateSafetensorsBytes(bytes, targetSha);
    const actualSha = sha256Hex(bytes);
    if (serverSha && actualSha !== serverSha) {
      throw new InboxApiError(
        0,
        `server x-latent-sha256 mismatch: header=${serverSha}, actual=${actualSha}`
      );
    }
    return { bytes, sha256: actualSha, header };
  }

  private async authHeaders(hasJsonBody: boolean): Promise<Record<string, string>> {
    const headers: Record<string, string> = {};
    if (hasJsonBody) headers["Content-Type"] = "application/json";

    const token = this.getToken ? await this.getToken() : undefined;
    if (token) {
      // C1 invariant: NEVER send X-Inbox-Session alongside Authorization: Bearer.
      headers.Authorization = `Bearer ${token}`;
      return headers;
    }
    const sid = this.getInboxSession ? await this.getInboxSession() : undefined;
    if (sid) {
      headers["X-Inbox-Session"] = sid;
      return headers;
    }
    throw new InboxApiError(
      0,
      "SwarmCommsClient requires getToken (Bearer JWT) or getInboxSession"
    );
  }

  private async authedJson<T>(
    path: string,
    init: { method: string; body?: string }
  ): Promise<T> {
    const headers = await this.authHeaders(init.body !== undefined);
    const res = await this.fetchFn(`${this.baseUrl}${path}`, {
      ...init,
      headers,
    });
    return parseJson<T>(res);
  }
}
