import { SwarmClientError } from "../errors.js";

export interface RunToolsStep {
  /** Optional unique step ID (defaults to `step_<index>`). Referenced via `$steps.<id>.result.<path>`. */
  id?: string;
  /** Tool name (Swarm MCP tool, `"external_fetch"`, or `"mcp_call"`). */
  tool: string;
  /** Tool arguments (supports `$steps.<id>.result.<dot.path>` interpolation). */
  args?: Record<string, unknown>;
  /** Step IDs that must complete before this step runs. */
  depends_on?: readonly string[];
  /** Optional field projection applied to the step result (object or array of objects). */
  pick?: readonly string[];
  /** Optional exact-match key/value filter applied to array results. */
  filter?: Readonly<Record<string, string | number | boolean | null>>;
  /** Optional max array items retained after filtering. */
  limit?: number;
  /** Failure policy for this step (`"abort"` default, or `"continue"`). */
  on_error?: "abort" | "continue";
  /** Optional idempotency key forwarded to paid `external_fetch` / `mcp_call` calls. */
  idempotency_key?: string;
  /** Optional per-step micro-USDC ceiling for paid calls. */
  max_cost_micro_usdc?: number;
}

export interface RunToolsRequest {
  steps: readonly RunToolsStep[];
  /** Hard cumulative micro-USDC spend cap across all paid steps in this run (fail-closed default `0`). */
  max_total_micro_usdc?: number;
}

export interface RunToolsStepOutcome {
  readonly id: string;
  readonly tool: string;
  readonly ok: boolean;
  readonly result?: unknown;
  readonly error?: string;
  readonly cost_micro_usdc: number;
  readonly duration_ms: number;
  readonly skipped?: boolean;
}

export interface RunToolsResponse {
  readonly ok: boolean;
  readonly steps: readonly RunToolsStepOutcome[];
  readonly total_spent_micro_usdc: number;
  readonly fault_billed_micro_usdc: number;
  readonly aborted: boolean;
}

export interface RunToolsExecutionContext {
  /** Execute one resolved tool call; returns `{ result, cost_micro_usdc? }`. */
  invoke: (
    tool: string,
    args: Record<string, unknown>,
    meta: { idempotency_key?: string; max_cost_micro_usdc?: number },
  ) => Promise<{ result: unknown; cost_micro_usdc?: number }>;
  /** Returns `true` when `tool` is read-only (`false` requires `allowMutations`). */
  isReadOnly: (tool: string) => boolean;
  /** Returns `true` when `tool` can spend Prepaid USDC (`external_fetch` or `mcp_call`). */
  isPaidTool?: (tool: string) => boolean;
  /** Fail-closed default: `false` (mutations blocked unless opted in). */
  allowMutations?: boolean;
  /** Hard host micro-USDC cap (`--max-spend-usdc`, fail-closed default `0`). */
  hostMaxSpendMicroUsdc?: number;
}

const MAX_DAG_STEPS = 32;
const FORBIDDEN_PATH_KEYS = new Set(["__proto__", "constructor", "prototype"]);
const MAX_INTERPOLATED_STRING_BYTES = 262_144; // 256 KiB per string
const MAX_INTERPOLATED_TOTAL_BYTES = 1_048_576; // 1 MiB per step
const MAX_INTERPOLATED_NODES = 50_000;
const MAX_SANITIZE_DEPTH = 64;
const UTF8_ENCODER = new TextEncoder();
const STEP_REF_EXACT =
  /^\$steps\.([a-zA-Z0-9_-]+)\.result((?:\.[a-zA-Z0-9_.\[\]-]+|\[\d+\][a-zA-Z0-9_.\[\]-]*))?$/;
const STEP_REF_INLINE =
  /\$\{\$steps\.([a-zA-Z0-9_-]+)\.result((?:\.[a-zA-Z0-9_.\[\]-]+|\[\d+\][a-zA-Z0-9_.\[\]-]*))?\}/g;

function utf8ByteLength(str: string): number {
  return UTF8_ENCODER.encode(str).byteLength;
}

function splitDotPath(dotPath: string): string[] {
  return dotPath
    .replace(/\[(\d+)\]/g, ".$1")
    .split(".")
    .filter((p) => p.length > 0);
}

function assertSafeDotPath(dotPath?: string): void {
  if (!dotPath) return;
  for (const part of splitDotPath(dotPath)) {
    if (FORBIDDEN_PATH_KEYS.has(part)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.runTools",
        message: `Forbidden prototype path segment "${part}" in step interpolation`,
      });
    }
  }
}

function readDotPath(root: unknown, dotPath?: string): unknown {
  if (!dotPath) return root;
  const parts = splitDotPath(dotPath);
  let cur: unknown = root;
  for (const part of parts) {
    if (FORBIDDEN_PATH_KEYS.has(part)) return undefined;
    if (cur === null || cur === undefined) return undefined;
    if (Array.isArray(cur) && /^\d+$/.test(part)) {
      cur = cur[Number(part)];
      continue;
    }
    if (typeof cur === "object") {
      if (!Object.hasOwn(cur, part)) return undefined;
      cur = (cur as Record<string, unknown>)[part];
      continue;
    }
    return undefined;
  }
  return cur;
}

function sanitizeInterpolatedValue(
  value: unknown,
  seen: WeakSet<object> = new WeakSet(),
  nodeBudget: { count: number } = { count: 0 },
  depth = 0,
): unknown {
  if (depth > MAX_SANITIZE_DEPTH) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: `Step value exceeds maximum nesting depth (${MAX_SANITIZE_DEPTH})`,
    });
  }
  if (typeof value === "bigint") {
    return value.toString();
  }
  if (value === null || value === undefined || typeof value !== "object") {
    return value;
  }
  nodeBudget.count += 1;
  if (nodeBudget.count > MAX_INTERPOLATED_NODES) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: `Interpolated value exceeds maximum node count (${MAX_INTERPOLATED_NODES})`,
    });
  }
  if (seen.has(value)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: "Circular reference detected in interpolated step result",
    });
  }
  seen.add(value);
  try {
    if (Array.isArray(value)) {
      return value.map((item) => sanitizeInterpolatedValue(item, seen, nodeBudget, depth + 1));
    }
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(value as Record<string, unknown>)) {
      if (FORBIDDEN_PATH_KEYS.has(key)) {
        continue;
      }
      out[key] = sanitizeInterpolatedValue(
        (value as Record<string, unknown>)[key],
        seen,
        nodeBudget,
        depth + 1,
      );
    }
    return out;
  } finally {
    seen.delete(value);
  }
}

function safeSerializeValue(value: unknown): string {
  try {
    const json = JSON.stringify(value, (_key, v) =>
      typeof v === "bigint" ? v.toString() : v,
    );
    if (json === undefined) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.runTools",
        message: "Interpolated value is not JSON-serializable",
      });
    }
    return json;
  } catch (err) {
    if (err instanceof SwarmClientError) throw err;
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: `Interpolated value could not be serialized: ${err instanceof Error ? err.message : String(err)}`,
    });
  }
}

function estimateSerializedBytes(value: unknown): number {
  if (typeof value === "string") return utf8ByteLength(value);
  if (value === undefined || value === null) return 0;
  return utf8ByteLength(safeSerializeValue(value));
}

function parsePaymentSignedMicroUsdc(err: unknown): number {
  if (!err || typeof err !== "object" || !("payment_signed" in err)) {
    return 0;
  }
  const ps = (err as { payment_signed?: unknown }).payment_signed;
  if (ps === undefined) return 0;
  if (ps === null || typeof ps !== "object") return Number.MAX_SAFE_INTEGER;
  const raw = (ps as { amountMicroUsdc?: unknown }).amountMicroUsdc;
  if (raw === undefined) return Number.MAX_SAFE_INTEGER;
  if (typeof raw === "bigint") {
    return raw < 0n || raw > BigInt(Number.MAX_SAFE_INTEGER)
      ? Number.MAX_SAFE_INTEGER
      : Number(raw);
  }
  if (typeof raw === "number") {
    return !Number.isFinite(raw) || raw < 0 || raw > Number.MAX_SAFE_INTEGER
      ? Number.MAX_SAFE_INTEGER
      : Math.trunc(raw);
  }
  return Number.MAX_SAFE_INTEGER;
}

function resolveInterpolations(
  value: unknown,
  resultsById: ReadonlyMap<string, unknown>,
  budget: { totalBytes: number } = { totalBytes: 0 },
  depth = 0,
): unknown {
  if (depth > MAX_SANITIZE_DEPTH) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: `Step arguments exceed maximum nesting depth (${MAX_SANITIZE_DEPTH})`,
    });
  }
  if (typeof value === "bigint") {
    return value.toString();
  }
  if (typeof value === "string") {
    const exact = STEP_REF_EXACT.exec(value.trim());
    if (exact) {
      const stepId = exact[1]!;
      const dotPath = exact[2];
      assertSafeDotPath(dotPath);
      if (!resultsById.has(stepId)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Step reference "$steps.${stepId}.result" refers to an unknown or incomplete step (add "${stepId}" to depends_on).`,
        });
      }
      const rawResolved = readDotPath(resultsById.get(stepId), dotPath);
      const resolved = sanitizeInterpolatedValue(
        rawResolved,
        new WeakSet(),
        { count: 0 },
        depth,
      );
      const bytes = estimateSerializedBytes(resolved);
      if (typeof resolved === "string" && bytes > MAX_INTERPOLATED_STRING_BYTES) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Interpolated string (${bytes} bytes) exceeds ${MAX_INTERPOLATED_STRING_BYTES}-byte cap`,
        });
      }
      budget.totalBytes += bytes;
      if (budget.totalBytes > MAX_INTERPOLATED_TOTAL_BYTES) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Interpolated step arguments (${budget.totalBytes} bytes) exceed ${MAX_INTERPOLATED_TOTAL_BYTES}-byte cap`,
        });
      }
      return resolved;
    }
    if (value.includes("${$steps.")) {
      let outBytes = 0;
      let lastIndex = 0;
      let out = "";
      STEP_REF_INLINE.lastIndex = 0;
      let match: RegExpExecArray | null;
      while ((match = STEP_REF_INLINE.exec(value)) !== null) {
        const literal = value.slice(lastIndex, match.index);
        const literalBytes = utf8ByteLength(literal);
        outBytes += literalBytes;
        budget.totalBytes += literalBytes;
        if (outBytes > MAX_INTERPOLATED_STRING_BYTES) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.runTools",
            message: `Interpolated string exceeds ${MAX_INTERPOLATED_STRING_BYTES}-byte cap`,
          });
        }
        if (budget.totalBytes > MAX_INTERPOLATED_TOTAL_BYTES) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.runTools",
            message: `Interpolated step arguments exceed ${MAX_INTERPOLATED_TOTAL_BYTES}-byte cap`,
          });
        }
        out += literal;

        const stepId = match[1]!;
        const dotPath = match[2];
        assertSafeDotPath(dotPath);
        if (!resultsById.has(stepId)) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.runTools",
            message: `Step reference "$steps.${stepId}.result" refers to an unknown or incomplete step (add "${stepId}" to depends_on).`,
          });
        }
        const resolved = sanitizeInterpolatedValue(readDotPath(resultsById.get(stepId), dotPath));
        const piece =
          resolved === undefined || resolved === null
            ? ""
            : typeof resolved === "string"
              ? resolved
              : safeSerializeValue(resolved);
        const pieceBytes = utf8ByteLength(piece);
        outBytes += pieceBytes;
        budget.totalBytes += pieceBytes;
        if (outBytes > MAX_INTERPOLATED_STRING_BYTES) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.runTools",
            message: `Interpolated string exceeds ${MAX_INTERPOLATED_STRING_BYTES}-byte cap`,
          });
        }
        if (budget.totalBytes > MAX_INTERPOLATED_TOTAL_BYTES) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.runTools",
            message: `Interpolated step arguments exceed ${MAX_INTERPOLATED_TOTAL_BYTES}-byte cap`,
          });
        }
        out += piece;
        lastIndex = match.index + match[0].length;
      }
      const tail = value.slice(lastIndex);
      const tailBytes = utf8ByteLength(tail);
      outBytes += tailBytes;
      budget.totalBytes += tailBytes;
      if (outBytes > MAX_INTERPOLATED_STRING_BYTES) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Interpolated string exceeds ${MAX_INTERPOLATED_STRING_BYTES}-byte cap`,
        });
      }
      if (budget.totalBytes > MAX_INTERPOLATED_TOTAL_BYTES) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Interpolated step arguments exceed ${MAX_INTERPOLATED_TOTAL_BYTES}-byte cap`,
        });
      }
      return out + tail;
    }
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item) =>
      resolveInterpolations(item, resultsById, budget, depth + 1),
    );
  }
  if (value && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (FORBIDDEN_PATH_KEYS.has(k)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Forbidden argument key "${k}" in step arguments`,
        });
      }
      out[k] = resolveInterpolations(v, resultsById, budget, depth + 1);
    }
    return out;
  }
  return value;
}

function projectItem(item: unknown, pick?: readonly string[]): unknown {
  if (!pick || pick.length === 0 || !item || typeof item !== "object" || Array.isArray(item)) {
    return item;
  }
  const src = item as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  for (const field of pick) {
    if (splitDotPath(field).some((part) => FORBIDDEN_PATH_KEYS.has(part))) {
      continue;
    }
    const val = field.includes(".")
      ? readDotPath(src, field)
      : Object.hasOwn(src, field)
        ? src[field]
        : undefined;
    if (val !== undefined) out[field] = val;
  }
  return out;
}

function applyProjection(
  value: unknown,
  step: Pick<RunToolsStep, "pick" | "filter" | "limit">,
): unknown {
  let out = value;
  if (Array.isArray(out)) {
    if (step.filter && Object.keys(step.filter).length > 0) {
      const entries = Object.entries(step.filter);
      out = out.filter((row) => {
        if (!row || typeof row !== "object") return false;
        const rec = row as Record<string, unknown>;
        return entries.every(([k, expected]) => {
          if (splitDotPath(k).some((part) => FORBIDDEN_PATH_KEYS.has(part))) {
            return false;
          }
          const actual = k.includes(".")
            ? readDotPath(rec, k)
            : Object.hasOwn(rec, k)
              ? rec[k]
              : undefined;
          return actual === expected;
        });
      });
    }
    if (typeof step.limit === "number" && Number.isFinite(step.limit) && step.limit >= 0) {
      out = (out as unknown[]).slice(0, Math.trunc(step.limit));
    }
    if (step.pick && step.pick.length > 0) {
      out = (out as unknown[]).map((row) => projectItem(row, step.pick));
    }
    return sanitizeInterpolatedValue(out);
  }
  if (step.pick && step.pick.length > 0) {
    return sanitizeInterpolatedValue(projectItem(out, step.pick));
  }
  return sanitizeInterpolatedValue(out);
}

function defaultIsPaidTool(tool: string): boolean {
  return tool === "external_fetch" || tool === "mcp_call";
}

/**
 * Deterministic, zero-dependency declarative batch/chaining runner powering local `run_tools`.
 * Enforces acyclic `depends_on` topological levels, fail-closed `--max-spend-usdc` /
 * `max_total_micro_usdc` budget guards, fail-closed `--allow-mutations`, pure dot-path
 * `$steps.<id>.result.<path>` interpolation, and optional `pick`/`filter`/`limit` projections.
 */
export async function runTools(
  request: RunToolsRequest,
  ctx: RunToolsExecutionContext,
): Promise<RunToolsResponse> {
  if (!request || !Array.isArray(request.steps) || request.steps.length === 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: "steps must be a non-empty array of tool steps",
    });
  }
  if (request.steps.length > MAX_DAG_STEPS) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: `steps length ${request.steps.length} exceeds maximum of ${MAX_DAG_STEPS}`,
    });
  }

  const allowMutations = Boolean(ctx.allowMutations);
  const isPaidTool = ctx.isPaidTool ?? defaultIsPaidTool;
  const rawHostCap = ctx.hostMaxSpendMicroUsdc ?? 0;
  const hostCap =
    Number.isFinite(rawHostCap) && rawHostCap > 0 ? Math.trunc(rawHostCap) : 0;
  const reqCap =
    request.max_total_micro_usdc !== undefined
      ? Number.isFinite(request.max_total_micro_usdc) && request.max_total_micro_usdc >= 0
        ? Math.trunc(request.max_total_micro_usdc)
        : 0
      : hostCap;
  const effectiveBudgetCap = Math.min(hostCap, reqCap);

  // Normalize IDs and validate uniqueness + dependency existence + acyclicity upfront.
  const normalized = request.steps.map((step, idx) => {
    const id = (step.id?.trim() || `step_${idx + 1}`).trim();
    const tool = step.tool?.trim() ?? "";
    if (!tool) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.runTools",
        message: `Step "${id}" is missing a non-empty tool name`,
      });
    }
    return {
      ...step,
      id,
      tool,
      depends_on: (step.depends_on ?? []).map((d: string) => d.trim()).filter(Boolean),
    };
  });

  const byId = new Map<string, (typeof normalized)[number]>();
  for (const step of normalized) {
    if (byId.has(step.id)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.runTools",
        message: `Duplicate step id "${step.id}"`,
      });
    }
    byId.set(step.id, step);
  }
  for (const step of normalized) {
    for (const dep of step.depends_on) {
      if (!byId.has(dep)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Step "${step.id}" depends_on unknown step "${dep}"`,
        });
      }
      if (dep === step.id) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.runTools",
          message: `Step "${step.id}" cannot depend on itself`,
        });
      }
    }
  }

  // Topological sort into parallel wave layers.
  const inDegree = new Map<string, number>();
  const dependents = new Map<string, string[]>();
  for (const step of normalized) {
    inDegree.set(step.id, step.depends_on.length);
    for (const dep of step.depends_on) {
      const list = dependents.get(dep) ?? [];
      list.push(step.id);
      dependents.set(dep, list);
    }
  }
  const layers: Array<Array<(typeof normalized)[number]>> = [];
  let visitedCount = 0;
  let frontier = normalized.filter((s) => (inDegree.get(s.id) ?? 0) === 0);
  while (frontier.length > 0) {
    layers.push(frontier);
    visitedCount += frontier.length;
    const next: Array<(typeof normalized)[number]> = [];
    for (const step of frontier) {
      for (const childId of dependents.get(step.id) ?? []) {
        const deg = (inDegree.get(childId) ?? 1) - 1;
        inDegree.set(childId, deg);
        if (deg === 0) {
          next.push(byId.get(childId)!);
        }
      }
    }
    frontier = next;
  }
  if (visitedCount !== normalized.length) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.runTools",
      message: "Cyclic depends_on dependency graph detected in run_tools steps",
    });
  }

  const outcomesById = new Map<string, RunToolsStepOutcome>();
  const resultsById = new Map<string, unknown>();
  let totalSpent = 0;
  let aborted = false;

  for (const layer of layers) {
    if (aborted) {
      for (const step of layer) {
        outcomesById.set(step.id, {
          id: step.id,
          tool: step.tool,
          ok: false,
          skipped: true,
          error: "Skipped because an earlier step aborted",
          cost_micro_usdc: 0,
          duration_ms: 0,
        });
      }
      continue;
    }

    // Track synchronous per-layer spend reservations BEFORE any `await ctx.invoke(...)`
    // so parallel paid steps in the same DAG layer cannot concurrently pass the same
    // `effectiveBudgetCap - totalSpent` check and overspend the run budget.
    let layerReserved = 0;

    const layerResults = await Promise.all(
      layer.map(async (step): Promise<{ outcome: RunToolsStepOutcome; abortRun: boolean }> => {
        const started = Date.now();
        // Check if any upstream dependency failed.
        const failedDep = step.depends_on.find((depId: string) => !outcomesById.get(depId)?.ok);
        if (failedDep) {
          return {
            outcome: {
              id: step.id,
              tool: step.tool,
              ok: false,
              skipped: true,
              error: `Skipped because dependency "${failedDep}" failed`,
              cost_micro_usdc: 0,
              duration_ms: 0,
            },
            abortRun: step.on_error !== "continue",
          };
        }

        const paid = isPaidTool(step.tool);
        if (!paid && !ctx.isReadOnly(step.tool) && !allowMutations) {
          return {
            outcome: {
              id: step.id,
              tool: step.tool,
              ok: false,
              error: `Tool "${step.tool}" is mutating and blocked unless --allow-mutations is enabled.`,
              cost_micro_usdc: 0,
              duration_ms: Date.now() - started,
            },
            abortRun: step.on_error !== "continue",
          };
        }

        let resolvedArgs: Record<string, unknown>;
        try {
          const rawResolved = resolveInterpolations(step.args ?? {}, resultsById);
          if (!rawResolved || typeof rawResolved !== "object" || Array.isArray(rawResolved)) {
            throw new Error("Resolved args must be a JSON object");
          }
          resolvedArgs = rawResolved as Record<string, unknown>;
        } catch (err) {
          return {
            outcome: {
              id: step.id,
              tool: step.tool,
              ok: false,
              error: err instanceof Error ? err.message : String(err),
              cost_micro_usdc: 0,
              duration_ms: Date.now() - started,
            },
            abortRun: step.on_error !== "continue",
          };
        }

        let stepMaxCost = step.max_cost_micro_usdc;
        if (paid) {
          const remaining = effectiveBudgetCap - totalSpent - layerReserved;
          if (effectiveBudgetCap <= 0 || remaining <= 0) {
            return {
              outcome: {
                id: step.id,
                tool: step.tool,
                ok: false,
                error: `Paid tool "${step.tool}" blocked by fail-closed spend cap (remaining budget: ${Math.max(0, remaining)} micro-USDC; pass --max-spend-usdc <N>).`,
                cost_micro_usdc: 0,
                duration_ms: Date.now() - started,
              },
              abortRun: step.on_error !== "continue",
            };
          }
          const rawRequestedCap =
            stepMaxCost ??
            (typeof resolvedArgs.max_cost_micro_usdc === "number"
              ? resolvedArgs.max_cost_micro_usdc
              : Math.min(remaining, 10_000));
          if (!Number.isFinite(rawRequestedCap) || Math.trunc(rawRequestedCap) <= 0) {
            return {
              outcome: {
                id: step.id,
                tool: step.tool,
                ok: false,
                error: `Step "${step.id}" has invalid max_cost_micro_usdc (${String(rawRequestedCap)}); must be a positive integer.`,
                cost_micro_usdc: 0,
                duration_ms: Date.now() - started,
              },
              abortRun: step.on_error !== "continue",
            };
          }
          const requestedCap = Math.trunc(rawRequestedCap);
          if (requestedCap > remaining) {
            return {
              outcome: {
                id: step.id,
                tool: step.tool,
                ok: false,
                error: `Step "${step.id}" max_cost_micro_usdc (${requestedCap}) exceeds remaining run budget (${remaining} micro-USDC).`,
                cost_micro_usdc: 0,
                duration_ms: Date.now() - started,
              },
              abortRun: step.on_error !== "continue",
            };
          }
          // Reserve synchronously BEFORE yielding at `await ctx.invoke(...)`.
          layerReserved += requestedCap;
          stepMaxCost = requestedCap;
        }

        let knownCost: number | undefined;
        try {
          const invoked = await ctx.invoke(step.tool, resolvedArgs, {
            idempotency_key: step.idempotency_key,
            max_cost_micro_usdc: stepMaxCost,
          });
          const rawActualCost = invoked.cost_micro_usdc;
          knownCost =
            typeof rawActualCost === "number" && Number.isFinite(rawActualCost) && rawActualCost >= 0
              ? Math.trunc(rawActualCost)
              : paid
                ? Math.max(0, Math.trunc(stepMaxCost ?? 0))
                : 0;
          const projected = applyProjection(invoked.result, step);
          return {
            outcome: {
              id: step.id,
              tool: step.tool,
              ok: true,
              result: projected,
              cost_micro_usdc: knownCost,
              duration_ms: Date.now() - started,
            },
            abortRun: false,
          };
        } catch (err) {
          // Fail-closed spend accounting: if a paid invocation threw (e.g., network drop
          // after inline-402 signing or server settlement, or projection failure after invoke
          // returned), count max(known/reserved cap, signed payment amount) toward totalSpent
          // so later layers cannot exceed `effectiveBudgetCap` or omit the +1,500 surcharge.
          const baseFailedCost =
            knownCost !== undefined
              ? knownCost
              : paid
                ? Math.max(0, Math.trunc(stepMaxCost ?? 0))
                : 0;
          const signedOnErr = parsePaymentSignedMicroUsdc(err);
          const failedCost = Math.max(baseFailedCost, signedOnErr);
          return {
            outcome: {
              id: step.id,
              tool: step.tool,
              ok: false,
              error: err instanceof Error ? err.message : String(err),
              cost_micro_usdc: failedCost,
              duration_ms: Date.now() - started,
            },
            abortRun: step.on_error !== "continue",
          };
        }
      }),
    );

    for (const { outcome, abortRun } of layerResults) {
      outcomesById.set(outcome.id, outcome);
      totalSpent = Math.min(Number.MAX_SAFE_INTEGER, totalSpent + outcome.cost_micro_usdc);
      if (outcome.ok) {
        resultsById.set(outcome.id, outcome.result);
      }
      if (abortRun) {
        aborted = true;
      }
    }
  }

  const ordered = normalized.map((s) => outcomesById.get(s.id)!);
  return {
    ok: !aborted && ordered.every((o) => o.ok),
    steps: ordered,
    total_spent_micro_usdc: totalSpent,
    fault_billed_micro_usdc: 0,
    aborted,
  };
}
