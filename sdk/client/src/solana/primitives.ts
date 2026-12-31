/**
 * Zero-`@solana/web3.js` browser-clean Solana primitives, Legacy/v0 wire transaction
 * parser/serializer/signer, PDA derivation, SPL Token TransferChecked builder, and
 * lightweight `fetch`-based JSON-RPC client.
 *
 * Uses strictly audited `@noble/curves` + `@noble/hashes` + `bs58` + `buffer` so
 * `@swarm-tips/client` root, `./shillbot`, `./vow`, `./coordination-game`, x402
 * signing, and all CLI binaries work with ZERO optional peer dependencies installed
 * while remaining 100% duck-type interoperable with `@solana/web3.js`.
 */
import { ed25519 } from "@noble/curves/ed25519.js";
import bs58 from "bs58";
import { Buffer } from "buffer";
import { sha256 } from "js-sha256";
import { SwarmClientError, TransactionMismatchError } from "../errors.js";
import {
  DEFAULT_MAX_ERROR_RESPONSE_BYTES,
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  type FetchLike,
  readBoundedText,
  safeFetch,
} from "../http.js";
import type { TransactionInspection, TransactionVersion } from "../shillbot/types.js";

const PDA_MARKER = new TextEncoder().encode("ProgramDerivedAddress");
const ZERO_PUBKEY_BYTES = new Uint8Array(32);

export const DEFAULT_SOLANA_PUBKEY_STR = "11111111111111111111111111111111" as const;
export const SYSTEM_PROGRAM_ID_STR = "11111111111111111111111111111111" as const;
export const COMPUTE_BUDGET_PROGRAM_ID_STR =
  "ComputeBudget111111111111111111111111111111" as const;
export const SECP256K1_PROGRAM_ID_STR =
  "KeccakSecp256k11111111111111111111111111111" as const;
export const SYSVAR_INSTRUCTIONS_PUBKEY_STR =
  "Sysvar1nstructions1111111111111111111111111" as const;
export const SPL_TOKEN_PROGRAM_ID_STR =
  "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA" as const;
export const SPL_TOKEN_2022_PROGRAM_ID_STR =
  "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb" as const;
export const ASSOCIATED_TOKEN_PROGRAM_ID_STR =
  "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL" as const;
export const SPL_MEMO_PROGRAM_ID_STR =
  "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr" as const;

export interface SolanaAccountMeta {
  pubkey: SolanaPublicKey;
  isSigner: boolean;
  isWritable: boolean;
}

export interface SolanaInstruction {
  programId: SolanaPublicKey;
  keys: SolanaAccountMeta[];
  data: Buffer;
}

export interface SolanaInstructionInput {
  programId: SolanaPublicKeyInput;
  keys: ReadonlyArray<{
    pubkey: SolanaPublicKeyInput;
    isSigner: boolean;
    isWritable: boolean;
  }>;
  data: Uint8Array | Buffer;
}

export interface SolanaBlockhashWithExpiry {
  blockhash: string;
  lastValidBlockHeight: number;
}

export type SolanaPublicKeyInput =
  | string
  | Uint8Array
  | Buffer
  | number[]
  | SolanaPublicKey
  | { toBytes(): Uint8Array }
  | { toBuffer(): Uint8Array }
  | { toBase58(): string };

interface BnCompatShape {
  readonly negative: 0;
  readonly words: number[];
  readonly length: number;
  readonly red: null;
  toArray(endian?: string, len?: number): number[];
  toArrayLike<T>(
    Ctor: { from?: (arr: Uint8Array) => T },
    endian?: string,
    len?: number,
  ): T | Uint8Array;
  eq(other: { negative?: number; words?: number[]; length?: number } | null | undefined): boolean;
}

class BnCompat implements BnCompatShape {
  readonly negative = 0 as const;
  readonly words: number[];
  readonly length: number;
  readonly red = null;
  private readonly rawBytes: Uint8Array;

  constructor(bytes32: Uint8Array) {
    this.rawBytes = new Uint8Array(bytes32);
    let v = 0n;
    for (let i = 0; i < 32; i++) {
      v = (v << 8n) | BigInt(bytes32[i]);
    }
    const words: number[] = [];
    if (v === 0n) {
      words.push(0);
    } else {
      while (v > 0n) {
        words.push(Number(v & 0x3ff_ffffn));
        v >>= 26n;
      }
    }
    this.words = words;
    this.length = words.length;
  }

  toArray(_endian?: string, len?: number): number[] {
    const out = Array.from(this.rawBytes);
    if (len && out.length < len) {
      return [...new Array<number>(len - out.length).fill(0), ...out];
    }
    return out;
  }

  toArrayLike<T>(
    Ctor: { from?: (arr: Uint8Array) => T },
    _endian?: string,
    len?: number,
  ): T | Uint8Array {
    const arr =
      len && this.rawBytes.length < len
        ? Uint8Array.from([
            ...new Array<number>(len - this.rawBytes.length).fill(0),
            ...this.rawBytes,
          ])
        : new Uint8Array(this.rawBytes);
    return typeof Ctor?.from === "function" ? Ctor.from(arr) : arr;
  }

  eq(other: { negative: number; words: number[]; length: number }): boolean {
    if (!other || !Array.isArray(other.words)) return false;
    if (other.negative !== 0 || other.length !== this.words.length) return false;
    for (let i = 0; i < this.words.length; i++) {
      if (other.words[i] !== this.words[i]) return false;
    }
    return true;
  }
}

function bytes32ToBnCompat(bytes32: Uint8Array): BnCompatShape {
  return new BnCompat(bytes32);
}

function decodePubkeyBytes(input: SolanaPublicKeyInput): Uint8Array {
  if (typeof input === "string") {
    const trimmed = input.trim();
    if (!trimmed) {
      throw new Error("Invalid public key input: empty string");
    }
    const decoded = bs58.decode(trimmed);
    if (decoded.length !== 32) {
      throw new Error(`Invalid public key input: expected 32 bytes, got ${decoded.length}`);
    }
    return new Uint8Array(decoded);
  }
  if (input instanceof Uint8Array) {
    if (input.length !== 32) {
      throw new Error(`Invalid public key input: expected 32 bytes, got ${input.length}`);
    }
    return new Uint8Array(input);
  }
  if (Array.isArray(input)) {
    if (input.length !== 32) {
      throw new Error(`Invalid public key input: expected 32 bytes, got ${input.length}`);
    }
    return Uint8Array.from(input);
  }
  if (input && typeof input === "object") {
    if ("toBytes" in input && typeof input.toBytes === "function") {
      const bytes = input.toBytes();
      if (bytes.length !== 32) {
        throw new Error(`Invalid public key input: expected 32 bytes, got ${bytes.length}`);
      }
      return new Uint8Array(bytes);
    }
    if ("toBase58" in input && typeof input.toBase58 === "function") {
      return decodePubkeyBytes(input.toBase58());
    }
  }
  throw new Error("Invalid public key input");
}

export function isOnEd25519Curve(bytes32: Uint8Array): boolean {
  if (bytes32.length !== 32) return false;
  try {
    ed25519.Point.fromBytes(bytes32);
    return true;
  } catch {
    return false;
  }
}

/**
 * Drop-in `@solana/web3.js`-interoperable `PublicKey` implementation with zero
 * `@solana/web3.js` runtime dependency. Compatible with `PublicKey.equals()`,
 * `new PublicKey(pk)`, `PublicKey.findProgramAddressSync(..., pk)`, and
 * `new TransactionInstruction({ programId: pk, ... })`.
 */
export class SolanaPublicKey {
  readonly _bn: BnCompatShape;
  private readonly bytes: Uint8Array;
  private readonly b58: string;

  static readonly default: SolanaPublicKey = new SolanaPublicKey(ZERO_PUBKEY_BYTES);

  constructor(value: SolanaPublicKeyInput) {
    this.bytes = decodePubkeyBytes(value);
    this.b58 = bs58.encode(this.bytes);
    this._bn = bytes32ToBnCompat(this.bytes);
  }

  get [Symbol.toStringTag](): string {
    return "PublicKey";
  }

  toBase58(): string {
    return this.b58;
  }

  toString(): string {
    return this.b58;
  }

  toJSON(): string {
    return this.b58;
  }

  toBytes(): Uint8Array {
    return new Uint8Array(this.bytes);
  }

  toBuffer(): Buffer {
    return Buffer.from(this.bytes);
  }

  encode(): Buffer {
    return this.toBuffer();
  }

  equals(other: SolanaPublicKeyInput): boolean {
    try {
      const otherBytes = decodePubkeyBytes(other);
      for (let i = 0; i < 32; i++) {
        if (this.bytes[i] !== otherBytes[i]) return false;
      }
      return true;
    } catch {
      return false;
    }
  }

  static isOnCurve(pubkey: SolanaPublicKeyInput): boolean {
    try {
      return isOnEd25519Curve(decodePubkeyBytes(pubkey));
    } catch {
      return false;
    }
  }

  static createProgramAddressSync(
    seeds: readonly (Uint8Array | Buffer)[],
    programId: SolanaPublicKeyInput,
  ): SolanaPublicKey {
    let totalLen = 0;
    for (const seed of seeds) {
      if (seed.length > 32) {
        throw new TypeError("Max seed length exceeded");
      }
      totalLen += seed.length;
    }
    const progBytes = decodePubkeyBytes(programId);
    const buffer = new Uint8Array(totalLen + 32 + PDA_MARKER.length);
    let offset = 0;
    for (const seed of seeds) {
      buffer.set(seed, offset);
      offset += seed.length;
    }
    buffer.set(progBytes, offset);
    offset += 32;
    buffer.set(PDA_MARKER, offset);
    const hash = new Uint8Array(sha256.arrayBuffer(buffer));
    if (isOnEd25519Curve(hash)) {
      throw new Error("Invalid seeds, address must fall off the curve");
    }
    return new SolanaPublicKey(hash);
  }

  static findProgramAddressSync(
    seeds: readonly (Uint8Array | Buffer)[],
    programId: SolanaPublicKeyInput,
  ): [SolanaPublicKey, number] {
    for (let bump = 255; bump >= 0; bump--) {
      try {
        const address = SolanaPublicKey.createProgramAddressSync(
          [...seeds, Uint8Array.of(bump)],
          programId,
        );
        return [address, bump];
      } catch (err) {
        if (err instanceof TypeError) {
          throw err;
        }
      }
    }
    throw new Error("Unable to find a viable program address bump");
  }
}

export function asSolanaPublicKey(input: SolanaPublicKeyInput): SolanaPublicKey {
  return input instanceof SolanaPublicKey ? input : new SolanaPublicKey(input);
}

export function findProgramAddressSync(
  seeds: readonly (Uint8Array | Buffer)[],
  programId: SolanaPublicKeyInput,
): [SolanaPublicKey, number] {
  return SolanaPublicKey.findProgramAddressSync(seeds, programId);
}

export function isValidCanonicalSolanaPubkey(value: string): boolean {
  if (typeof value !== "string" || value.length === 0) return false;
  try {
    const bytes = bs58.decode(value);
    return bytes.length === 32 && bs58.encode(bytes) === value;
  } catch {
    return false;
  }
}

export class SolanaTransactionInstruction implements SolanaInstruction {
  readonly programId: SolanaPublicKey;
  readonly keys: SolanaAccountMeta[];
  readonly data: Buffer;

  constructor(args: SolanaInstructionInput) {
    this.programId = asSolanaPublicKey(args.programId);
    this.keys = args.keys.map((k) => ({
      pubkey: asSolanaPublicKey(k.pubkey),
      isSigner: k.isSigner === true,
      isWritable: k.isWritable === true,
    }));
    this.data = Buffer.from(args.data);
  }

  toJSON(): {
    keys: Array<{ pubkey: string; isSigner: boolean; isWritable: boolean }>;
    programId: string;
    data: number[];
  } {
    return {
      keys: this.keys.map((k) => ({
        pubkey: k.pubkey.toBase58(),
        isSigner: k.isSigner,
        isWritable: k.isWritable,
      })),
      programId: this.programId.toBase58(),
      data: Array.from(this.data),
    };
  }
}

export function createTransactionInstruction(
  args: SolanaInstructionInput,
): SolanaInstruction {
  return new SolanaTransactionInstruction(args);
}

// ---------------------------------------------------------------------------
// Solana Compact-u16 & Binary Legacy/v0 Wire Codec (zero @solana/web3.js)
// ---------------------------------------------------------------------------

function encodeShortVecLen(len: number): number[] {
  if (!Number.isInteger(len) || len < 0 || len > 0xffff) {
    throw new RangeError(`shortvec length out of u16 range: ${len}`);
  }
  const out: number[] = [];
  let rem = len;
  for (;;) {
    let elem = rem & 0x7f;
    rem >>= 7;
    if (rem === 0) {
      out.push(elem);
      break;
    }
    elem |= 0x80;
    out.push(elem);
  }
  return out;
}

function decodeShortVecLen(
  bytes: Uint8Array,
  offset: number,
): { value: number; nextOffset: number } {
  let value = 0;
  let shift = 0;
  let pos = offset;
  for (let i = 0; i < 3; i++) {
    if (pos >= bytes.length) {
      throw new Error("Truncated compact-u16 length in Solana wire transaction");
    }
    const byte = bytes[pos++];
    // Reject non-canonical compact-u16 encodings:
    // - 2-byte form terminating with 0x00 (value < 128 must use 1 byte)
    // - 3-byte form with continuation bit set (4+ bytes), terminating 0x00
    //   (value < 16384 must use 1-2 bytes), or > 0x03 (value > 0xffff)
    if (i === 1 && (byte & 0x80) === 0 && byte === 0) {
      throw new Error("Non-canonical compact-u16 length in Solana wire transaction");
    }
    if (i === 2 && ((byte & 0x80) !== 0 || byte === 0 || byte > 0x03)) {
      throw new Error("Non-canonical or out-of-range compact-u16 length in Solana wire transaction");
    }
    value |= (byte & 0x7f) << shift;
    if ((byte & 0x80) === 0) {
      if (value > 0xffff) {
        throw new Error("compact-u16 length overflow in Solana wire transaction");
      }
      return { value, nextOffset: pos };
    }
    shift += 7;
  }
  throw new Error("Malformed compact-u16 length in Solana wire transaction");
}

export interface SolanaLoadedAddresses {
  readonly writable: readonly string[];
  readonly readonly: readonly string[];
}

export interface ParsedAddressTableLookup {
  readonly accountKey: string;
  readonly writableIndexes: number[];
  readonly readonlyIndexes: number[];
}

export interface SolanaCompiledInnerInstruction {
  readonly programIdIndex: number;
  readonly accounts: readonly number[];
  readonly data: string;
  readonly stackHeight?: number | null;
}

export interface SolanaInnerInstructionsGroup {
  readonly index: number;
  readonly instructions: readonly SolanaCompiledInnerInstruction[];
}

export interface SolanaTransactionMeta {
  readonly err: unknown;
  readonly logMessages: string[] | null;
  readonly loadedAddresses?: SolanaLoadedAddresses;
  readonly innerInstructions?: readonly SolanaInnerInstructionsGroup[] | null;
  readonly fee?: number;
  readonly preBalances?: number[];
  readonly postBalances?: number[];
}

export interface SolanaTransactionResponse {
  readonly slot: number;
  readonly blockTime: number | null;
  readonly version?: "legacy" | number;
  readonly transaction: [string, "base64"];
  readonly meta: SolanaTransactionMeta | null;
}

export interface SolanaSignatureInfo {
  readonly signature: string;
  readonly slot: number;
  readonly err: unknown;
  readonly memo: string | null;
  readonly blockTime: number | null;
  readonly confirmationStatus?: "processed" | "confirmed" | "finalized" | null;
}

export interface ParsedWireSolanaTx {
  readonly version: TransactionVersion;
  readonly signatures: Uint8Array[];
  readonly messageBytes: Uint8Array;
  readonly header: {
    readonly numRequiredSignatures: number;
    readonly numReadonlySignedAccounts: number;
    readonly numReadonlyUnsignedAccounts: number;
  };
  readonly accountKeys: Uint8Array[];
  readonly accountKeysBase58: string[];
  /** Static `accountKeysBase58` concatenated with `loadedAddresses.writable` and `loadedAddresses.readonly` when provided. */
  readonly resolvedAccountKeys: string[];
  readonly recentBlockhash: string;
  readonly instructions: Array<{
    readonly programIdIndex: number;
    readonly program_id: string;
    readonly accountKeyIndexes: number[];
    readonly accounts: string[];
    readonly data: Uint8Array;
    readonly data_base64: string;
  }>;
  readonly addressTableLookups: ParsedAddressTableLookup[];
  readonly addressTableLookupCount: number;
}

export function decodeWireSolanaTransaction(
  rawBytes: Uint8Array,
  opts?: { loadedAddresses?: SolanaLoadedAddresses; allowUnresolvedLookups?: boolean },
): ParsedWireSolanaTx {
  if (rawBytes.length < 4) {
    throw new Error("Malformed Solana transaction: payload too short");
  }
  let pos = 0;
  const sigCount = decodeShortVecLen(rawBytes, pos);
  pos = sigCount.nextOffset;
  const sigBytesTotal = sigCount.value * 64;
  if (pos + sigBytesTotal > rawBytes.length) {
    throw new Error("Truncated signatures in Solana wire transaction");
  }
  const signatures: Uint8Array[] = [];
  for (let i = 0; i < sigCount.value; i++) {
    signatures.push(new Uint8Array(rawBytes.subarray(pos, pos + 64)));
    pos += 64;
  }

  const messageStart = pos;
  if (pos >= rawBytes.length) {
    throw new Error("Missing message bytes in Solana wire transaction");
  }

  let version: TransactionVersion = "legacy";
  const prefix = rawBytes[pos];
  if ((prefix & 0x80) !== 0) {
    const versionNum = prefix & 0x7f;
    if (versionNum !== 0) {
      throw new Error(`Unsupported Solana transaction version: ${versionNum}`);
    }
    version = "v0";
    pos += 1;
  }

  if (pos + 3 > rawBytes.length) {
    throw new Error("Truncated message header in Solana wire transaction");
  }
  const numRequiredSignatures = rawBytes[pos++];
  const numReadonlySignedAccounts = rawBytes[pos++];
  const numReadonlyUnsignedAccounts = rawBytes[pos++];

  const keyCount = decodeShortVecLen(rawBytes, pos);
  pos = keyCount.nextOffset;
  if (pos + keyCount.value * 32 > rawBytes.length) {
    throw new Error("Truncated account keys in Solana wire transaction");
  }
  const accountKeys: Uint8Array[] = [];
  const accountKeysBase58: string[] = [];
  for (let i = 0; i < keyCount.value; i++) {
    const k = new Uint8Array(rawBytes.subarray(pos, pos + 32));
    accountKeys.push(k);
    accountKeysBase58.push(bs58.encode(k));
    pos += 32;
  }
  if (accountKeys.length === 0) {
    throw new Error("Solana wire transaction contains zero account keys");
  }
  if (numRequiredSignatures < 1 || numRequiredSignatures > accountKeys.length) {
    throw new Error(
      `Invalid numRequiredSignatures (${numRequiredSignatures}) for ${accountKeys.length} static account key(s)`,
    );
  }
  if (signatures.length !== numRequiredSignatures) {
    throw new Error(
      `Signature count (${signatures.length}) does not match numRequiredSignatures (${numRequiredSignatures})`,
    );
  }
  if (numReadonlySignedAccounts >= numRequiredSignatures) {
    throw new Error(
      `numReadonlySignedAccounts (${numReadonlySignedAccounts}) must be less than numRequiredSignatures (${numRequiredSignatures})`,
    );
  }
  if (numReadonlyUnsignedAccounts > accountKeys.length - numRequiredSignatures) {
    throw new Error(
      `numReadonlyUnsignedAccounts (${numReadonlyUnsignedAccounts}) exceeds unsigned static account count (${accountKeys.length - numRequiredSignatures})`,
    );
  }

  if (pos + 32 > rawBytes.length) {
    throw new Error("Truncated recentBlockhash in Solana wire transaction");
  }
  const recentBlockhash = bs58.encode(rawBytes.subarray(pos, pos + 32));
  pos += 32;

  const ixCount = decodeShortVecLen(rawBytes, pos);
  pos = ixCount.nextOffset;
  const rawInstructions: Array<{
    programIdIndex: number;
    accountKeyIndexes: number[];
    data: Uint8Array;
  }> = [];
  for (let i = 0; i < ixCount.value; i++) {
    if (pos >= rawBytes.length) {
      throw new Error("Truncated instruction programIdIndex in Solana wire transaction");
    }
    const programIdIndex = rawBytes[pos++];
    if (programIdIndex >= accountKeysBase58.length) {
      throw new Error("Out-of-bounds instruction programIdIndex in Solana wire transaction");
    }
    const acctLen = decodeShortVecLen(rawBytes, pos);
    pos = acctLen.nextOffset;
    if (pos + acctLen.value > rawBytes.length) {
      throw new Error("Truncated instruction account indexes in Solana wire transaction");
    }
    const accountKeyIndexes: number[] = [];
    for (let j = 0; j < acctLen.value; j++) {
      accountKeyIndexes.push(rawBytes[pos++]);
    }
    const dataLen = decodeShortVecLen(rawBytes, pos);
    pos = dataLen.nextOffset;
    if (pos + dataLen.value > rawBytes.length) {
      throw new Error("Truncated instruction data in Solana wire transaction");
    }
    const data = new Uint8Array(rawBytes.subarray(pos, pos + dataLen.value));
    pos += dataLen.value;
    rawInstructions.push({ programIdIndex, accountKeyIndexes, data });
  }

  const addressTableLookups: ParsedAddressTableLookup[] = [];
  let addressTableLookupCount = 0;
  let totalLookupWritable = 0;
  let totalLookupReadonly = 0;
  if (version === "v0") {
    const altCount = decodeShortVecLen(rawBytes, pos);
    pos = altCount.nextOffset;
    addressTableLookupCount = altCount.value;
    for (let i = 0; i < altCount.value; i++) {
      if (pos + 32 > rawBytes.length) {
        throw new Error("Truncated address table lookup key");
      }
      const accountKey = bs58.encode(rawBytes.subarray(pos, pos + 32));
      pos += 32;
      const writableLen = decodeShortVecLen(rawBytes, pos);
      pos = writableLen.nextOffset;
      if (pos + writableLen.value > rawBytes.length) {
        throw new Error("Truncated address table lookup indexes");
      }
      const writableIndexes = Array.from(rawBytes.subarray(pos, pos + writableLen.value));
      pos += writableLen.value;
      const readonlyLen = decodeShortVecLen(rawBytes, pos);
      pos = readonlyLen.nextOffset;
      if (pos + readonlyLen.value > rawBytes.length) {
        throw new Error("Truncated address table lookup indexes");
      }
      const readonlyIndexes = Array.from(rawBytes.subarray(pos, pos + readonlyLen.value));
      pos += readonlyLen.value;
      totalLookupWritable += writableIndexes.length;
      totalLookupReadonly += readonlyIndexes.length;
      addressTableLookups.push({ accountKey, writableIndexes, readonlyIndexes });
    }
  }

  if (pos !== rawBytes.length) {
    throw new Error(
      `Trailing ${rawBytes.length - pos} unexpected byte(s) in Solana wire transaction`,
    );
  }

  const totalDynamicKeys = totalLookupWritable + totalLookupReadonly;
  let resolvedAccountKeys: string[];
  if (opts?.loadedAddresses !== undefined) {
    const loadedWritable = opts.loadedAddresses.writable ?? [];
    const loadedReadonly = opts.loadedAddresses.readonly ?? [];
    if (
      loadedWritable.length !== totalLookupWritable ||
      loadedReadonly.length !== totalLookupReadonly
    ) {
      throw new Error(
        `Mismatched loadedAddresses count for v0 address table lookups (expected ${totalLookupWritable} writable / ${totalLookupReadonly} readonly, got ${loadedWritable.length} / ${loadedReadonly.length})`,
      );
    }
    for (const key of loadedWritable) {
      if (!isValidCanonicalSolanaPubkey(key)) {
        throw new Error(`Invalid loadedAddresses.writable pubkey: ${key}`);
      }
    }
    for (const key of loadedReadonly) {
      if (!isValidCanonicalSolanaPubkey(key)) {
        throw new Error(`Invalid loadedAddresses.readonly pubkey: ${key}`);
      }
    }
    resolvedAccountKeys = [...accountKeysBase58, ...loadedWritable, ...loadedReadonly];
  } else {
    if (totalDynamicKeys > 0 && opts?.allowUnresolvedLookups !== true) {
      throw new Error(
        `Missing loadedAddresses for v0 address table lookups (expected ${totalLookupWritable} writable / ${totalLookupReadonly} readonly)`,
      );
    }
    resolvedAccountKeys = [...accountKeysBase58];
  }

  const maxValidKeyIndex =
    opts?.loadedAddresses !== undefined
      ? resolvedAccountKeys.length
      : accountKeysBase58.length + totalDynamicKeys;

  const instructions: ParsedWireSolanaTx["instructions"] = rawInstructions.map((ix) => {
    const accounts: string[] = [];
    for (const idx of ix.accountKeyIndexes) {
      if (idx >= maxValidKeyIndex) {
        throw new Error("Out-of-bounds instruction account index in Solana wire transaction");
      }
      accounts.push(idx < resolvedAccountKeys.length ? resolvedAccountKeys[idx] : "");
    }
    return {
      programIdIndex: ix.programIdIndex,
      program_id: accountKeysBase58[ix.programIdIndex],
      accountKeyIndexes: ix.accountKeyIndexes,
      accounts,
      data: ix.data,
      data_base64: Buffer.from(ix.data).toString("base64"),
    };
  });

  const messageBytes = new Uint8Array(rawBytes.subarray(messageStart));
  return {
    version,
    signatures,
    messageBytes,
    header: {
      numRequiredSignatures,
      numReadonlySignedAccounts,
      numReadonlyUnsignedAccounts,
    },
    accountKeys,
    accountKeysBase58,
    resolvedAccountKeys,
    recentBlockhash,
    instructions,
    addressTableLookups,
    addressTableLookupCount,
  };
}

export function inspectSolanaTransaction(
  encoded: string,
  opts?: { forbidAddressTableLookups?: boolean },
): TransactionInspection {
  const raw = Buffer.from(encoded, "base64");
  const parsed = decodeWireSolanaTransaction(raw, { allowUnresolvedLookups: true });
  if ((opts?.forbidAddressTableLookups ?? true) && parsed.addressTableLookupCount > 0) {
    throw new Error(
      "address lookup tables are not allowed in Shillbot lifecycle transactions",
    );
  }
  return {
    version: parsed.version,
    fee_payer: parsed.accountKeysBase58[0],
    signers: parsed.accountKeysBase58.slice(0, parsed.header.numRequiredSignatures),
    instructions: parsed.instructions.map((ix) => ({
      program_id: ix.program_id,
      accounts: ix.accounts,
      data_base64: ix.data_base64,
    })),
  };
}

export function isSolanaFeePayerAlreadySigned(encodedOrBytes: string | Uint8Array): boolean {
  const raw =
    typeof encodedOrBytes === "string"
      ? Buffer.from(encodedOrBytes, "base64")
      : encodedOrBytes;
  const parsed = decodeWireSolanaTransaction(raw);
  return parsed.signatures.length > 0 && parsed.signatures[0].some((b) => b !== 0);
}

interface CompiledAccountMeta {
  pubkey: SolanaPublicKey;
  b58: string;
  isSigner: boolean;
  isWritable: boolean;
}

/**
 * Compile and serialize an unsigned Legacy or v0 Solana transaction in pure TypeScript
 * (exact byte-for-byte parity with `@solana/web3.js` `Transaction` & `TransactionMessage.compileToV0Message`).
 */
export function serializeUnsignedSolanaTransactionBytes(
  payer: SolanaPublicKeyInput,
  recentBlockhash: string,
  instructions: readonly {
    programId: SolanaPublicKeyInput;
    keys: ReadonlyArray<{
      pubkey: SolanaPublicKeyInput;
      isSigner: boolean;
      isWritable: boolean;
    }>;
    data: Uint8Array | Buffer;
  }[],
  version: TransactionVersion = "legacy",
): Uint8Array {
  const payerPk = new SolanaPublicKey(payer);
  const blockhashBytes = bs58.decode(recentBlockhash);
  if (blockhashBytes.length !== 32) {
    throw new Error(`Invalid recentBlockhash: expected 32 bytes, got ${blockhashBytes.length}`);
  }

  const metaMap = new Map<string, CompiledAccountMeta>();
  const addMeta = (pkInput: SolanaPublicKeyInput, isSigner: boolean, isWritable: boolean) => {
    const pk = new SolanaPublicKey(pkInput);
    const b58 = pk.toBase58();
    const existing = metaMap.get(b58);
    if (existing) {
      existing.isSigner = existing.isSigner || isSigner;
      existing.isWritable = existing.isWritable || isWritable;
    } else {
      metaMap.set(b58, { pubkey: pk, b58, isSigner, isWritable });
    }
  };

  // Payer is always index 0, writable signer.
  addMeta(payerPk, true, true);
  for (const ix of instructions) {
    addMeta(ix.programId, false, false);
    for (const key of ix.keys) {
      addMeta(key.pubkey, key.isSigner, key.isWritable);
    }
  }

  const payerEntry = metaMap.get(payerPk.toBase58())!;
  const others = Array.from(metaMap.values()).filter((e) => e.b58 !== payerEntry.b58);

  const writableSigners: CompiledAccountMeta[] = [payerEntry];
  const readonlySigners: CompiledAccountMeta[] = [];
  const writableNonSigners: CompiledAccountMeta[] = [];
  const readonlyNonSigners: CompiledAccountMeta[] = [];

  for (const entry of others) {
    if (entry.isSigner && entry.isWritable) writableSigners.push(entry);
    else if (entry.isSigner && !entry.isWritable) readonlySigners.push(entry);
    else if (!entry.isSigner && entry.isWritable) writableNonSigners.push(entry);
    else readonlyNonSigners.push(entry);
  }

  // Deterministic ordering matching @solana/web3.js Transaction.compileMessage for legacy
  // and insertion order within buckets for v0.
  if (version === "legacy") {
    const sortOptions: Intl.CollatorOptions = {
      localeMatcher: "best fit",
      usage: "sort",
      sensitivity: "variant",
      ignorePunctuation: false,
      numeric: false,
      caseFirst: "lower",
    };
    const cmp = (a: CompiledAccountMeta, b: CompiledAccountMeta) =>
      a.b58.localeCompare(b.b58, "en", sortOptions);
    writableSigners.splice(1, writableSigners.length - 1, ...writableSigners.slice(1).sort(cmp));
    readonlySigners.sort(cmp);
    writableNonSigners.sort(cmp);
    readonlyNonSigners.sort(cmp);
  }

  const orderedKeys = [
    ...writableSigners,
    ...readonlySigners,
    ...writableNonSigners,
    ...readonlyNonSigners,
  ];
  const indexByKey = new Map<string, number>();
  orderedKeys.forEach((entry, idx) => indexByKey.set(entry.b58, idx));

  const numRequiredSignatures = writableSigners.length + readonlySigners.length;
  const numReadonlySignedAccounts = readonlySigners.length;
  const numReadonlyUnsignedAccounts = readonlyNonSigners.length;

  const chunks: number[] = [];
  // Signature slots (all zeros for unsigned tx)
  chunks.push(...encodeShortVecLen(numRequiredSignatures));
  for (let i = 0; i < numRequiredSignatures * 64; i++) chunks.push(0);

  // Message prefix
  if (version === "v0") {
    chunks.push(0x80); // version 0 prefix
  }
  chunks.push(numRequiredSignatures, numReadonlySignedAccounts, numReadonlyUnsignedAccounts);

  // Account keys
  chunks.push(...encodeShortVecLen(orderedKeys.length));
  for (const entry of orderedKeys) {
    const bytes = entry.pubkey.toBytes();
    for (let i = 0; i < 32; i++) chunks.push(bytes[i]);
  }

  // Recent blockhash
  for (let i = 0; i < 32; i++) chunks.push(blockhashBytes[i]);

  // Compiled instructions
  chunks.push(...encodeShortVecLen(instructions.length));
  for (const ix of instructions) {
    const progIdx = indexByKey.get(new SolanaPublicKey(ix.programId).toBase58());
    if (progIdx === undefined) {
      throw new Error("Missing compiled programId index");
    }
    chunks.push(progIdx);
    chunks.push(...encodeShortVecLen(ix.keys.length));
    for (const k of ix.keys) {
      const kIdx = indexByKey.get(new SolanaPublicKey(k.pubkey).toBase58());
      if (kIdx === undefined) {
        throw new Error("Missing compiled account key index");
      }
      chunks.push(kIdx);
    }
    chunks.push(...encodeShortVecLen(ix.data.length));
    for (let i = 0; i < ix.data.length; i++) chunks.push(ix.data[i]);
  }

  // v0 Address Table Lookups (empty)
  if (version === "v0") {
    chunks.push(0);
  }

  return Uint8Array.from(chunks);
}

export function serializeUnsignedSolanaTransaction(
  payerOrOpts:
    | SolanaPublicKeyInput
    | {
        feePayer: SolanaPublicKeyInput;
        recentBlockhash: string;
        instructions: readonly SolanaInstructionInput[];
        version?: TransactionVersion;
      },
  recentBlockhash?: string,
  instructions?: readonly SolanaInstructionInput[],
  version: TransactionVersion = "legacy",
): string {
  if (
    typeof payerOrOpts === "object" &&
    payerOrOpts !== null &&
    "feePayer" in payerOrOpts &&
    "recentBlockhash" in payerOrOpts &&
    "instructions" in payerOrOpts
  ) {
    return Buffer.from(
      serializeUnsignedSolanaTransactionBytes(
        payerOrOpts.feePayer,
        payerOrOpts.recentBlockhash,
        payerOrOpts.instructions,
        payerOrOpts.version ?? "legacy",
      ),
    ).toString("base64");
  }
  return Buffer.from(
    serializeUnsignedSolanaTransactionBytes(
      payerOrOpts,
      recentBlockhash!,
      instructions!,
      version,
    ),
  ).toString("base64");
}

/**
 * Lightweight zero-`@solana/web3.js` wire transaction wrapper used when signing
 * and broadcasting transactions without optional `@solana/web3.js` installed.
 */
export class WireSolanaTransaction {
  readonly version: TransactionVersion;
  readonly signatures: Uint8Array[];
  readonly message: { serialize(): Uint8Array };
  readonly parsed: ParsedWireSolanaTx;

  constructor(rawBytes: Uint8Array) {
    const parsed = decodeWireSolanaTransaction(rawBytes);
    this.parsed = parsed;
    this.version = parsed.version;
    this.signatures = parsed.signatures.map((s) => new Uint8Array(s));
    const msgCopy = new Uint8Array(parsed.messageBytes);
    this.message = {
      serialize: () => new Uint8Array(msgCopy),
    };
  }

  static deserialize(rawBytes: Uint8Array): WireSolanaTransaction {
    return new WireSolanaTransaction(rawBytes);
  }

  static fromBytes(rawBytes: Uint8Array): WireSolanaTransaction {
    return new WireSolanaTransaction(rawBytes);
  }

  get messageBytes(): Uint8Array {
    return new Uint8Array(this.parsed.messageBytes);
  }

  serializeMessage(): Buffer {
    return Buffer.from(this.parsed.messageBytes);
  }

  addSignature(pubkey: SolanaPublicKeyInput, signature: Uint8Array | Buffer): void {
    if (signature.length !== 64) {
      throw new Error(`Invalid Ed25519 signature length: expected 64, got ${signature.length}`);
    }
    const targetB58 = new SolanaPublicKey(pubkey).toBase58();
    const signerCount = this.parsed.header.numRequiredSignatures;
    const slot = this.parsed.accountKeysBase58.slice(0, signerCount).indexOf(targetB58);
    if (slot < 0) {
      throw new Error(`Cannot add signature: ${targetB58} is not a required signer`);
    }
    while (this.signatures.length < signerCount) {
      this.signatures.push(new Uint8Array(64));
    }
    this.signatures[slot] = new Uint8Array(signature);
  }

  serialize(opts?: { requireAllSignatures?: boolean; verifySignatures?: boolean }): Uint8Array {
    const signerCount = this.parsed.header.numRequiredSignatures;
    if (opts?.requireAllSignatures) {
      for (let i = 0; i < signerCount; i++) {
        const sig = this.signatures[i];
        if (!sig || !sig.some((b) => b !== 0)) {
          throw new Error(`Missing required signature for ${this.parsed.accountKeysBase58[i]}`);
        }
      }
    }
    if (opts?.verifySignatures) {
      for (let i = 0; i < signerCount; i++) {
        const sig = this.signatures[i];
        if (sig && sig.some((b) => b !== 0)) {
          const ok = ed25519.verify(sig, this.parsed.messageBytes, this.parsed.accountKeys[i]);
          if (!ok) {
            throw new Error(`Invalid Ed25519 signature for ${this.parsed.accountKeysBase58[i]}`);
          }
        }
      }
    }
    const lenPrefix = encodeShortVecLen(this.signatures.length);
    const out = new Uint8Array(
      lenPrefix.length + this.signatures.length * 64 + this.parsed.messageBytes.length,
    );
    let offset = 0;
    out.set(lenPrefix, offset);
    offset += lenPrefix.length;
    for (const sig of this.signatures) {
      out.set(sig, offset);
      offset += 64;
    }
    out.set(this.parsed.messageBytes, offset);
    return out;
  }
}

export function signSolanaWireTransaction(
  rawBytes: Uint8Array,
  secretKey64: Uint8Array,
): Uint8Array {
  const tx = WireSolanaTransaction.deserialize(rawBytes);
  const seed = secretKey64.subarray(0, 32);
  const pubBytes = secretKey64.subarray(32, 64);
  const sig = ed25519.sign(tx.parsed.messageBytes, seed);
  tx.addSignature(pubBytes, sig);
  return tx.serialize();
}

// ---------------------------------------------------------------------------
// SPL Token, Compute Budget & Memo Instruction Builders (for x402 Solana v0)
// ---------------------------------------------------------------------------

export function associatedTokenAddress(
  mint: SolanaPublicKeyInput,
  owner: SolanaPublicKeyInput,
  tokenProgramId: SolanaPublicKeyInput = SPL_TOKEN_PROGRAM_ID_STR,
): SolanaPublicKey {
  const ownerPk = new SolanaPublicKey(owner);
  const tokenProgPk = new SolanaPublicKey(tokenProgramId);
  const mintPk = new SolanaPublicKey(mint);
  return findProgramAddressSync(
    [ownerPk.toBytes(), tokenProgPk.toBytes(), mintPk.toBytes()],
    ASSOCIATED_TOKEN_PROGRAM_ID_STR,
  )[0];
}

export function buildComputeBudgetUnitLimitInstruction(units: number): SolanaInstruction {
  if (!Number.isInteger(units) || units < 1 || units > 1_400_000) {
    throw new RangeError(`Invalid compute unit limit: ${units}`);
  }
  const data = Buffer.alloc(5);
  data[0] = 2; // SetComputeUnitLimit
  data.writeUInt32LE(units, 1);
  return createTransactionInstruction({
    programId: COMPUTE_BUDGET_PROGRAM_ID_STR,
    keys: [],
    data,
  });
}

export const buildComputeBudgetSetLimitInstruction = buildComputeBudgetUnitLimitInstruction;

export function buildComputeBudgetUnitPriceInstruction(
  microLamports: bigint | number,
): SolanaInstruction {
  const value = typeof microLamports === "bigint" ? microLamports : BigInt(microLamports);
  if (value < 0n || value > 0xffff_ffff_ffff_ffffn) {
    throw new RangeError(`Invalid compute unit price microLamports: ${value}`);
  }
  const data = Buffer.alloc(9);
  data[0] = 3; // SetComputeUnitPrice
  new DataView(data.buffer, data.byteOffset + 1, 8).setBigUint64(0, value, true);
  return createTransactionInstruction({
    programId: COMPUTE_BUDGET_PROGRAM_ID_STR,
    keys: [],
    data,
  });
}

export const buildComputeBudgetSetPriceInstruction = buildComputeBudgetUnitPriceInstruction;

/**
 * Build SPL Token `TransferChecked` (instruction tag `12`: `[12, amount_u64_le, decimals_u8]`).
 * Accounts: `[source (w), mint (r), destination (w), authority (s)]`.
 */
export function buildSplTransferCheckedInstruction(args: {
  source?: SolanaPublicKeyInput;
  sourceAta?: SolanaPublicKeyInput;
  mint: SolanaPublicKeyInput;
  destination?: SolanaPublicKeyInput;
  destinationAta?: SolanaPublicKeyInput;
  owner: SolanaPublicKeyInput;
  amount: bigint;
  decimals: number;
  tokenProgramId?: SolanaPublicKeyInput;
}): SolanaInstruction {
  const source = args.source ?? args.sourceAta;
  const destination = args.destination ?? args.destinationAta;
  if (!source || !destination) {
    throw new TypeError("source/sourceAta and destination/destinationAta are required");
  }
  if (args.amount < 0n || args.amount > 0xffff_ffff_ffff_ffffn) {
    throw new RangeError(`TransferChecked amount out of u64 range: ${args.amount}`);
  }
  if (!Number.isInteger(args.decimals) || args.decimals < 0 || args.decimals > 255) {
    throw new RangeError(`Invalid SPL Token decimals: ${args.decimals}`);
  }
  const data = Buffer.alloc(10);
  data[0] = 12; // SPL Token TransferChecked
  new DataView(data.buffer, data.byteOffset + 1, 8).setBigUint64(0, args.amount, true);
  data[9] = args.decimals;
  return createTransactionInstruction({
    programId: args.tokenProgramId ?? SPL_TOKEN_PROGRAM_ID_STR,
    keys: [
      { pubkey: source, isSigner: false, isWritable: true },
      { pubkey: args.mint, isSigner: false, isWritable: false },
      { pubkey: destination, isSigner: false, isWritable: true },
      { pubkey: args.owner, isSigner: true, isWritable: false },
    ],
    data,
  });
}

export function buildSplMemoInstruction(
  memo: string,
  signers: readonly SolanaPublicKeyInput[] = [],
): SolanaInstruction {
  return createTransactionInstruction({
    programId: SPL_MEMO_PROGRAM_ID_STR,
    keys: signers.map((pk) => ({ pubkey: pk, isSigner: true, isWritable: false })),
    data: Buffer.from(memo, "utf8"),
  });
}

// ---------------------------------------------------------------------------
// Zero-Dependency Pure-Fetch Solana JSON-RPC Client (duck-types Connection)
// ---------------------------------------------------------------------------

export interface LightweightSolanaRpcClient {
  readonly rpcEndpoint: string;
  getGenesisHash(): Promise<string>;
  getBalance(pubkey: SolanaPublicKeyInput, commitment?: string): Promise<number>;
  getAccountInfo(
    pubkey: SolanaPublicKeyInput,
    commitment?: string,
  ): Promise<{
    owner: SolanaPublicKey;
    data: Buffer;
    lamports: number;
    executable: boolean;
    rentEpoch: number;
  } | null>;
  getTransaction(
    signature: string,
    opts?: {
      commitment?: "finalized" | "confirmed";
      maxSupportedTransactionVersion?: number;
    },
  ): Promise<SolanaTransactionResponse | null>;
  getSignaturesForAddress(
    address: SolanaPublicKeyInput,
    opts?: {
      before?: string;
      until?: string;
      limit?: number;
      commitment?: "finalized" | "confirmed";
    },
    commitment?: "finalized" | "confirmed",
  ): Promise<SolanaSignatureInfo[]>;
  getFirstAvailableBlock(): Promise<number>;
  getLatestBlockhash(commitment?: string): Promise<SolanaBlockhashWithExpiry>;
  sendRawTransaction(rawTx: Uint8Array | Buffer): Promise<string>;
  confirmTransaction(
    strategy: string | ({ signature: string } & Partial<SolanaBlockhashWithExpiry>),
    commitment?: string,
  ): Promise<{ value: { err: unknown } }>;
}

/** Canonical Solana Mainnet-Beta genesis hash. */
export const SOLANA_MAINNET_GENESIS_HASH =
  "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d" as const;

/** Canonical Solana Devnet genesis hash. */
export const SOLANA_DEVNET_GENESIS_HASH =
  "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG" as const;

/** Canonical public Solana Mainnet JSON-RPC endpoint. */
export const DEFAULT_SOLANA_MAINNET_RPC = "https://api.mainnet-beta.solana.com" as const;

/** Public Solana Mainnet fallback RPC used automatically when the default Mainnet RPC returns HTTP 429. */
export const FALLBACK_SOLANA_MAINNET_RPC = "https://solana-rpc.publicnode.com" as const;

export interface AssertSolanaRpcOptions {
  /** Allow non-Devnet localnet validator genesis hashes when `network === "devnet"` (Mainnet genesis is STILL unconditionally rejected). */
  allowLocalnetGenesis?: boolean;
  /** Optional custom `fetch` implementation routed through `safeFetch` / `createSolanaJsonRpcClient`. */
  fetchImpl?: FetchLike;
  /** Optional existing RPC connection exposing `getGenesisHash()`. */
  connection?: {
    getGenesisHash?: () => Promise<string>;
    rpcEndpoint?: string;
  };
}

const DEFAULT_GENESIS_CACHE_KEY: object = {};
const GENESIS_CACHE_TTL_MS = 5 * 60 * 1_000;
const MAX_GENESIS_CACHE_ENTRIES = 128;

interface CachedGenesisEntry {
  genesisHash: string;
  expiresAt: number;
}

let genesisCacheByFetch = new WeakMap<object, Map<string, CachedGenesisEntry>>();

/** Clear cached `getGenesisHash()` entries (primarily for unit tests). */
export function clearSolanaGenesisHashCache(): void {
  genesisCacheByFetch = new WeakMap<object, Map<string, CachedGenesisEntry>>();
}

function isLocalnetGenesisAllowedFromEnv(): boolean {
  if (typeof process === "undefined" || !process.env) return false;
  return (
    process.env.SOLANA_ALLOW_LOCALNET_GENESIS === "1" ||
    process.env.E2E_RPC_HOST_POLICY === "localnet-only"
  );
}

/**
 * Strip userinfo, query string, hash, and path tokens from an RPC URL before
 * embedding it in error messages or logs so API keys (`?api-key=...`,
 * `/v2/<token>`, `https://user:pass@...`) never leak (`MEDIUM-3`).
 */
export function redactRpcUrlForError(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  if (!trimmed) return "<empty-rpc-url>";
  try {
    const parsed = new URL(trimmed);
    return `${parsed.protocol}//${parsed.host}`;
  } catch {
    return "<invalid-rpc-url>";
  }
}

/**
 * Extract a concise, credential-free error detail from an RPC transport error
 * (e.g. viem `HttpRequestError` or fetch error) so embedded path/query API
 * keys (`URL: https://host/v2/SECRET?api-key=SECRET`) never leak (`LOW-A`).
 */
export function sanitizeRpcErrorDetail(cause: unknown): string {
  const shortMsg =
    typeof (cause as { shortMessage?: unknown } | null)?.shortMessage === "string"
      ? (cause as { shortMessage: string }).shortMessage.trim()
      : "";
  const raw = shortMsg || (cause instanceof Error ? cause.message : String(cause));
  const firstLine = (raw.split(/\r?\n/)[0] ?? raw).trim();
  return firstLine
    .replace(/\b(?:https?|wss?):\/\/[^\s"'<>)]+/gi, (match) => redactRpcUrlForError(match))
    .replace(/([?&](?:api[-_]?key|token|key|secret|auth)=)[^&\s"'<>)]+/gi, "$1<redacted>")
    .trim();
}

/**
 * Pure validation of a Solana cluster `getGenesisHash()` string against the
 * requested logical `network` (`"mainnet"` | `"devnet"`).
 *
 * - `"mainnet"` strictly requires `SOLANA_MAINNET_GENESIS_HASH`.
 * - `"devnet"` ALWAYS refuses `SOLANA_MAINNET_GENESIS_HASH` and empty genesis;
 *   requires `SOLANA_DEVNET_GENESIS_HASH` unless `allowLocalnetGenesis` is
 *   explicitly enabled (or `SOLANA_ALLOW_LOCALNET_GENESIS=1` /
 *   `E2E_RPC_HOST_POLICY=localnet-only`).
 */
export function validateSolanaGenesisHash(
  rawGenesisHash: unknown,
  network: "mainnet" | "devnet",
  opts?: { allowLocalnetGenesis?: boolean; rpcUrl?: string },
): string {
  const genesisHash = typeof rawGenesisHash === "string" ? rawGenesisHash.trim() : "";
  const targetLabel = opts?.rpcUrl ? ` (${redactRpcUrlForError(opts.rpcUrl)})` : "";
  if (!genesisHash) {
    throw new TransactionMismatchError({
      operation: "solana.assertRpcMatchesNetwork",
      message: `Solana RPC${targetLabel} returned an empty or invalid genesis hash for network "${network}"`,
    });
  }
  if (network === "mainnet") {
    if (genesisHash !== SOLANA_MAINNET_GENESIS_HASH) {
      throw new TransactionMismatchError({
        operation: "solana.assertRpcMatchesNetwork",
        message: `Solana RPC${targetLabel} genesis hash mismatch for network "mainnet": got ${genesisHash}, expected ${SOLANA_MAINNET_GENESIS_HASH}`,
      });
    }
    return genesisHash;
  }
  // network === "devnet"
  if (genesisHash === SOLANA_MAINNET_GENESIS_HASH) {
    throw new TransactionMismatchError({
      operation: "solana.assertRpcMatchesNetwork",
      message: `Refusing to use Solana Mainnet RPC${targetLabel} (genesis ${SOLANA_MAINNET_GENESIS_HASH}) for network "devnet"`,
    });
  }
  if (genesisHash === SOLANA_DEVNET_GENESIS_HASH) {
    return genesisHash;
  }
  const allowLocalnet =
    opts?.allowLocalnetGenesis !== undefined
      ? opts.allowLocalnetGenesis
      : isLocalnetGenesisAllowedFromEnv();
  if (allowLocalnet) {
    return genesisHash;
  }
  throw new TransactionMismatchError({
    operation: "solana.assertRpcMatchesNetwork",
    message: `Solana RPC${targetLabel} genesis hash mismatch for network "devnet": got ${genesisHash}, expected ${SOLANA_DEVNET_GENESIS_HASH} (set allowLocalnetGenesis or SOLANA_ALLOW_LOCALNET_GENESIS=1 for localnet)`,
  });
}

/**
 * Pre-sign cluster-identity check (`C-2`): queries `getGenesisHash()` via
 * `createSolanaJsonRpcClient` (zero bare `fetch`), caches verified genesis
 * hashes per `(fetchImpl, rpcUrl)`, and fails closed on cluster mismatch.
 */
export async function assertSolanaRpcMatchesNetwork(
  rpcUrl: string,
  network: "mainnet" | "devnet",
  opts?: AssertSolanaRpcOptions,
): Promise<string> {
  const trimmedUrl = rpcUrl.trim();
  const conn = opts?.connection;
  const hasConnGenesis = Boolean(conn && typeof conn.getGenesisHash === "function");

  if (!hasConnGenesis && !trimmedUrl) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "solana.assertRpcMatchesNetwork",
      message: `Solana rpcUrl is required to verify genesis hash for network "${network}"`,
    });
  }

  const cacheScope: object = hasConnGenesis
    ? (conn as object)
    : ((opts?.fetchImpl as unknown as object | undefined) ?? DEFAULT_GENESIS_CACHE_KEY);
  const cacheKey = hasConnGenesis
    ? normalizeRpcUrlKey(conn?.rpcEndpoint ?? trimmedUrl ?? "__connection__")
    : normalizeRpcUrlKey(trimmedUrl);

  let scopeMap = genesisCacheByFetch.get(cacheScope);
  const now = Date.now();
  const cached = scopeMap?.get(cacheKey);
  if (cached && cached.expiresAt > now) {
    return validateSolanaGenesisHash(cached.genesisHash, network, {
      allowLocalnetGenesis: opts?.allowLocalnetGenesis,
      rpcUrl: conn?.rpcEndpoint ?? trimmedUrl,
    });
  }

  let genesisHash: string;
  try {
    if (hasConnGenesis) {
      genesisHash = await conn!.getGenesisHash!();
    } else {
      const rpc = createSolanaJsonRpcClient(trimmedUrl, { fetch: opts?.fetchImpl });
      genesisHash = await rpc.getGenesisHash();
    }
  } catch (cause) {
    if (cause instanceof TransactionMismatchError) throw cause;
    const detail = sanitizeRpcErrorDetail(cause);
    const isClientErr = cause instanceof SwarmClientError;
    throw new SwarmClientError({
      code: isClientErr ? cause.code : "NETWORK_ERROR",
      operation: "solana.assertRpcMatchesNetwork",
      message: `Failed to verify Solana RPC genesis hash for network "${network}" (${redactRpcUrlForError(conn?.rpcEndpoint ?? trimmedUrl)})${detail ? `: ${detail}` : ""}`,
      retryable: isClientErr ? cause.retryable : true,
      ...(isClientErr && cause.status !== undefined ? { status: cause.status } : {}),
    });
  }

  const validated = validateSolanaGenesisHash(genesisHash, network, {
    allowLocalnetGenesis: opts?.allowLocalnetGenesis,
    rpcUrl: conn?.rpcEndpoint ?? trimmedUrl,
  });

  if (!scopeMap) {
    scopeMap = new Map<string, CachedGenesisEntry>();
    genesisCacheByFetch.set(cacheScope, scopeMap);
  }
  if (scopeMap.size >= MAX_GENESIS_CACHE_ENTRIES) {
    const oldestKey = scopeMap.keys().next().value;
    if (oldestKey !== undefined) scopeMap.delete(oldestKey);
  }
  scopeMap.set(cacheKey, { genesisHash: validated, expiresAt: now + GENESIS_CACHE_TTL_MS });
  return validated;
}

/**
 * Verify a Solana `Connection` / `LightweightSolanaRpcClient` against `network`.
 * Always fails closed (`MEDIUM-2`): checks `connection.getGenesisHash()`, then
 * `connection.rpcEndpoint`, then `opts?.rpcUrl`; if none are available, throws
 * `TransactionMismatchError` rather than skipping cluster verification.
 */
export async function assertSolanaConnectionMatchesNetwork(
  connection:
    | {
        getGenesisHash?: () => Promise<string>;
        rpcEndpoint?: string;
      }
    | null
    | undefined,
  network: "mainnet" | "devnet",
  opts?: { allowLocalnetGenesis?: boolean; fetchImpl?: FetchLike; rpcUrl?: string },
): Promise<string> {
  if (connection && typeof connection.getGenesisHash === "function") {
    return assertSolanaRpcMatchesNetwork(
      connection.rpcEndpoint ?? opts?.rpcUrl ?? "connection",
      network,
      {
        allowLocalnetGenesis: opts?.allowLocalnetGenesis,
        fetchImpl: opts?.fetchImpl,
        connection,
      },
    );
  }
  const fallbackEndpoint =
    (connection && typeof connection.rpcEndpoint === "string" && connection.rpcEndpoint.trim()) ||
    opts?.rpcUrl?.trim() ||
    "";
  if (fallbackEndpoint) {
    return assertSolanaRpcMatchesNetwork(fallbackEndpoint, network, {
      allowLocalnetGenesis: opts?.allowLocalnetGenesis,
      fetchImpl: opts?.fetchImpl,
    });
  }
  throw new TransactionMismatchError({
    operation: "solana.assertRpcMatchesNetwork",
    message: `Refusing to sign/broadcast Solana transaction for network "${network}": connection lacks both getGenesisHash() and rpcEndpoint`,
  });
}

const RETRYABLE_RPC_HTTP_STATUSES = new Set<number>([429, 502, 503, 504]);
const MAX_RPC_ATTEMPTS = 4;
const RPC_BACKOFF_BASE_MS = 200;
const RPC_BACKOFF_MAX_MS = 4_000;
const RPC_RETRY_AFTER_MAX_MS = 10_000;

/**
 * Normalize an RPC URL for cache keys and endpoint comparisons (`MEDIUM-3`):
 * lowercases ONLY `protocol` and `hostname`, preserving case-sensitive
 * `pathname` and `search` (e.g. provider path/query tokens) while stripping
 * trailing slashes from `pathname`.
 */
function normalizeRpcUrlKey(url: string): string {
  const trimmed = url.trim();
  try {
    const parsed = new URL(trimmed);
    const protocol = parsed.protocol.toLowerCase();
    const hostname = parsed.hostname.toLowerCase();
    const host = parsed.port ? `${hostname}:${parsed.port}` : hostname;
    const pathname = parsed.pathname.replace(/\/+$/, "");
    return `${protocol}//${host}${pathname}${parsed.search}`;
  } catch {
    return trimmed.replace(/\/+$/, "");
  }
}

function parseRetryAfterMs(headerValue: string | null | undefined, nowMs = Date.now()): number | null {
  if (!headerValue) return null;
  const trimmed = headerValue.trim();
  if (!trimmed) return null;
  if (/^\d+(?:\.\d+)?$/.test(trimmed)) {
    const secs = Number(trimmed);
    if (Number.isFinite(secs) && secs >= 0) {
      return Math.min(RPC_RETRY_AFTER_MAX_MS, Math.round(secs * 1000));
    }
    return null;
  }
  const dateMs = Date.parse(trimmed);
  if (Number.isFinite(dateMs)) {
    const deltaMs = Math.max(0, dateMs - nowMs);
    return Math.min(RPC_RETRY_AFTER_MAX_MS, Math.round(deltaMs));
  }
  return null;
}

function computeRpcRetryDelayMs(
  attempt: number,
  retryAfterHeader: string | null | undefined,
  randomFn: () => number,
): number {
  const retryAfterMs = parseRetryAfterMs(retryAfterHeader);
  if (retryAfterMs !== null) {
    return retryAfterMs;
  }
  const expMs = Math.min(RPC_BACKOFF_MAX_MS, RPC_BACKOFF_BASE_MS * 2 ** attempt);
  const clampedRand = Math.min(1, Math.max(0, randomFn()));
  return Math.round(expMs * (0.5 + 0.5 * clampedRand));
}

export interface SolanaJsonRpcClientOptions {
  fetch?: FetchLike;
  /** Optional custom sleep function (primarily for deterministic unit testing). */
  sleep?: (ms: number) => Promise<void>;
  /** Optional custom PRNG returning [0, 1) (primarily for deterministic unit testing). */
  random?: () => number;
}

/**
 * Pure-`fetch` Solana JSON-RPC client implementing the exact `Connection` subset
 * used by `SwarmAgent`, `signAndBroadcast`, `verifyVow`, `x402`, and CLI tools.
 * Avoids pulling `@solana/web3.js` (51 packages) on cold `npx` and lightweight installs.
 *
 * Includes bounded exponential backoff + jitter on HTTP 429/502/503/504 (honoring
 * `Retry-After`, max 4 attempts) and automatic failover from the default public
 * Mainnet RPC (`https://api.mainnet-beta.solana.com`) to `https://solana-rpc.publicnode.com`
 * on HTTP 429.
 */
export function createSolanaJsonRpcClient(
  rpcUrl: string,
  fetchOrOpts?: FetchLike | SolanaJsonRpcClientOptions,
): LightweightSolanaRpcClient {
  const endpoint = rpcUrl.trim();
  const opts: SolanaJsonRpcClientOptions =
    typeof fetchOrOpts === "function" ? { fetch: fetchOrOpts } : (fetchOrOpts ?? {});
  const fetchImpl = opts.fetch;
  const sleepImpl: (ms: number) => Promise<void> =
    opts.sleep ?? ((ms) => new Promise<void>((r) => globalThis.setTimeout(r, ms)));
  const randomImpl: () => number = opts.random ?? (() => Math.random());
  let activeEndpoint = endpoint;
  let nextId = 1;

  async function rpcCall<T>(method: string, params: unknown[]): Promise<T> {
    const reqId = nextId++;
    const payload = JSON.stringify({ jsonrpc: "2.0", id: reqId, method, params });

    for (let attempt = 0; attempt < MAX_RPC_ATTEMPTS; attempt++) {
      const targetEndpoint = activeEndpoint;
      const res = await safeFetch(
        targetEndpoint,
        {
          method: "POST",
          headers: { "Content-Type": "application/json", Accept: "application/json" },
          body: payload,
        },
        { fetch: fetchImpl, operation: `solana.rpc.${method}` },
      );
      if (!res.ok) {
        const isRetryable = RETRYABLE_RPC_HTTP_STATUSES.has(res.status);
        if (isRetryable && attempt + 1 < MAX_RPC_ATTEMPTS) {
          const retryAfterHeader = res.headers?.get?.("retry-after") ?? null;
          await res.body?.cancel?.().catch(() => undefined);
          if (
            res.status === 429 &&
            normalizeRpcUrlKey(targetEndpoint) === DEFAULT_SOLANA_MAINNET_RPC
          ) {
            activeEndpoint = FALLBACK_SOLANA_MAINNET_RPC;
            continue;
          }
          const delayMs = computeRpcRetryDelayMs(attempt, retryAfterHeader, randomImpl);
          if (delayMs > 0) {
            await sleepImpl(delayMs);
          }
          continue;
        }
        const text = await readBoundedText(
          res,
          DEFAULT_MAX_ERROR_RESPONSE_BYTES,
          `solana.rpc.${method}`,
        ).catch(() => "");
        throw new Error(`Solana RPC ${method} HTTP ${res.status}: ${text.slice(0, 300)}`);
      }
      const rawText = await readBoundedText(
        res,
        DEFAULT_MAX_HTTP_RESPONSE_BYTES,
        `solana.rpc.${method}`,
      );
      let body: {
        result?: T;
        error?: { code?: number; message?: string; data?: unknown };
      };
      try {
        body = JSON.parse(rawText) as {
          result?: T;
          error?: { code?: number; message?: string; data?: unknown };
        };
      } catch (cause) {
        throw new Error(
          `Solana RPC ${method} returned invalid JSON: ${cause instanceof Error ? cause.message : String(cause)}`,
        );
      }
      if (body.error) {
        throw new Error(
          `Solana RPC ${method} error (${body.error.code ?? "unknown"}): ${body.error.message ?? JSON.stringify(body.error)}`,
        );
      }
      return body.result as T;
    }
    throw new Error(`Solana RPC ${method} exhausted ${MAX_RPC_ATTEMPTS} attempts`);
  }

  return {
    get rpcEndpoint(): string {
      return activeEndpoint;
    },
    async getGenesisHash(): Promise<string> {
      return rpcCall<string>("getGenesisHash", []);
    },
    async getBalance(pubkey: SolanaPublicKeyInput, commitment = "confirmed"): Promise<number> {
      const addr = new SolanaPublicKey(pubkey).toBase58();
      const res = await rpcCall<{ value: number }>("getBalance", [addr, { commitment }]);
      return res.value;
    },
    async getAccountInfo(pubkey: SolanaPublicKeyInput, commitment = "confirmed") {
      const addr = new SolanaPublicKey(pubkey).toBase58();
      const res = await rpcCall<{
        value: {
          owner: string;
          data: [string, string] | string;
          lamports: number;
          executable: boolean;
          rentEpoch?: number;
        } | null;
      }>("getAccountInfo", [addr, { encoding: "base64", commitment }]);
      if (!res?.value) return null;
      const rawData = Array.isArray(res.value.data) ? res.value.data[0] : res.value.data;
      return {
        owner: asSolanaPublicKey(res.value.owner),
        data: Buffer.from(rawData, "base64"),
        lamports: res.value.lamports,
        executable: res.value.executable,
        rentEpoch: res.value.rentEpoch ?? 0,
      };
    },
    async getTransaction(
      signature: string,
      opts?: {
        commitment?: "finalized" | "confirmed";
        maxSupportedTransactionVersion?: number;
      },
    ): Promise<SolanaTransactionResponse | null> {
      const commitment = opts?.commitment ?? "finalized";
      const maxSupportedTransactionVersion = opts?.maxSupportedTransactionVersion ?? 0;
      const res = await rpcCall<{
        slot: number;
        blockTime?: number | null;
        version?: "legacy" | number;
        transaction: [string, string] | string;
        meta: {
          err: unknown;
          logMessages?: string[] | null;
          loadedAddresses?: { writable?: string[]; readonly?: string[] };
          innerInstructions?: readonly SolanaInnerInstructionsGroup[] | null;
          fee?: number;
          preBalances?: number[];
          postBalances?: number[];
        } | null;
      } | null>("getTransaction", [
        signature,
        {
          encoding: "base64",
          commitment,
          maxSupportedTransactionVersion,
        },
      ]);
      if (!res) return null;
      const b64 = Array.isArray(res.transaction)
        ? res.transaction[0]
        : res.transaction;
      return {
        slot: res.slot,
        blockTime: res.blockTime ?? null,
        version: res.version,
        transaction: [b64, "base64"],
        meta: res.meta
          ? {
              err: res.meta.err ?? null,
              logMessages: res.meta.logMessages ?? null,
              ...(res.meta.loadedAddresses
                ? {
                    loadedAddresses: {
                      writable: res.meta.loadedAddresses.writable ?? [],
                      readonly: res.meta.loadedAddresses.readonly ?? [],
                    },
                  }
                : {}),
              ...(res.meta.innerInstructions !== undefined
                ? { innerInstructions: res.meta.innerInstructions }
                : {}),
              ...(res.meta.fee !== undefined ? { fee: res.meta.fee } : {}),
              ...(res.meta.preBalances ? { preBalances: res.meta.preBalances } : {}),
              ...(res.meta.postBalances ? { postBalances: res.meta.postBalances } : {}),
            }
          : null,
      };
    },
    async getSignaturesForAddress(
      address: SolanaPublicKeyInput,
      opts?: {
        before?: string;
        until?: string;
        limit?: number;
        commitment?: "finalized" | "confirmed";
      },
      commitment?: "finalized" | "confirmed",
    ): Promise<SolanaSignatureInfo[]> {
      const addr = new SolanaPublicKey(address).toBase58();
      const cfg: Record<string, unknown> = {
        commitment: commitment ?? opts?.commitment ?? "finalized",
      };
      if (opts?.before !== undefined) cfg.before = opts.before;
      if (opts?.until !== undefined) cfg.until = opts.until;
      if (opts?.limit !== undefined) cfg.limit = opts.limit;
      const res = await rpcCall<SolanaSignatureInfo[]>("getSignaturesForAddress", [
        addr,
        cfg,
      ]);
      return Array.isArray(res) ? res : [];
    },
    async getFirstAvailableBlock(): Promise<number> {
      return rpcCall<number>("getFirstAvailableBlock", []);
    },
    async getLatestBlockhash(commitment = "confirmed"): Promise<SolanaBlockhashWithExpiry> {
      const res = await rpcCall<{
        value: { blockhash: string; lastValidBlockHeight: number };
      }>("getLatestBlockhash", [{ commitment }]);
      return res.value;
    },
    async sendRawTransaction(rawTx: Uint8Array | Buffer): Promise<string> {
      const b64 = Buffer.from(rawTx).toString("base64");
      return rpcCall<string>("sendTransaction", [
        b64,
        { encoding: "base64", preflightCommitment: "confirmed" },
      ]);
    },
    async confirmTransaction(
      strategy: string | ({ signature: string } & Partial<SolanaBlockhashWithExpiry>),
      commitment = "confirmed",
    ): Promise<{ value: { err: unknown } }> {
      const signature = typeof strategy === "string" ? strategy : strategy.signature;
      const maxAttempts = 40;
      for (let attempt = 0; attempt < maxAttempts; attempt++) {
        const res = await rpcCall<{
          value: Array<{ err: unknown; confirmationStatus?: string } | null>;
        }>("getSignatureStatuses", [[signature], { searchTransactionHistory: true }]);
        const status = res?.value?.[0];
        if (status) {
          if (status.err) {
            return { value: { err: status.err } };
          }
          if (
            status.confirmationStatus === "finalized" ||
            (commitment !== "finalized" && status.confirmationStatus === "confirmed")
          ) {
            return { value: { err: null } };
          }
        }
        await new Promise<void>((r) => globalThis.setTimeout(r, 1_000));
      }
      throw new Error(`Transaction ${signature} was not confirmed within ${maxAttempts}s`);
    },
  };
}
