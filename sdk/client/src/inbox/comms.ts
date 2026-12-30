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
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  ALLOWED_LATENT_LAYOUTS,
  ALLOWED_SAFETENSORS_DTYPES as CONTRACT_ALLOWED_SAFETENSORS_DTYPES,
  DTYPE_BYTE_WIDTHS,
  MAX_LATENT_PACKET_BYTES,
  MAX_SAFETENSORS_HEADER_BYTES,
  MAX_SAFETENSORS_HEADER_PADDING_BYTES,
  MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES,
  MAX_SAFETENSORS_METADATA_BYTES,
  MAX_SAFETENSORS_METADATA_KEYS,
  MIN_LATENT_PACKET_BYTES,
  SAFETENSORS_HEADER_PREFIX_BYTES,
  SWARM_COMMS_CONTRACT,
  type AllowedSafetensorsDtype,
  type SwarmCommsContract,
} from "../generated/swarm-comms-contract.js";
import {
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  readBoundedBytes,
  readBoundedText,
  safeFetch,
  type FetchLike,
} from "../http.js";
import { InboxApiError } from "./client.js";

export { MAX_LATENT_PACKET_BYTES, SWARM_COMMS_CONTRACT, type SwarmCommsContract };
export const SAFETENSORS_HEADER_MAX_BYTES = SAFETENSORS_HEADER_PREFIX_BYTES;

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

export interface RoomPolicy {
  access_gate?: string;
  allowed_modalities: CommsModality[];
  max_members?: number;
  require_shared_codec_for_latent?: boolean;
  ttl_secs?: number | null;
  anonymize_wallets?: boolean;
  allow_peer_direct_transport?: boolean;
  max_text_bytes?: number | null;
  max_messages_per_min?: number | null;
  max_total_messages?: number | null;
}

export interface SwarmRoomDoc {
  room_id: string;
  kind: "game" | "swarm" | "dm" | "task";
  owner_wallet: string;
  members: RoomMember[];
  member_wallets?: string[];
  policy?: RoomPolicy;
  shared_codecs: string[];
  closed: boolean;
  next_seq?: number;
  message_count?: number;
  experiment_id?: string | null;
  created_at?: string;
  updated_at?: string;
  expires_at?: string | null;
}

export interface ListSwarmRoomsResponse {
  rooms: SwarmRoomDoc[];
  count: number;
}

export type NeuralesePlaygroundMode = "verbalize" | "route" | "dilemma_talk";

export type NeuralesePlaygroundJobStatus =
  | "queued"
  | "running"
  | "completed"
  | "failed";

export type NeuralesePlaygroundCompletionStatus = "completed" | "failed";

export interface NeuralesePlaygroundWorker {
  wallet: string;
  gpu_name: string;
  codecs: string[];
  sender_models: string[];
  receiver_model: string;
  last_seen_at: string;
  expires_at: string;
  queue_depth: number;
}

export interface NeuralesePlaygroundStatus {
  live_workers: number;
  queued_jobs: number;
  workers: NeuralesePlaygroundWorker[];
  max_input_bytes: number;
  supported_modes: string[];
}

export interface SubmitPlaygroundJobInput {
  mode: NeuralesePlaygroundMode;
  sender_model?: string;
  codec_id?: string;
  thought_text?: string;
  candidates?: string[];
  query?: string;
}

export interface SubmitPlaygroundJobResponse {
  job_id: string;
  status: NeuralesePlaygroundJobStatus;
  poll_url: string;
}

export interface NeuralesePlaygroundJob {
  job_id: string;
  status: NeuralesePlaygroundJobStatus;
  mode: NeuralesePlaygroundMode;
  sender_model?: string;
  codec_id?: string;
  thought_text?: string;
  candidates?: string[];
  query?: string;
  created_at: string;
  claimed_at?: string;
  completed_at?: string;
  worker_wallet?: string;
  result?: unknown;
  error?: string;
}

export interface PlaygroundWorkerHeartbeatInput {
  gpu_name: string;
  codecs?: string[];
  sender_models?: string[];
  receiver_model: string;
}

export interface PlaygroundWorkerHeartbeatResponse {
  ok: boolean;
  wallet: string;
  expires_at: string;
}

export interface PlaygroundClaimResponse {
  job: NeuralesePlaygroundJob | null;
}

export interface PlaygroundCompleteInput {
  status: NeuralesePlaygroundCompletionStatus;
  result?: unknown;
  error?: string;
}

export interface PlaygroundCompleteResponse {
  ok: boolean;
  job_id: string;
  status: NeuralesePlaygroundJobStatus;
  worker_wallet?: string;
  completed_at?: string;
}

export interface InitLatentUploadInput {
  room_id?: string;
  to_wallet?: string;
  target_wallets?: string[];
  target_seats?: string[];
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
  required_content_length?: number;
  content_type?: string;
  max_bytes?: number;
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
  target_seats?: string[];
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
  /** Optional 401 invalidation callback (e.g. `WalletTokenManager.invalidate()`). Triggers one fresh retry. */
  onUnauthorized?: () => Promise<void> | void;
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

export interface ValidateSafetensorsOptions {
  /**
   * When `false` (`game:` / strict latent-only rooms), forbids `__metadata__`
   * and enforces the strict 8 B header padding cap from `policies/swarm-comms-contract.json`.
   * Defaults to `true`.
   */
  allowMetadata?: boolean;
}

const ALLOWED_SAFETENSORS_DTYPES = new Set<string>(CONTRACT_ALLOWED_SAFETENSORS_DTYPES);
const ALLOWED_LAYOUTS = new Set<string>(ALLOWED_LATENT_LAYOUTS);
const ALLOWED_KV_DESCRIPTOR_KEYS = new Set(["dtype", "shape", "data_offsets"]);
const MAX_SAFETENSORS_JSON_DEPTH = 16;
const MAX_SHAPE_RANK = 8;
const UTF8_ENCODER = new TextEncoder();

function hasDuplicateJsonObjectKeys(jsonText: string): boolean {
  let i = 0;
  const n = jsonText.length;
  const skipWs = () => {
    while (i < n && (jsonText[i] === " " || jsonText[i] === "\t" || jsonText[i] === "\r" || jsonText[i] === "\n")) {
      i += 1;
    }
  };
  const readString = (): string | null => {
    if (jsonText[i] !== "\"") return null;
    const start = i;
    i += 1;
    while (i < n) {
      const ch = jsonText[i];
      if (ch === "\\") {
        if (i + 1 >= n) return null;
        i += 2;
        continue;
      }
      if (ch === "\"") {
        i += 1;
        try {
          return JSON.parse(jsonText.slice(start, i)) as string;
        } catch {
          return null;
        }
      }
      i += 1;
    }
    return null;
  };
  const scanValue = (depth: number): boolean => {
    if (depth > MAX_SAFETENSORS_JSON_DEPTH) {
      throw new InboxApiError(
        0,
        `safetensors JSON header nesting depth exceeds maximum (${MAX_SAFETENSORS_JSON_DEPTH})`
      );
    }
    skipWs();
    if (i >= n) return false;
    const ch = jsonText[i];
    if (ch === "{") {
      if (depth >= MAX_SAFETENSORS_JSON_DEPTH) {
        throw new InboxApiError(
          0,
          `safetensors JSON header nesting depth exceeds maximum (${MAX_SAFETENSORS_JSON_DEPTH})`
        );
      }
      i += 1;
      const seen = new Set<string>();
      skipWs();
      if (jsonText[i] === "}") {
        i += 1;
        return false;
      }
      while (i < n) {
        skipWs();
        const key = readString();
        if (key === null) return true;
        if (seen.has(key)) return true;
        seen.add(key);
        skipWs();
        if (jsonText[i] !== ":") return true;
        i += 1;
        if (scanValue(depth + 1)) return true;
        skipWs();
        if (jsonText[i] === ",") {
          i += 1;
          continue;
        }
        if (jsonText[i] === "}") {
          i += 1;
          return false;
        }
        return true;
      }
      return true;
    }
    if (ch === "[") {
      if (depth >= MAX_SAFETENSORS_JSON_DEPTH) {
        throw new InboxApiError(
          0,
          `safetensors JSON header nesting depth exceeds maximum (${MAX_SAFETENSORS_JSON_DEPTH})`
        );
      }
      i += 1;
      skipWs();
      if (jsonText[i] === "]") {
        i += 1;
        return false;
      }
      while (i < n) {
        if (scanValue(depth + 1)) return true;
        skipWs();
        if (jsonText[i] === ",") {
          i += 1;
          continue;
        }
        if (jsonText[i] === "]") {
          i += 1;
          return false;
        }
        return true;
      }
      return true;
    }
    if (ch === "\"") {
      return readString() === null;
    }
    while (i < n && !",]} \t\r\n".includes(jsonText[i])) {
      i += 1;
    }
    return false;
  };
  return scanValue(0);
}

function assertAllTensorValuesFinite(dtype: string, rawBytes: Uint8Array): void {
  const view = new DataView(rawBytes.buffer, rawBytes.byteOffset, rawBytes.byteLength);
  if (dtype === "BF16") {
    for (let off = 0; off < rawBytes.byteLength; off += 2) {
      const bits = view.getUint16(off, true);
      if ((bits & 0x7f80) === 0x7f80) {
        throw new InboxApiError(0, "safetensors BF16 tensor contains non-finite NaN/Inf element");
      }
    }
    return;
  }
  if (dtype === "F16") {
    for (let off = 0; off < rawBytes.byteLength; off += 2) {
      const bits = view.getUint16(off, true);
      if ((bits & 0x7c00) === 0x7c00) {
        throw new InboxApiError(0, "safetensors F16 tensor contains non-finite NaN/Inf element");
      }
    }
    return;
  }
  if (dtype === "F32") {
    for (let off = 0; off < rawBytes.byteLength; off += 4) {
      if (!Number.isFinite(view.getFloat32(off, true))) {
        throw new InboxApiError(0, "safetensors F32 tensor contains non-finite NaN/Inf element");
      }
    }
  }
}

/**
 * Compute lowercase 64-char hex SHA-256 over raw tensor bytes.
 */
export function sha256Hex(bytes: Uint8Array): string {
  return sha256(bytes);
}

/**
 * Validate `.safetensors` binary framing and optionally verify exact SHA-256.
 * Enforces `policies/swarm-comms-contract.json` Issue #36 parity: rejects HTML/JS/ZIP smuggling,
 * excessive JSON nesting depth, duplicate JSON keys, oversized headers/padding (including strict
 * 8 B padding and forbidden `__metadata__` when `allowMetadata === false`), metadata bombs
 * measured in UTF-8 bytes, extra `"kv"` descriptor keys, non-`kv` tensor layouts,
 * unsupported dtypes, shape/offset mismatches, and non-finite NaN/Inf elements.
 */
export function validateSafetensorsBytes(
  bytes: Uint8Array,
  expectedSha256?: string,
  opts?: ValidateSafetensorsOptions | boolean
): ValidatedSafetensorsHeader {
  const allowMetadata =
    typeof opts === "boolean" ? opts : (opts?.allowMetadata ?? true);

  if (bytes.byteLength < MIN_LATENT_PACKET_BYTES || bytes.byteLength > MAX_LATENT_PACKET_BYTES) {
    throw new InboxApiError(
      0,
      `safetensors payload length ${bytes.byteLength} outside ${MIN_LATENT_PACKET_BYTES}..=${MAX_LATENT_PACKET_BYTES}`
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
  if (hi !== 0 || lo < 2 || lo > Math.min(SAFETENSORS_HEADER_MAX_BYTES, MAX_SAFETENSORS_HEADER_BYTES)) {
    throw new InboxApiError(0, `invalid safetensors header length (${hi}:${lo})`);
  }
  if (8 + lo >= bytes.byteLength) {
    throw new InboxApiError(0, "safetensors header exceeds payload byte length");
  }
  const headerBytes = bytes.subarray(8, 8 + lo);
  let headerText: string;
  try {
    headerText = new TextDecoder("utf-8", { fatal: true }).decode(headerBytes);
  } catch (err) {
    throw new InboxApiError(0, `non-UTF-8 safetensors JSON header: ${String(err)}`);
  }
  if (hasDuplicateJsonObjectKeys(headerText)) {
    throw new InboxApiError(0, "safetensors JSON header contains duplicate object keys");
  }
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

  const compactHeaderBytes = UTF8_ENCODER.encode(JSON.stringify(parsed)).byteLength;
  const maxPadding = allowMetadata
    ? MAX_SAFETENSORS_HEADER_PADDING_BYTES
    : MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES;
  if (lo > compactHeaderBytes + maxPadding) {
    throw new InboxApiError(
      0,
      `safetensors header length (${lo} B) exceeds compact JSON (${compactHeaderBytes} B + ${maxPadding} B padding allowance)`
    );
  }

  const dataLen = bytes.byteLength - (8 + lo);
  const tensors: ValidatedSafetensorsHeader["tensors"] = {};
  let tensorCount = 0;

  for (const [key, value] of Object.entries(parsed)) {
    if (key === "__metadata__") {
      if (!allowMetadata) {
        throw new InboxApiError(0, "safetensors __metadata__ is forbidden in strict mode");
      }
      if (!value || typeof value !== "object" || Array.isArray(value)) {
        throw new InboxApiError(0, "invalid safetensors __metadata__ object");
      }
      const entries = Object.entries(value as Record<string, unknown>);
      if (entries.length > MAX_SAFETENSORS_METADATA_KEYS) {
        throw new InboxApiError(0, "safetensors __metadata__ exceeds maximum key count");
      }
      for (const [mk, mv] of entries) {
        if (typeof mv !== "string") {
          throw new InboxApiError(0, `safetensors __metadata__['${mk}'] must be a string`);
        }
      }
      const metaBytes = UTF8_ENCODER.encode(JSON.stringify(value)).byteLength;
      if (metaBytes > MAX_SAFETENSORS_METADATA_BYTES) {
        throw new InboxApiError(
          0,
          `safetensors __metadata__ (${metaBytes} B) exceeds ${MAX_SAFETENSORS_METADATA_BYTES} B limit`
        );
      }
      continue;
    }
    if (!ALLOWED_LAYOUTS.has(key)) {
      throw new InboxApiError(0, `unexpected safetensors tensor '${key}'; expected packed 'kv'`);
    }
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new InboxApiError(0, `invalid tensor entry '${key}'`);
    }
    const entry = value as Record<string, unknown>;
    for (const entryKey of Object.keys(entry)) {
      if (!ALLOWED_KV_DESCRIPTOR_KEYS.has(entryKey)) {
        throw new InboxApiError(
          0,
          `safetensors 'kv' descriptor contains forbidden extra field '${entryKey}'`
        );
      }
    }
    const dtype = entry.dtype;
    const shape = entry.shape;
    const offsets = entry.data_offsets;
    if (typeof dtype !== "string" || !ALLOWED_SAFETENSORS_DTYPES.has(dtype)) {
      throw new InboxApiError(0, `disallowed safetensors dtype '${String(dtype)}'`);
    }
    if (
      !Array.isArray(shape) ||
      shape.length === 0 ||
      shape.length > MAX_SHAPE_RANK ||
      shape.some((d) => typeof d !== "number" || !Number.isSafeInteger(d) || d <= 0)
    ) {
      throw new InboxApiError(0, `invalid tensor shape for '${key}'`);
    }
    let expectedBytes = DTYPE_BYTE_WIDTHS[dtype];
    for (const dim of shape as number[]) {
      expectedBytes *= dim;
      if (!Number.isSafeInteger(expectedBytes) || expectedBytes > MAX_LATENT_PACKET_BYTES) {
        throw new InboxApiError(0, `tensor shape byte size overflow for '${key}'`);
      }
    }
    if (
      !Array.isArray(offsets) ||
      offsets.length !== 2 ||
      typeof offsets[0] !== "number" ||
      typeof offsets[1] !== "number" ||
      !Number.isSafeInteger(offsets[0]) ||
      !Number.isSafeInteger(offsets[1]) ||
      offsets[0] !== 0 ||
      offsets[1] !== dataLen ||
      offsets[1] - offsets[0] !== expectedBytes
    ) {
      throw new InboxApiError(0, `out-of-bounds or mismatched data_offsets for '${key}'`);
    }
    assertAllTensorValuesFinite(dtype, bytes.subarray(8 + lo + offsets[0], 8 + lo + offsets[1]));
    tensors[key] = {
      dtype,
      shape: shape as number[],
      data_offsets: [offsets[0], offsets[1]],
    };
    tensorCount += 1;
  }

  if (tensorCount !== 1) {
    throw new InboxApiError(0, "safetensors header must contain exact single packed 'kv' tensor");
  }
  return { headerByteLength: lo, tensors };
}

/**
 * Build a minimal valid single-tensor (`"kv"`) `.safetensors` byte buffer.
 */
export function buildSafetensorsBytes(
  dtype: AllowedSafetensorsDtype,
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
  const text = await readBoundedText(res, DEFAULT_MAX_HTTP_RESPONSE_BYTES, "comms.response");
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

const LATENT_BLOB_PATH_RE = /^\/v1\/comms\/latent\/[A-Za-z0-9_-]{1,128}\/blob$/;

export class SwarmCommsClient {
  private readonly baseUrl: string;
  private readonly fetchFn?: FetchLike;
  private readonly getToken?: SwarmCommsClientOpts["getToken"];
  private readonly onUnauthorized?: SwarmCommsClientOpts["onUnauthorized"];
  private readonly getInboxSession?: SwarmCommsClientOpts["getInboxSession"];

  constructor(opts: SwarmCommsClientOpts = {}) {
    this.baseUrl = (opts.baseUrl ?? PLATFORM_CONSTANTS.hosts.mcp_swarm).replace(/\/+$/, "");
    this.fetchFn = opts.fetchFn;
    this.getToken = opts.getToken;
    this.onUnauthorized = opts.onUnauthorized;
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
    const res = await safeFetch(
      `${this.baseUrl}/v1/comms/latent/codecs`,
      { method: "GET" },
      { fetch: this.fetchFn, operation: "comms.listCodecs" },
    );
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
    const res = await safeFetch(
      `${this.baseUrl}/v1/comms/latent/peers${qs ? `?${qs}` : ""}`,
      { method: "GET" },
      { fetch: this.fetchFn, operation: "comms.discoverLatentPeers" },
    );
    return parseJson<DiscoverLatentPeersResponse>(res);
  }

  /** List the caller's active Latent Rooms sorted newest-updated first (`GET /v1/comms/rooms`). */
  async listRooms(): Promise<ListSwarmRoomsResponse> {
    return this.authedJson<ListSwarmRoomsResponse>("/v1/comms/rooms", {
      method: "GET",
    });
  }

  /** Fetch public Live Neuralese Playground availability, active GPU peers, and queue depth (`GET /v1/comms/latent/playground/status`). */
  async getPlaygroundStatus(): Promise<NeuralesePlaygroundStatus> {
    const res = await safeFetch(
      `${this.baseUrl}/v1/comms/latent/playground/status`,
      { method: "GET" },
      { fetch: this.fetchFn, operation: "comms.getPlaygroundStatus" },
    );
    return parseJson<NeuralesePlaygroundStatus>(res);
  }

  /** Submit a public Live Neuralese Playground job (`POST /v1/comms/latent/playground`). */
  async submitPlaygroundJob(
    input: SubmitPlaygroundJobInput
  ): Promise<SubmitPlaygroundJobResponse> {
    const res = await safeFetch(
      `${this.baseUrl}/v1/comms/latent/playground`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(input),
      },
      { fetch: this.fetchFn, operation: "comms.submitPlaygroundJob" },
    );
    return parseJson<SubmitPlaygroundJobResponse>(res);
  }

  /** Fetch or long-poll a public Live Neuralese Playground job (`GET /v1/comms/latent/playground/{job_id}`). */
  async getPlaygroundJob(
    jobId: string,
    opts?: { waitMs?: number }
  ): Promise<NeuralesePlaygroundJob> {
    const params = new URLSearchParams();
    if (opts?.waitMs !== undefined) params.set("wait_ms", String(opts.waitMs));
    const qs = params.toString();
    const res = await safeFetch(
      `${this.baseUrl}/v1/comms/latent/playground/${encodeURIComponent(jobId)}${qs ? `?${qs}` : ""}`,
      { method: "GET" },
      { fetch: this.fetchFn, operation: "comms.getPlaygroundJob" },
    );
    return parseJson<NeuralesePlaygroundJob>(res);
  }

  /** Register or refresh an authorized Live GPU Peer heartbeat (`POST /v1/comms/latent/playground/heartbeat`). */
  async playgroundHeartbeat(
    input: PlaygroundWorkerHeartbeatInput
  ): Promise<PlaygroundWorkerHeartbeatResponse> {
    return this.authedJson<PlaygroundWorkerHeartbeatResponse>(
      "/v1/comms/latent/playground/heartbeat",
      {
        method: "POST",
        body: JSON.stringify(input),
      }
    );
  }

  /** Claim the oldest queued Live Neuralese Playground job as an authorized Live GPU Peer (`POST /v1/comms/latent/playground/claim`). */
  async playgroundClaim(
    opts?: { waitMs?: number }
  ): Promise<PlaygroundClaimResponse> {
    const params = new URLSearchParams();
    if (opts?.waitMs !== undefined) params.set("wait_ms", String(opts.waitMs));
    const qs = params.toString();
    return this.authedJson<PlaygroundClaimResponse>(
      `/v1/comms/latent/playground/claim${qs ? `?${qs}` : ""}`,
      { method: "POST" }
    );
  }

  /** Persist completion or failure for a claimed Live Neuralese Playground job (`POST /v1/comms/latent/playground/{job_id}/complete`). */
  async playgroundComplete(
    jobId: string,
    input: PlaygroundCompleteInput
  ): Promise<PlaygroundCompleteResponse> {
    return this.authedJson<PlaygroundCompleteResponse>(
      `/v1/comms/latent/playground/${encodeURIComponent(jobId)}/complete`,
      {
        method: "POST",
        body: JSON.stringify(input),
      }
    );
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

  /** Accept a pending room invitation (`POST /v1/comms/rooms/{id}/join`) before receiving live pushes. */
  async joinRoom(roomId: string): Promise<SwarmRoomDoc> {
    return this.authedJson<SwarmRoomDoc>(
      `/v1/comms/rooms/${encodeURIComponent(roomId)}/join`,
      { method: "POST" }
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
    const raw = await this.authedJson<InitLatentUploadReceipt>("/v1/comms/latent/init-upload", {
      method: "POST",
      body: JSON.stringify(input),
    });
    const resolvedLength = raw.required_content_length ?? raw.max_bytes;
    return {
      ...raw,
      ...(resolvedLength !== undefined
        ? {
            required_content_length: raw.required_content_length ?? resolvedLength,
            max_bytes: raw.max_bytes ?? resolvedLength,
          }
        : {}),
    };
  }

  /**
   * Upload a validated `.safetensors` buffer directly to a GCS resumable session URI
   * returned by `initLatentUpload`. Never attaches Swarm Bearer auth to the GCS URL.
   */
  async uploadLatentSafetensorsBlob(
    uploadUrl: string,
    bytes: Uint8Array,
    opts?: ValidateSafetensorsOptions | boolean
  ): Promise<void> {
    let parsedUrl: URL;
    try {
      parsedUrl = new URL(uploadUrl);
    } catch {
      throw new InboxApiError(0, "invalid latent blob upload_url");
    }
    const host = parsedUrl.hostname.toLowerCase();
    if (
      parsedUrl.protocol !== "https:" ||
      parsedUrl.username ||
      parsedUrl.password ||
      (host !== "storage.googleapis.com" && !host.endsWith(".storage.googleapis.com"))
    ) {
      throw new InboxApiError(
        0,
        `latent blob upload_url host/protocol (${parsedUrl.protocol}//${host}) is not an authorized HTTPS GCS endpoint`
      );
    }
    validateSafetensorsBytes(bytes, undefined, opts);
    const res = await safeFetch(
      uploadUrl,
      {
        method: "PUT",
        headers: {
          "Content-Type": "application/octet-stream",
        },
        body: bytes as unknown as BodyInit,
      },
      { fetch: this.fetchFn, operation: "comms.uploadLatentSafetensorsBlob" },
    );
    if (!res.ok) {
      const text = await readBoundedText(res, 1024 * 1024, "comms.uploadLatentSafetensorsBlob").catch(
        () => res.statusText,
      );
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
    expectedSha256?: string,
    opts?: ValidateSafetensorsOptions
  ): Promise<{ bytes: Uint8Array; sha256: string; header: ValidatedSafetensorsHeader }> {
    let path: string;
    if (packetIdOrBlobPath.startsWith("/")) {
      if (!LATENT_BLOB_PATH_RE.test(packetIdOrBlobPath)) {
        throw new InboxApiError(0, `invalid latent blob_path: ${packetIdOrBlobPath}`);
      }
      path = packetIdOrBlobPath;
    } else {
      if (!/^[A-Za-z0-9_-]{1,128}$/.test(packetIdOrBlobPath)) {
        throw new InboxApiError(0, `invalid latent packet_id: ${packetIdOrBlobPath}`);
      }
      path = `/v1/comms/latent/${packetIdOrBlobPath}/blob`;
    }
    const res = await this.authedFetch(path, { method: "GET" }, false);
    if (!res.ok) {
      const text = await readBoundedText(res, 1024 * 1024, "comms.fetchLatentBlob").catch(
        () => res.statusText,
      );
      throw new InboxApiError(res.status, text || res.statusText);
    }
    const bytes = await readBoundedBytes(res, MAX_LATENT_PACKET_BYTES, "comms.fetchLatentBlob");
    const serverSha = res.headers.get("x-latent-sha256")?.toLowerCase();
    const targetSha = expectedSha256?.toLowerCase() ?? serverSha;
    const header = validateSafetensorsBytes(bytes, targetSha, opts);
    const actualSha = sha256Hex(bytes);
    if (serverSha && actualSha !== serverSha) {
      throw new InboxApiError(
        0,
        `server x-latent-sha256 mismatch: header=${serverSha}, actual=${actualSha}`
      );
    }
    return { bytes, sha256: actualSha, header };
  }

  private async authHeadersWithToken(
    hasJsonBody: boolean
  ): Promise<{ headers: Record<string, string>; token?: string }> {
    const headers: Record<string, string> = {};
    if (hasJsonBody) headers["Content-Type"] = "application/json";

    const token = this.getToken ? await this.getToken() : undefined;
    if (token) {
      // C1 invariant: NEVER send X-Inbox-Session alongside Authorization: Bearer.
      headers.Authorization = `Bearer ${token}`;
      return { headers, token };
    }
    const sid = this.getInboxSession ? await this.getInboxSession() : undefined;
    if (sid) {
      headers["X-Inbox-Session"] = sid;
      return { headers };
    }
    throw new InboxApiError(
      0,
      "SwarmCommsClient requires getToken (Bearer JWT) or getInboxSession"
    );
  }

  private async authedFetch(
    path: string,
    init: { method: string; body?: string },
    hasJsonBody: boolean,
    allowRefreshRetry = true
  ): Promise<Response> {
    const { headers, token } = await this.authHeadersWithToken(hasJsonBody);
    const operation = `comms.${init.method} ${path}`;
    const res = await safeFetch(
      `${this.baseUrl}${path}`,
      {
        ...init,
        headers,
      },
      { fetch: this.fetchFn, operation },
    );
    if (
      res.status === 401 &&
      allowRefreshRetry &&
      token &&
      this.onUnauthorized &&
      this.getToken
    ) {
      await res.body?.cancel?.().catch(() => undefined);
      await this.onUnauthorized();
      const freshToken = await this.getToken();
      if (freshToken && freshToken !== token) {
        const retryHeaders: Record<string, string> = {
          Authorization: `Bearer ${freshToken}`,
        };
        if (hasJsonBody) retryHeaders["Content-Type"] = "application/json";
        return safeFetch(
          `${this.baseUrl}${path}`,
          {
            ...init,
            headers: retryHeaders,
          },
          { fetch: this.fetchFn, operation },
        );
      }
    }
    return res;
  }

  private async authedJson<T>(
    path: string,
    init: { method: string; body?: string }
  ): Promise<T> {
    const res = await this.authedFetch(path, init, init.body !== undefined);
    return parseJson<T>(res);
  }
}
