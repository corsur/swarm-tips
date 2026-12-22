/**
 * OpenAPI 3.1 strict contract-validated `fetch` mock helper for `@swarm-tips/client`
 * and downstream frontend Vitest suites.
 *
 * Pure-HTTP / zero-Web3: validates BOTH outbound requests (route, query params,
 * JSON body) AND mocked responses (2xx + canonical error envelopes) against the
 * canonical `openapi.merged.json` (JSON Schema 2020-12) using `ajv/dist/2020`.
 */

import Ajv2020Import from "ajv/dist/2020.js";
import type { ValidateFunction } from "ajv";
import type { FetchLike } from "../http.js";

type AjvCtor = new (opts?: Record<string, unknown>) => {
  addSchema(schema: Record<string, unknown>, key?: string): unknown;
  compile(schema: Record<string, unknown>): ValidateFunction;
};

const Ajv2020: AjvCtor =
  ((Ajv2020Import as unknown as { default?: AjvCtor; Ajv2020?: AjvCtor }).Ajv2020 ??
    (Ajv2020Import as unknown as { default?: AjvCtor }).default ??
    (Ajv2020Import as unknown as AjvCtor));

export interface OpenApiParameter {
  name: string;
  in: "query" | "path" | "header" | "cookie" | string;
  required?: boolean;
  schema?: Record<string, unknown>;
}

export interface OpenApiOperation {
  operationId?: string;
  parameters?: OpenApiParameter[];
  requestBody?: {
    required?: boolean;
    content?: Record<string, { schema?: Record<string, unknown> }>;
  };
  responses?: Record<
    string,
    {
      description?: string;
      content?: Record<string, { schema?: Record<string, unknown> }>;
    }
  >;
}

export interface OpenApiDocument {
  openapi: string;
  info?: { title?: string; version?: string };
  paths: Record<string, Record<string, OpenApiOperation>>;
  components?: {
    schemas?: Record<string, Record<string, unknown>>;
  };
}

export interface MockRouteContext {
  method: string;
  url: URL;
  pathname: string;
  pathParams: Record<string, string>;
  query: URLSearchParams;
  headers: Headers;
  body: unknown;
  rawBody: string | undefined;
}

export interface MockRouteResponse {
  status?: number;
  headers?: Record<string, string>;
  body?: unknown;
}

export type MockRouteHandler =
  | MockRouteResponse
  | ((ctx: MockRouteContext) => MockRouteResponse | Promise<MockRouteResponse>);

export interface OpenApiMockOptions {
  /**
   * Enforce `additionalProperties: false` on object schemas that don't declare
   * an explicit `additionalProperties` rule (catches typo/drifted keys like
   * `batch_rpm` vs `batch_per_min`). Defaults to `true`.
   */
  strictAdditionalProperties?: boolean;
  /**
   * Allow calling paths not declared in `spec.paths`. Defaults to `false`.
   */
  allowUndocumented?: boolean;
}

export interface RecordedMockCall {
  method: string;
  url: string;
  pathname: string;
  headers: Record<string, string>;
  body: unknown;
  status: number;
}

export interface OpenApiMockFetch extends FetchLike {
  readonly calls: RecordedMockCall[];
}

export class OpenApiContractError extends Error {
  readonly direction: "request" | "response" | "route";
  readonly method: string;
  readonly pathname: string;
  readonly details: string[];

  constructor(params: {
    direction: "request" | "response" | "route";
    method: string;
    pathname: string;
    message: string;
    details?: string[];
  }) {
    const detailSuffix =
      params.details && params.details.length > 0
        ? `\n  - ${params.details.join("\n  - ")}`
        : "";
    super(`[OpenAPI ${params.direction}] ${params.method} ${params.pathname}: ${params.message}${detailSuffix}`);
    this.name = "OpenApiContractError";
    this.direction = params.direction;
    this.method = params.method;
    this.pathname = params.pathname;
    this.details = params.details ?? [];
  }
}

interface CompiledPathEntry {
  template: string;
  segments: string[];
  isStatic: boolean;
  methods: Record<string, OpenApiOperation>;
}

interface CompiledSpec {
  ajv: InstanceType<AjvCtor>;
  paths: CompiledPathEntry[];
  validators: Map<string, ValidateFunction>;
  componentsRoot: Record<string, Record<string, unknown>>;
}

const SPEC_CACHE_STRICT = new WeakMap<OpenApiDocument, CompiledSpec>();
const SPEC_CACHE_LOOSE = new WeakMap<OpenApiDocument, CompiledSpec>();

const ROOT_SCHEMA_ID = "https://swarm.tips/openapi.merged.json";

function hardenSchema(node: unknown, strictObjects: boolean): unknown {
  if (Array.isArray(node)) {
    return node.map((item) => hardenSchema(item, strictObjects));
  }
  if (!node || typeof node !== "object") {
    return node;
  }
  const src = node as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(src)) {
    if (k === "$ref" && typeof v === "string" && v.startsWith("#/")) {
      out[k] = `${ROOT_SCHEMA_ID}${v}`;
    } else {
      out[k] = hardenSchema(v, strictObjects);
    }
  }
  if (
    strictObjects &&
    out.properties &&
    typeof out.properties === "object" &&
    out.additionalProperties === undefined
  ) {
    out.additionalProperties = false;
  }
  return out;
}

function getCompiledSpec(spec: OpenApiDocument, strictAdditionalProperties: boolean): CompiledSpec {
  const cache = strictAdditionalProperties ? SPEC_CACHE_STRICT : SPEC_CACHE_LOOSE;
  const cached = cache.get(spec);
  if (cached) return cached;

  const ajv = new Ajv2020({
    allErrors: true,
    strict: false,
    validateFormats: false,
  });

  const hardenedSchemas: Record<string, Record<string, unknown>> = {};
  for (const [name, schema] of Object.entries(spec.components?.schemas ?? {})) {
    hardenedSchemas[name] = hardenSchema(schema, strictAdditionalProperties) as Record<
      string,
      unknown
    >;
  }
  ajv.addSchema(
    {
      $id: ROOT_SCHEMA_ID,
      components: { schemas: hardenedSchemas },
    },
    ROOT_SCHEMA_ID,
  );

  const paths: CompiledPathEntry[] = Object.entries(spec.paths ?? {}).map(
    ([template, methods]) => {
      const segments = template.split("/").filter(Boolean);
      const isStatic = segments.every((s) => !(s.startsWith("{") && s.endsWith("}")));
      return { template, segments, isStatic, methods };
    },
  );
  // Match exact static routes before parameterized `{id}` templates.
  paths.sort((a, b) => Number(b.isStatic) - Number(a.isStatic));

  const compiled: CompiledSpec = {
    ajv,
    paths,
    validators: new Map(),
    componentsRoot: hardenedSchemas,
  };
  cache.set(spec, compiled);
  return compiled;
}

function matchPathTemplate(
  templateSegments: string[],
  actualSegments: string[],
): Record<string, string> | null {
  if (templateSegments.length !== actualSegments.length) return null;
  const params: Record<string, string> = {};
  for (let i = 0; i < templateSegments.length; i++) {
    const tpl = templateSegments[i];
    const actual = actualSegments[i];
    if (tpl.startsWith("{") && tpl.endsWith("}")) {
      params[tpl.slice(1, -1)] = decodeURIComponent(actual);
    } else if (tpl !== actual) {
      return null;
    }
  }
  return params;
}

function formatAjvErrors(validator: ValidateFunction): string[] {
  return (validator.errors ?? []).map((err) => {
    const loc = err.instancePath || "/";
    const extra = err.params ? ` (${JSON.stringify(err.params)})` : "";
    return `${loc}: ${err.message ?? "schema violation"}${extra}`;
  });
}

function compileCachedSchema(
  compiled: CompiledSpec,
  cacheKey: string,
  rawSchema: Record<string, unknown>,
  strictObjects: boolean,
): ValidateFunction {
  const existing = compiled.validators.get(cacheKey);
  if (existing) return existing;
  const hardened = hardenSchema(rawSchema, strictObjects) as Record<string, unknown>;
  const fn = compiled.ajv.compile(hardened);
  compiled.validators.set(cacheKey, fn);
  return fn;
}

function validateQueryParam(param: OpenApiParameter, rawValue: string): string | null {
  const schema = param.schema;
  if (!schema) return null;
  const types = Array.isArray(schema.type) ? schema.type : schema.type ? [schema.type] : [];
  if (types.includes("integer") && !/^-?\d+$/.test(rawValue)) {
    return `query param '${param.name}' expected integer, got ${JSON.stringify(rawValue)}`;
  }
  if (types.includes("number") && !Number.isFinite(Number(rawValue))) {
    return `query param '${param.name}' expected number, got ${JSON.stringify(rawValue)}`;
  }
  if (types.includes("boolean") && rawValue !== "true" && rawValue !== "false") {
    return `query param '${param.name}' expected boolean, got ${JSON.stringify(rawValue)}`;
  }
  if (Array.isArray(schema.enum) && !schema.enum.includes(rawValue)) {
    return `query param '${param.name}' must be one of ${JSON.stringify(schema.enum)}, got ${JSON.stringify(rawValue)}`;
  }
  return null;
}

function validateCanonicalErrorEnvelope(body: unknown): string[] {
  if (!body || typeof body !== "object" || Array.isArray(body)) {
    return ["error response body must be a JSON object"];
  }
  const obj = body as Record<string, unknown>;
  const errors: string[] = [];
  if (typeof obj.error !== "string" && typeof obj.message !== "string") {
    errors.push("canonical error envelope requires string `error` or `message`");
  }
  if (obj.retryable !== undefined && typeof obj.retryable !== "boolean") {
    errors.push("`retryable` must be boolean when present");
  }
  if (obj.recovery !== undefined && typeof obj.recovery !== "string") {
    errors.push("`recovery` must be string when present");
  }
  if (obj.request_id !== undefined && typeof obj.request_id !== "string") {
    errors.push("`request_id` must be string when present");
  }
  return errors;
}

/**
 * Validate any JSON payload directly against an OpenAPI 3.1 schema (or `$ref`
 * like `"#/components/schemas/CodeModeTierQuota"`). Throws `OpenApiContractError`
 * on mismatch.
 */
export function validateOpenApiPayload(
  spec: OpenApiDocument,
  schemaOrRef: string | Record<string, unknown>,
  payload: unknown,
  options: Pick<OpenApiMockOptions, "strictAdditionalProperties"> = {},
): void {
  const strict = options.strictAdditionalProperties ?? true;
  const compiled = getCompiledSpec(spec, strict);
  const schemaObj =
    typeof schemaOrRef === "string" ? { $ref: schemaOrRef } : schemaOrRef;
  const key =
    typeof schemaOrRef === "string"
      ? `ref:${schemaOrRef}`
      : `inline:${JSON.stringify(schemaOrRef)}`;
  const validate = compileCachedSchema(compiled, key, schemaObj, strict);
  if (!validate(payload)) {
    throw new OpenApiContractError({
      direction: "response",
      method: "SCHEMA",
      pathname: typeof schemaOrRef === "string" ? schemaOrRef : "<inline>",
      message: "payload failed OpenAPI 3.1 schema validation",
      details: formatAjvErrors(validate),
    });
  }
}

function resolveSchemaNode(
  spec: OpenApiDocument,
  schema: Record<string, unknown>,
): Record<string, unknown> {
  if (typeof schema.$ref === "string" && schema.$ref.startsWith("#/components/schemas/")) {
    const name = schema.$ref.slice("#/components/schemas/".length);
    return spec.components?.schemas?.[name] ?? schema;
  }
  return schema;
}

function schemaAllowsNull(spec: OpenApiDocument, rawSchema: Record<string, unknown>): boolean {
  const schema = resolveSchemaNode(spec, rawSchema);
  if (schema.type === "null") return true;
  if (Array.isArray(schema.type) && schema.type.includes("null")) return true;
  if (schema.nullable === true) return true;
  for (const branchKey of ["oneOf", "anyOf"] as const) {
    const branches = schema[branchKey];
    if (
      Array.isArray(branches) &&
      branches.some(
        (b) => b && typeof b === "object" && schemaAllowsNull(spec, b as Record<string, unknown>),
      )
    ) {
      return true;
    }
  }
  return false;
}

/**
 * Deep-clone `fixture` and set every property whose OpenAPI 3.1 schema permits
 * `null` (`["T", "null"]` or `oneOf`/`anyOf` containing `null`) to `null`.
 * Ideal for regression-testing nullable fields (e.g. `proof_url: null`).
 */
export function nullifyNullable<T>(
  spec: OpenApiDocument,
  schemaOrRef: string | Record<string, unknown>,
  fixture: T,
): T {
  const rootSchema =
    typeof schemaOrRef === "string" ? { $ref: schemaOrRef } : schemaOrRef;

  function apply(value: unknown, rawSchema: Record<string, unknown>): unknown {
    const schema = resolveSchemaNode(spec, rawSchema);
    if (Array.isArray(value) && schema.items && typeof schema.items === "object") {
      return value.map((item) => apply(item, schema.items as Record<string, unknown>));
    }
    if (value && typeof value === "object" && !Array.isArray(value)) {
      const obj = value as Record<string, unknown>;
      const props = (schema.properties ?? {}) as Record<string, Record<string, unknown>>;
      const out: Record<string, unknown> = { ...obj };
      for (const [propName, propSchema] of Object.entries(props)) {
        if (schemaAllowsNull(spec, propSchema)) {
          out[propName] = null;
        } else if (propName in obj) {
          out[propName] = apply(obj[propName], propSchema);
        }
      }
      return out;
    }
    return value;
  }

  return apply(structuredClone(fixture), rootSchema) as T;
}

/**
 * Create a contract-enforcing `FetchLike` mock backed by `openapi.merged.json`.
 *
 * Route keys use `"METHOD /path/{param}"` (for example `"GET /client/pending-approval"`
 * or `"POST /tasks/{task_id}/approve"`). Every request AND mocked response is validated
 * against the compiled OpenAPI 3.1 schema; mismatches throw `OpenApiContractError`.
 */
export function createOpenApiMockFetch(
  spec: OpenApiDocument,
  routes: Record<string, MockRouteHandler>,
  options: OpenApiMockOptions = {},
): OpenApiMockFetch {
  const strict = options.strictAdditionalProperties ?? true;
  const allowUndocumented = options.allowUndocumented ?? false;
  const compiled = getCompiledSpec(spec, strict);
  const calls: RecordedMockCall[] = [];

  const parsedRoutes = Object.entries(routes).map(([key, handler]) => {
    const spaceIdx = key.indexOf(" ");
    if (spaceIdx <= 0) {
      throw new Error(`Invalid route key "${key}" — expected "METHOD /path"`);
    }
    const method = key.slice(0, spaceIdx).toUpperCase();
    const template = key.slice(spaceIdx + 1).trim();
    const segments = template.split("/").filter(Boolean);
    const isStatic = segments.every((s) => !(s.startsWith("{") && s.endsWith("}")));
    return { method, template, segments, isStatic, handler };
  });
  parsedRoutes.sort((a, b) => Number(b.isStatic) - Number(a.isStatic));

  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const rawUrl =
      typeof input === "string"
        ? input
        : input instanceof URL
          ? input.toString()
          : input.url;
    const url = new URL(rawUrl, "https://mock.swarm.tips");
    const method = (
      init?.method ??
      (typeof input === "object" && "method" in input ? input.method : undefined) ??
      "GET"
    ).toUpperCase();
    const actualSegments = url.pathname.split("/").filter(Boolean);

    // 1. Resolve OpenAPI operation.
    let matchedSpec: { template: string; op: OpenApiOperation; params: Record<string, string> } | null =
      null;
    for (const entry of compiled.paths) {
      const params = matchPathTemplate(entry.segments, actualSegments);
      if (params) {
        const op = entry.methods[method.toLowerCase()];
        if (op) {
          matchedSpec = { template: entry.template, op, params };
          break;
        }
      }
    }
    if (!matchedSpec && !allowUndocumented) {
      throw new OpenApiContractError({
        direction: "route",
        method,
        pathname: url.pathname,
        message: "route is not documented in OpenAPI spec",
      });
    }

    // 2. Parse outbound request headers & JSON body.
    const headers = new Headers(init?.headers);
    const rawBody = typeof init?.body === "string" ? init.body : undefined;
    let parsedBody: unknown = undefined;
    if (rawBody !== undefined && rawBody.length > 0) {
      try {
        parsedBody = JSON.parse(rawBody);
      } catch {
        parsedBody = rawBody;
      }
    }

    // 3. Validate outbound query params & JSON request body against OpenAPI spec.
    if (matchedSpec) {
      const paramErrors: string[] = [];
      for (const param of matchedSpec.op.parameters ?? []) {
        if (param.in !== "query") continue;
        const val = url.searchParams.get(param.name);
        if (val === null) {
          if (param.required) {
            paramErrors.push(`missing required query param '${param.name}'`);
          }
        } else {
          const err = validateQueryParam(param, val);
          if (err) paramErrors.push(err);
        }
      }
      if (paramErrors.length > 0) {
        throw new OpenApiContractError({
          direction: "request",
          method,
          pathname: url.pathname,
          message: "query parameters failed OpenAPI 3.1 validation",
          details: paramErrors,
        });
      }

      const reqSchema = matchedSpec.op.requestBody?.content?.["application/json"]?.schema;
      if (reqSchema) {
        if (parsedBody === undefined) {
          if (matchedSpec.op.requestBody?.required) {
            throw new OpenApiContractError({
              direction: "request",
              method,
              pathname: url.pathname,
              message: "missing required JSON request body",
            });
          }
        } else {
          const validateReq = compileCachedSchema(
            compiled,
            `req:${method}:${matchedSpec.template}`,
            reqSchema,
            strict,
          );
          if (!validateReq(parsedBody)) {
            throw new OpenApiContractError({
              direction: "request",
              method,
              pathname: url.pathname,
              message: "request body failed OpenAPI 3.1 validation",
              details: formatAjvErrors(validateReq),
            });
          }
        }
      }
    }

    // 4. Match mock handler.
    let matchedHandler: { handler: MockRouteHandler; params: Record<string, string> } | null = null;
    for (const r of parsedRoutes) {
      if (r.method !== method) continue;
      const params = matchPathTemplate(r.segments, actualSegments);
      if (params) {
        matchedHandler = { handler: r.handler, params };
        break;
      }
    }
    if (!matchedHandler) {
      throw new OpenApiContractError({
        direction: "route",
        method,
        pathname: url.pathname,
        message: `no mock route handler registered for ${method} ${url.pathname}`,
      });
    }

    const ctx: MockRouteContext = {
      method,
      url,
      pathname: url.pathname,
      pathParams: matchedHandler.params,
      query: url.searchParams,
      headers,
      body: parsedBody,
      rawBody,
    };
    const mockRes =
      typeof matchedHandler.handler === "function"
        ? await matchedHandler.handler(ctx)
        : matchedHandler.handler;
    const status = mockRes.status ?? 200;

    // 5. Validate mocked response against OpenAPI 3.1 response schema or canonical error envelope.
    if (matchedSpec && mockRes.body !== undefined) {
      const responses = matchedSpec.op.responses ?? {};
      const statusKey = String(status);
      const classKey = `${Math.floor(status / 100)}XX`;
      const respSpec = responses[statusKey] ?? responses[classKey] ?? responses.default;
      const respSchema = respSpec?.content?.["application/json"]?.schema;
      if (respSchema) {
        const validateResp = compileCachedSchema(
          compiled,
          `res:${method}:${matchedSpec.template}:${statusKey}`,
          respSchema,
          strict,
        );
        if (!validateResp(mockRes.body)) {
          throw new OpenApiContractError({
            direction: "response",
            method,
            pathname: url.pathname,
            message: `mocked HTTP ${status} response failed OpenAPI 3.1 validation`,
            details: formatAjvErrors(validateResp),
          });
        }
      } else if (status >= 400) {
        const envErrors = validateCanonicalErrorEnvelope(mockRes.body);
        if (envErrors.length > 0) {
          throw new OpenApiContractError({
            direction: "response",
            method,
            pathname: url.pathname,
            message: `mocked HTTP ${status} error failed canonical error envelope validation`,
            details: envErrors,
          });
        }
      }
    }

    const headerRecord: Record<string, string> = {};
    headers.forEach((v, k) => {
      headerRecord[k] = v;
    });
    calls.push({
      method,
      url: url.toString(),
      pathname: url.pathname,
      headers: headerRecord,
      body: parsedBody,
      status,
    });

    const respHeaders: Record<string, string> = {
      ...(mockRes.body !== undefined ? { "Content-Type": "application/json" } : {}),
      ...mockRes.headers,
    };
    const bodyText =
      mockRes.body === undefined
        ? null
        : typeof mockRes.body === "string"
          ? mockRes.body
          : JSON.stringify(mockRes.body);
    return new Response(bodyText, { status, headers: respHeaders });
  }) as OpenApiMockFetch;

  Object.defineProperty(fetchImpl, "calls", {
    value: calls,
    enumerable: true,
    writable: false,
  });

  return fetchImpl;
}
