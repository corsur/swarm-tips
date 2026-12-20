import type { Idl } from "@coral-xyz/anchor";
import type { PublicKey, TransactionInstruction } from "@solana/web3.js";
import { Buffer } from "buffer";
import {
  asSolanaPublicKey,
  createTransactionInstruction,
  findProgramAddressSync,
  type SolanaPublicKeyInput,
} from "../solana/primitives.js";
import shillbotIdl from "./idl/shillbot.json" with { type: "json" };

export type { Shillbot } from "./generated/shillbot.js";

/**
 * Canonical raw Anchor IDL for the Shillbot program (docs stripped).
 * Isolated in its own module with a zero-dependency Borsh instruction encoder
 * so `@coral-xyz/anchor` and `@solana/web3.js` are never required at runtime.
 */
export const SHILLBOT_IDL = shillbotIdl as unknown as Idl;

export const SHILLBOT_PROGRAM_ID: PublicKey = asSolanaPublicKey(
  SHILLBOT_IDL.address,
) as unknown as PublicKey;

export type PublicKeyInput = PublicKey | SolanaPublicKeyInput | string;

export interface BuildShillbotInstructionRequest {
  /** Snake-case instruction name from the canonical raw Anchor IDL. */
  name: string;
  /** Account names from the IDL mapped to their concrete public keys. */
  accounts: Readonly<Record<string, PublicKeyInput>>;
  /**
   * Anchor/Borsh arguments. Integer values wider than u32 accept `bigint`,
   * decimal strings, safe numbers, or `BN`-compatible objects (`toString(10)`).
   */
  args?: Readonly<Record<string, unknown>>;
}

type IdlAccountItem = {
  name: string;
  writable?: boolean;
  signer?: boolean;
  address?: string;
  accounts?: IdlAccountItem[];
};

type IdlArgType =
  | string
  | { array: [IdlArgType, number] }
  | { vec: IdlArgType }
  | { option: IdlArgType }
  | { coption: IdlArgType };

type IdlInstructionDef = {
  name: string;
  discriminator: number[];
  accounts: IdlAccountItem[];
  args: Array<{ name: string; type: IdlArgType }>;
};

const SHILLBOT_INSTRUCTIONS =
  SHILLBOT_IDL.instructions as unknown as readonly IdlInstructionDef[];

function toBigIntArg(value: unknown, field: string): bigint {
  if (typeof value === "bigint") return value;
  if (typeof value === "number") {
    if (!Number.isInteger(value) || !Number.isSafeInteger(value)) {
      throw new RangeError(`invalid integer for ${field}: ${String(value)}`);
    }
    return BigInt(value);
  }
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (!/^-?\d+$/.test(trimmed)) {
      throw new RangeError(`invalid integer string for ${field}: ${value}`);
    }
    return BigInt(trimmed);
  }
  if (value !== null && typeof value === "object") {
    const toStr = (value as { toString?: (radix?: number) => string }).toString;
    if (typeof toStr === "function") {
      const rendered = toStr.call(value, 10).trim();
      if (/^-?\d+$/.test(rendered)) {
        return BigInt(rendered);
      }
    }
  }
  throw new TypeError(`expected integer value for ${field}`);
}

function encodeUnsignedInt(
  value: unknown,
  byteWidth: number,
  field: string,
): Buffer {
  const n = toBigIntArg(value, field);
  const max = (1n << BigInt(byteWidth * 8)) - 1n;
  if (n < 0n || n > max) {
    throw new RangeError(`u${byteWidth * 8} overflow for ${field}: ${n}`);
  }
  const out = Buffer.alloc(byteWidth);
  let cur = n;
  for (let i = 0; i < byteWidth; i += 1) {
    out[i] = Number(cur & 0xffn);
    cur >>= 8n;
  }
  return out;
}

function encodeSignedInt(
  value: unknown,
  byteWidth: number,
  field: string,
): Buffer {
  const n = toBigIntArg(value, field);
  const bits = BigInt(byteWidth * 8);
  const min = -(1n << (bits - 1n));
  const max = (1n << (bits - 1n)) - 1n;
  if (n < min || n > max) {
    throw new RangeError(`i${byteWidth * 8} overflow for ${field}: ${n}`);
  }
  const unsigned = n < 0n ? (1n << bits) + n : n;
  const out = Buffer.alloc(byteWidth);
  let cur = unsigned;
  for (let i = 0; i < byteWidth; i += 1) {
    out[i] = Number(cur & 0xffn);
    cur >>= 8n;
  }
  return out;
}

function toByteBuffer(value: unknown, field: string): Buffer {
  if (Buffer.isBuffer(value)) return value;
  if (value instanceof Uint8Array) return Buffer.from(value);
  if (Array.isArray(value)) {
    const out = Buffer.alloc(value.length);
    for (let i = 0; i < value.length; i += 1) {
      const b = Number(value[i]);
      if (!Number.isInteger(b) || b < 0 || b > 255) {
        throw new RangeError(`invalid byte at ${field}[${i}]: ${String(value[i])}`);
      }
      out[i] = b;
    }
    return out;
  }
  throw new TypeError(`expected Uint8Array, Buffer, or number[] for ${field}`);
}

function encodeBorshType(type: IdlArgType, value: unknown, field: string): Buffer {
  if (typeof type === "string") {
    switch (type) {
      case "bool": {
        if (typeof value !== "boolean") {
          throw new TypeError(`expected boolean for ${field}`);
        }
        return Buffer.from([value ? 1 : 0]);
      }
      case "u8":
        return encodeUnsignedInt(value, 1, field);
      case "u16":
        return encodeUnsignedInt(value, 2, field);
      case "u32":
        return encodeUnsignedInt(value, 4, field);
      case "u64":
        return encodeUnsignedInt(value, 8, field);
      case "u128":
        return encodeUnsignedInt(value, 16, field);
      case "i8":
        return encodeSignedInt(value, 1, field);
      case "i16":
        return encodeSignedInt(value, 2, field);
      case "i32":
        return encodeSignedInt(value, 4, field);
      case "i64":
        return encodeSignedInt(value, 8, field);
      case "i128":
        return encodeSignedInt(value, 16, field);
      case "pubkey":
      case "publicKey":
        return asSolanaPublicKey(value as SolanaPublicKeyInput).toBuffer();
      case "bytes": {
        const bytes = toByteBuffer(value, field);
        const len = Buffer.alloc(4);
        len.writeUInt32LE(bytes.length, 0);
        return Buffer.concat([len, bytes]);
      }
      case "string": {
        if (typeof value !== "string") {
          throw new TypeError(`expected string for ${field}`);
        }
        const utf8 = Buffer.from(value, "utf8");
        const len = Buffer.alloc(4);
        len.writeUInt32LE(utf8.length, 0);
        return Buffer.concat([len, utf8]);
      }
      default:
        throw new Error(`unsupported Anchor IDL primitive type '${type}' for ${field}`);
    }
  }

  if ("array" in type) {
    const [elemType, expectedLen] = type.array;
    if (elemType === "u8") {
      const bytes = toByteBuffer(value, field);
      if (bytes.length !== expectedLen) {
        throw new RangeError(
          `expected ${expectedLen} bytes for ${field}, got ${bytes.length}`,
        );
      }
      return bytes;
    }
    if (!Array.isArray(value) || value.length !== expectedLen) {
      throw new RangeError(
        `expected array of length ${expectedLen} for ${field}`,
      );
    }
    return Buffer.concat(
      value.map((item, i) => encodeBorshType(elemType, item, `${field}[${i}]`)),
    );
  }

  if ("vec" in type) {
    if (type.vec === "u8") {
      return encodeBorshType("bytes", value, field);
    }
    if (!Array.isArray(value)) {
      throw new TypeError(`expected array for vec field ${field}`);
    }
    const len = Buffer.alloc(4);
    len.writeUInt32LE(value.length, 0);
    return Buffer.concat([
      len,
      ...value.map((item, i) => encodeBorshType(type.vec, item, `${field}[${i}]`)),
    ]);
  }

  if ("option" in type || "coption" in type) {
    const inner = "option" in type ? type.option : type.coption;
    const isCoption = "coption" in type;
    if (value === null || value === undefined) {
      return Buffer.alloc(isCoption ? 4 : 1);
    }
    const tag = isCoption ? Buffer.from([1, 0, 0, 0]) : Buffer.from([1]);
    return Buffer.concat([tag, encodeBorshType(inner, value, field)]);
  }

  throw new Error(`unsupported Anchor IDL composite type for ${field}`);
}

function encodeShillbotInstructionData(
  definition: IdlInstructionDef,
  args: Readonly<Record<string, unknown>>,
): Buffer {
  const parts: Buffer[] = [Buffer.from(definition.discriminator)];
  for (const arg of definition.args) {
    parts.push(encodeBorshType(arg.type, args[arg.name], `${definition.name}.${arg.name}`));
  }
  return Buffer.concat(parts);
}

export function shillbotInstructionDiscriminator(name: string): Buffer {
  const definition = SHILLBOT_INSTRUCTIONS.find(
    (instruction) => instruction.name === name,
  );
  if (!definition) throw new Error(`unknown Shillbot instruction: ${name}`);
  return Buffer.from(definition.discriminator);
}

function flattenAccounts(items: readonly IdlAccountItem[]): IdlAccountItem[] {
  return items.flatMap((item) =>
    item.accounts ? flattenAccounts(item.accounts) : [item],
  );
}

/**
 * Encode a Shillbot instruction using the generated IDL as the ABI authority.
 * Account order, signer/writable flags, discriminators, and argument encoding
 * therefore cannot drift independently in downstream clients.
 */
export function buildShillbotInstruction(
  request: BuildShillbotInstructionRequest,
): TransactionInstruction {
  const definition = SHILLBOT_INSTRUCTIONS.find(
    (instruction) => instruction.name === request.name,
  );
  if (!definition) {
    throw new Error(`unknown Shillbot instruction: ${request.name}`);
  }

  const accountDefinitions = flattenAccounts(definition.accounts);
  const knownAccounts = new Set(
    accountDefinitions.map((account) => account.name),
  );
  const unknownAccount = Object.keys(request.accounts).find(
    (name) => !knownAccounts.has(name),
  );
  if (unknownAccount) {
    throw new Error(
      `unknown account ${unknownAccount} for Shillbot instruction ${request.name}`,
    );
  }

  const expectedArguments = new Set(
    definition.args.map((argument) => argument.name),
  );
  const suppliedArguments = Object.keys(request.args ?? {});
  const unknownArgument = suppliedArguments.find(
    (name) => !expectedArguments.has(name),
  );
  if (unknownArgument) {
    throw new Error(
      `unknown argument ${unknownArgument} for Shillbot instruction ${request.name}`,
    );
  }
  const missingArgument = definition.args.find(
    (argument) => !(argument.name in (request.args ?? {})),
  );
  if (missingArgument) {
    throw new Error(
      `missing argument ${missingArgument.name} for Shillbot instruction ${request.name}`,
    );
  }

  const keys = accountDefinitions.map((account) => {
    const supplied = request.accounts[account.name];
    const value = supplied ?? account.address;
    if (!value) {
      throw new Error(
        `missing account ${account.name} for Shillbot instruction ${request.name}`,
      );
    }
    return {
      pubkey: asSolanaPublicKey(value),
      isSigner: account.signer === true,
      isWritable: account.writable === true,
    };
  });

  return createTransactionInstruction({
    programId: asSolanaPublicKey(SHILLBOT_IDL.address),
    keys,
    data: encodeShillbotInstructionData(definition, request.args ?? {}),
  }) as unknown as TransactionInstruction;
}

function u64(value: bigint): Buffer {
  const out = Buffer.alloc(8);
  out.writeBigUInt64LE(value);
  return out;
}

export function globalStatePda(): PublicKey {
  return findProgramAddressSync(
    [Buffer.from("shillbot_global")],
    SHILLBOT_IDL.address,
  )[0] as unknown as PublicKey;
}

export function taskPda(nonce: bigint, client: PublicKeyInput): PublicKey {
  return findProgramAddressSync(
    [Buffer.from("task"), u64(nonce), asSolanaPublicKey(client).toBuffer()],
    SHILLBOT_IDL.address,
  )[0] as unknown as PublicKey;
}

export function clientStatePda(client: PublicKeyInput): PublicKey {
  return findProgramAddressSync(
    [Buffer.from("client_state"), asSolanaPublicKey(client).toBuffer()],
    SHILLBOT_IDL.address,
  )[0] as unknown as PublicKey;
}

export function agentStatePda(agent: PublicKeyInput): PublicKey {
  return findProgramAddressSync(
    [Buffer.from("agent_state"), asSolanaPublicKey(agent).toBuffer()],
    SHILLBOT_IDL.address,
  )[0] as unknown as PublicKey;
}
