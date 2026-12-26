import { spawn } from "node:child_process";
import { createReadStream, openSync, readSync, closeSync, statSync } from "node:fs";
import { resolve } from "node:path";
import { createInterface } from "node:readline";
import { Transform } from "node:stream";
import { CliUsageError } from "./keyfile.js";

const ZSTD_MAGIC = Buffer.from([0x28, 0xb5, 0x2f, 0xfd]);
const STANDARD_AXIOMS = new Set(["propext", "Classical.choice", "Quot.sound"]);

/** Default maximum decompressed stream size (512 MiB) for local pre-upload checks (`SDK-16`). */
export const DEFAULT_MAX_EXPORT_DECOMPRESSED_BYTES = 512 * 1024 * 1024;
/** Default maximum single NDJSON line size (8 MiB) during local pre-upload checks (`SDK-16`). */
export const DEFAULT_MAX_EXPORT_LINE_BYTES = 8 * 1024 * 1024;
/** Default maximum total interned entries (`nameTable + constExprName + appExpr`) (`SDK-16`). */
export const DEFAULT_MAX_EXPORT_INTERNED_ENTRIES = 2_000_000;

export interface LocalExportCheckOptions {
  /** Whether disproof polarity (`Not SwarmVerifyTarget.statementProp`) is allowed. */
  allowsDisproof?: boolean;
  /** Override allowed axioms (defaults to standard Lean 4 axioms). */
  axiomAllowlist?: readonly string[];
  /** Override maximum decompressed byte cap (default `512 MiB`). */
  maxDecompressedBytes?: number;
  /** Override maximum single NDJSON line byte cap (default `8 MiB`). */
  maxLineBytes?: number;
  /** Override maximum total interned table entries (default `2_000_000`). */
  maxInternedEntries?: number;
}

export interface LocalExportCheckResult {
  ok: boolean;
  file: string;
  size_bytes: number;
  polarity?: "proof" | "disproof";
  has_target: boolean;
  has_guard: boolean;
  axioms: string[];
  disallowed_axioms: string[];
  errors: string[];
  warnings: string[];
  lines_scanned: number;
}

function validateDefHints(hints: unknown): string | undefined {
  if (hints === undefined || hints === null) return undefined;
  if (hints === "opaque" || hints === "abbrev") return undefined;
  if (typeof hints === "object" && !Array.isArray(hints)) {
    const rec = hints as Record<string, unknown>;
    const keys = Object.keys(rec);
    if (keys.length === 1) {
      if (keys[0] === "opaque" && rec.opaque === null) return undefined;
      if (keys[0] === "abbrev" && rec.abbrev === null) return undefined;
      if (
        keys[0] === "regular" &&
        typeof rec.regular === "number" &&
        Number.isInteger(rec.regular) &&
        rec.regular >= 0
      ) {
        return undefined;
      }
    }
  }
  return `malformed def.hints field ${JSON.stringify(hints)}: lean4export v3 expects "opaque", "abbrev", {"opaque":null}, {"abbrev":null}, or {"regular":<height>}`;
}

/**
 * Fast streaming pre-upload validator for Policy v5/v6/v7 `lean4export` `.ndjson.zst`
 * (or raw `.ndjson`) artifacts. Catches missing/mistyped `swarm_verify_guard`, missing
 * `SwarmVerifyTarget.statementProp`, disallowed axioms (`sorryAx`, `Lean.ofReduceBool`),
 * corrupt zstd framing, and malformed `def.hints` BEFORE burning a 1/5 daily large-upload slot.
 */
export async function validateLocalLeanExport(
  filePath: string,
  opts?: LocalExportCheckOptions,
): Promise<LocalExportCheckResult> {
  let stats;
  try {
    stats = statSync(filePath);
  } catch (err) {
    throw new CliUsageError(
      `Failed to stat export file ${filePath}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  if (!stats.isFile()) {
    throw new CliUsageError(`Export file ${filePath} is not a regular file.`);
  }
  if (stats.size <= 0) {
    throw new CliUsageError(`Export file ${filePath} is empty.`);
  }

  const magic = Buffer.alloc(4);
  const fd = openSync(filePath, "r");
  let bytesRead = 0;
  try {
    bytesRead = readSync(fd, magic, 0, 4, 0);
  } finally {
    closeSync(fd);
  }
  const isZstd = bytesRead === 4 && magic.equals(ZSTD_MAGIC);
  const looksZstName = filePath.toLowerCase().endsWith(".zst");
  const errors: string[] = [];
  const warnings: string[] = [];

  if (looksZstName && !isZstd) {
    errors.push(
      `File ${filePath} does not start with zstd magic bytes (28 b5 2f fd). Compress with \`zstd -T0 -o proof.ndjson.zst\`.`,
    );
    return {
      ok: false,
      file: filePath,
      size_bytes: stats.size,
      has_target: false,
      has_guard: false,
      axioms: [],
      disallowed_axioms: [],
      errors,
      warnings,
      lines_scanned: 0,
    };
  }

  const allowAxioms = new Set(opts?.axiomAllowlist ?? STANDARD_AXIOMS);
  const maxDecompressedBytes =
    opts?.maxDecompressedBytes ?? DEFAULT_MAX_EXPORT_DECOMPRESSED_BYTES;
  const maxLineBytes = opts?.maxLineBytes ?? DEFAULT_MAX_EXPORT_LINE_BYTES;
  const maxInternedEntries =
    opts?.maxInternedEntries ?? DEFAULT_MAX_EXPORT_INTERNED_ENTRIES;
  const nameTable = new Map<number, string>([[0, ""]]);
  const constExprName = new Map<number, { nameIdx: number; usLen: number }>();
  const appExpr = new Map<number, { fn: number; arg: number }>();

  let targetNameIdx: number | undefined;
  let notNameIdx: number | undefined;
  let guardNameIdx: number | undefined;

  let hasTargetDecl = false;
  let hasGuardThm = false;
  let guardTypeExpr: number | undefined;
  let guardLevelParamsLen = 0;
  let guardWasWrongKind: string | undefined;

  const axioms: string[] = [];
  const disallowedAxioms: string[] = [];
  let linesScanned = 0;
  let hintsErrorCount = 0;
  let decompressedBytes = 0;
  let currentLineBytes = 0;
  let streamLimitError: string | undefined;

  let child: ReturnType<typeof spawn> | undefined;
  let stderrText = "";
  let rawSourceStream: NodeJS.ReadableStream;

  if (isZstd) {
    child = spawn("zstd", ["-dc", "--", resolve(filePath)], { stdio: ["ignore", "pipe", "pipe"] });
    child.stderr?.on("data", (chunk: Buffer) => {
      if (stderrText.length < 1024) stderrText += chunk.toString("utf8");
    });
    rawSourceStream = child.stdout!;
  } else {
    warnings.push("File is uncompressed NDJSON; upload requires zstd compression (.ndjson.zst).");
    rawSourceStream = createReadStream(filePath);
  }

  const boundedStream = new Transform({
    transform(chunk: Buffer | string, _encoding, callback) {
      const buf = typeof chunk === "string" ? Buffer.from(chunk, "utf8") : chunk;
      decompressedBytes += buf.byteLength;
      if (decompressedBytes > maxDecompressedBytes) {
        streamLimitError = `Export decompressed stream exceeded maximum allowed ${maxDecompressedBytes} bytes`;
        callback();
        this.push(null);
        return;
      }
      for (let i = 0; i < buf.byteLength; i++) {
        if (buf[i] === 0x0a) {
          currentLineBytes = 0;
        } else {
          currentLineBytes += 1;
          if (currentLineBytes > maxLineBytes) {
            streamLimitError = `Export NDJSON line exceeded maximum allowed ${maxLineBytes} bytes`;
            callback();
            this.push(null);
            return;
          }
        }
      }
      callback(null, buf);
    },
  });
  rawSourceStream.pipe(boundedStream);

  const rl = createInterface({ input: boundedStream, crlfDelay: Infinity });
  const childExitPromise: Promise<{ code: number | null; signal?: NodeJS.Signals | null; error?: Error }> = child
    ? new Promise<{ code: number | null; signal?: NodeJS.Signals | null; error?: Error }>((resolveExit) => {
        child!.on("error", (error) => resolveExit({ code: null, error }));
        child!.on("close", (code, signal) => resolveExit({ code, signal }));
      })
    : Promise.resolve({ code: 0 });

  let terminatedEarly = false;
  try {
    for await (const rawLine of rl) {
      if (streamLimitError) {
        terminatedEarly = true;
        break;
      }
      const line = rawLine.trim();
      if (!line) continue;
      linesScanned += 1;

      let obj: Record<string, unknown>;
      try {
        obj = JSON.parse(line) as Record<string, unknown>;
      } catch (err) {
        errors.push(
          `Malformed JSON on NDJSON line ${linesScanned}: ${err instanceof Error ? err.message : String(err)}`,
        );
        if (errors.length >= 5) {
          terminatedEarly = true;
          break;
        }
        continue;
      }

      const checkInternedCap = (): boolean => {
        if (nameTable.size + constExprName.size + appExpr.size >= maxInternedEntries) {
          errors.push(
            `Export interned table exceeded maximum allowed ${maxInternedEntries} entries`,
          );
          terminatedEarly = true;
          return false;
        }
        return true;
      };

      // Interned name (`in`): {"in": idx, "str": {"pre": p, "str": s}} | {"in": idx, "num": {"pre": p, "i": n}}
      if (typeof obj.in === "number") {
        const idx = obj.in;
        let fullName: string | undefined;
        if (obj.str && typeof obj.str === "object") {
          const s = obj.str as { pre?: number; str?: string };
          const parent = nameTable.get(s.pre ?? 0) ?? "";
          fullName = parent ? `${parent}.${s.str ?? ""}` : String(s.str ?? "");
        } else if (obj.num && typeof obj.num === "object") {
          const n = obj.num as { pre?: number; i?: number };
          const parent = nameTable.get(n.pre ?? 0) ?? "";
          fullName = parent ? `${parent}.${String(n.i ?? 0)}` : String(n.i ?? 0);
        }
        if (fullName !== undefined) {
          if (!nameTable.has(idx) && !checkInternedCap()) break;
          nameTable.set(idx, fullName);
          if (fullName === "SwarmVerifyTarget.statementProp") targetNameIdx = idx;
          else if (fullName === "Not") notNameIdx = idx;
          else if (fullName === "swarm_verify_guard") guardNameIdx = idx;
        }
        continue;
      }

      // Interned expression (`ie`): track `const` and `app` nodes for guard type checking.
      if (typeof obj.ie === "number") {
        const idx = obj.ie;
        if (obj.const && typeof obj.const === "object") {
          const c = obj.const as { name?: number; us?: unknown[] };
          if (typeof c.name === "number") {
            if (!constExprName.has(idx) && !checkInternedCap()) break;
            constExprName.set(idx, {
              nameIdx: c.name,
              usLen: Array.isArray(c.us) ? c.us.length : 0,
            });
          }
        } else if (obj.app && typeof obj.app === "object") {
          const a = obj.app as { fn?: number; arg?: number };
          if (typeof a.fn === "number" && typeof a.arg === "number") {
            if (!appExpr.has(idx) && !checkInternedCap()) break;
            appExpr.set(idx, { fn: a.fn, arg: a.arg });
          }
        }
        continue;
      }

      // Declarations
      if (obj.axiom && typeof obj.axiom === "object") {
        const ax = obj.axiom as { name?: number };
        const name = typeof ax.name === "number" ? (nameTable.get(ax.name) ?? `#${ax.name}`) : "<unknown>";
        axioms.push(name);
        if (!allowAxioms.has(name)) {
          disallowedAxioms.push(name);
        }
        if (ax.name === guardNameIdx && guardNameIdx !== undefined) {
          guardWasWrongKind = "axiom";
        }
        continue;
      }

      if (obj.def && typeof obj.def === "object") {
        const def = obj.def as { name?: number; hints?: unknown };
        if (def.name === targetNameIdx && targetNameIdx !== undefined) {
          hasTargetDecl = true;
        }
        if (def.name === guardNameIdx && guardNameIdx !== undefined) {
          guardWasWrongKind = "def";
        }
        if (hintsErrorCount < 3) {
          const hintErr = validateDefHints(def.hints);
          if (hintErr) {
            hintsErrorCount += 1;
            const defName = typeof def.name === "number" ? (nameTable.get(def.name) ?? `#${def.name}`) : "<unknown>";
            errors.push(`Line ${linesScanned} (def ${defName}): ${hintErr}`);
          }
        }
        continue;
      }

      if (obj.thm && typeof obj.thm === "object") {
        const thm = obj.thm as { name?: number; type?: number; levelParams?: unknown[] };
        if (thm.name === guardNameIdx && guardNameIdx !== undefined) {
          hasGuardThm = true;
          guardTypeExpr = typeof thm.type === "number" ? thm.type : undefined;
          guardLevelParamsLen = Array.isArray(thm.levelParams) ? thm.levelParams.length : 0;
        }
        continue;
      }
    }
  } finally {
    if (streamLimitError) {
      errors.push(streamLimitError);
      terminatedEarly = true;
    }
    rl.close();
    if (terminatedEarly) {
      boundedStream.destroy();
      if (child) {
        child.stdout?.destroy();
        child.stderr?.destroy();
        if (child.exitCode === null && child.signalCode === null) {
          child.kill("SIGTERM");
        }
      } else if ("destroy" in rawSourceStream && typeof rawSourceStream.destroy === "function") {
        rawSourceStream.destroy();
      }
    }
  }

  const exit = await childExitPromise;
  if (exit.error) {
    throw new CliUsageError(
      `Failed to run \`zstd -dc\` for local export check: ${exit.error.message}. Install \`zstd\` or pass --skip-local-check.`,
    );
  }
  if (!terminatedEarly && exit.code !== 0) {
    errors.push(
      `zstd decompression failed (exit ${String(exit.code)})${stderrText.trim() ? `: ${stderrText.trim()}` : ""}`,
    );
  }

  if (disallowedAxioms.length > 0) {
    errors.push(
      `Export depends on disallowed axiom(s): [${disallowedAxioms.join(", ")}] (allowed: [${[...allowAxioms].join(", ")}]). Remove \`sorry\`, \`native_decide\`, or custom \`axiom\` declarations.`,
    );
  }

  if (!hasTargetDecl) {
    errors.push(
      `Export is missing definition \`SwarmVerifyTarget.statementProp\`. Ensure TargetStatement.lean ends with \`def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp\` and Check.lean imports TargetStatement.`,
    );
  }

  let polarity: "proof" | "disproof" | undefined;
  if (!hasGuardThm) {
    if (guardWasWrongKind) {
      errors.push(
        `\`swarm_verify_guard\` was exported as \`${guardWasWrongKind}\` instead of \`theorem\`. Declare \`theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof\` in Check.lean.`,
      );
    } else {
      errors.push(
        `Export is missing theorem \`swarm_verify_guard\`. Create Check.lean with \`import TargetStatement\`, \`import Solution\`, \`theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof\` and export via \`lake build Check && lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst\`.`,
      );
    }
  } else {
    if (guardLevelParamsLen > 0) {
      errors.push(
        `\`swarm_verify_guard\` must not have universe level parameters (found ${guardLevelParamsLen}).`,
      );
    }
    const positiveMatch =
      guardTypeExpr !== undefined &&
      targetNameIdx !== undefined &&
      constExprName.get(guardTypeExpr)?.nameIdx === targetNameIdx &&
      constExprName.get(guardTypeExpr)?.usLen === 0;

    let disproofMatch = false;
    if (!positiveMatch && guardTypeExpr !== undefined && targetNameIdx !== undefined && notNameIdx !== undefined) {
      const app = appExpr.get(guardTypeExpr);
      if (app) {
        const fnConst = constExprName.get(app.fn);
        const argConst = constExprName.get(app.arg);
        if (
          fnConst?.nameIdx === notNameIdx &&
          fnConst.usLen === 0 &&
          argConst?.nameIdx === targetNameIdx &&
          argConst.usLen === 0
        ) {
          disproofMatch = true;
        }
      }
    }

    if (positiveMatch) {
      polarity = "proof";
    } else if (disproofMatch) {
      polarity = "disproof";
      if (opts?.allowsDisproof === false) {
        errors.push(
          `Export proves \`¬ SwarmVerifyTarget.statementProp\` (disproof), but this task is positive-proof-only.`,
        );
      }
    } else {
      const resolvedHead =
        guardTypeExpr !== undefined && constExprName.has(guardTypeExpr)
          ? `const ${nameTable.get(constExprName.get(guardTypeExpr)!.nameIdx) ?? `#${constExprName.get(guardTypeExpr)!.nameIdx}`}`
          : `expr ${String(guardTypeExpr)}`;
      errors.push(
        `\`swarm_verify_guard\` has wrong type (${resolvedHead}) — expected \`SwarmVerifyTarget.statementProp\`${opts?.allowsDisproof ? " or `Not SwarmVerifyTarget.statementProp`" : ""}. Declare \`theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof\` in Check.lean (do NOT unfold or alias to the underlying theorem name directly).`,
      );
    }
  }

  return {
    ok: errors.length === 0,
    file: filePath,
    size_bytes: stats.size,
    ...(polarity ? { polarity } : {}),
    has_target: hasTargetDecl,
    has_guard: hasGuardThm,
    axioms,
    disallowed_axioms: disallowedAxioms,
    errors,
    warnings,
    lines_scanned: linesScanned,
  };
}
