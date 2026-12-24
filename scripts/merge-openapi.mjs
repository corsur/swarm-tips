#!/usr/bin/env node
/**
 * Deterministically merges the three typed Rust `utoipa` OpenAPI 3.1 documents
 * (`mcp-server`, `shillbot-api`, `game-api`) into the canonical multi-host
 * Swarm Tips OpenAPI 3.1 specification (`services/mcp-server/openapi.merged.json`
 * and `../coordination-app/frontend/swarm-tips/public/.well-known/openapi.json`).
 *
 * Every path item and operation carries explicit per-host `servers`
 * (`https://mcp.swarm.tips`, `https://api.shillbot.org`,
 * `https://api.coordination.game`) so OpenAPI 3.1 SDK generators and HTTP
 * agents call the three certed hosts directly with unified `bearer_jwt` auth.
 */

import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const swarmTipsRoot = resolve(__dirname, "..");
const defaultCoordRoot = resolve(swarmTipsRoot, "../coordination-app");

const BOOLEAN_FLAGS = new Set(["sanitize-existing", "strict-docs"]);

function parseArgs(argv) {
  const args = {};
  for (let i = 2; i < argv.length; i += 1) {
    const key = argv[i];
    if (key.startsWith("--")) {
      const name = key.slice(2);
      if (BOOLEAN_FLAGS.has(name)) {
        args[name] = true;
      } else {
        args[name] = argv[i + 1];
        i += 1;
      }
    }
  }
  return args;
}

function deepClone(v) {
  return JSON.parse(JSON.stringify(v));
}

function sortDeep(value) {
  if (Array.isArray(value)) {
    return value.map(sortDeep);
  }
  if (value && typeof value === "object") {
    const out = {};
    for (const key of Object.keys(value).sort()) {
      out[key] = sortDeep(value[key]);
    }
    return out;
  }
  return value;
}

function rewriteRefsAndSecurity(node, schemaRenameMap) {
  if (Array.isArray(node)) {
    return node.map((item) => rewriteRefsAndSecurity(item, schemaRenameMap));
  }
  if (!node || typeof node !== "object") {
    return node;
  }
  const out = {};
  for (const [k, v] of Object.entries(node)) {
    if (k === "$ref" && typeof v === "string") {
      const prefix = "#/components/schemas/";
      if (v.startsWith(prefix)) {
        const name = v.slice(prefix.length);
        out[k] = `${prefix}${schemaRenameMap.get(name) ?? name}`;
        continue;
      }
    }
    if (k === "security" && Array.isArray(v)) {
      out[k] = v.map((secObj) => {
        if (!secObj || typeof secObj !== "object") return secObj;
        const mapped = {};
        for (const [scheme, scopes] of Object.entries(secObj)) {
          mapped[scheme === "bearerAuth" ? "bearer_jwt" : scheme] = scopes;
        }
        return mapped;
      });
      continue;
    }
    out[k] = rewriteRefsAndSecurity(v, schemaRenameMap);
  }
  return out;
}

const HTTP_METHODS = ["get", "post", "put", "patch", "delete", "options", "head"];
const PUBLIC_SECURITY_SCHEMES = new Set(["bearer_jwt", "inbox_session"]);

function isInternalAuthOnlyOperation(op) {
  if (!op || typeof op !== "object" || !Array.isArray(op.security) || op.security.length === 0) {
    return false;
  }
  return op.security.every((secObj) => {
    if (!secObj || typeof secObj !== "object") return false;
    const keys = Object.keys(secObj);
    return keys.length > 0 && keys.every((k) => k === "internalAuth");
  });
}

function assertValidSecuritySchemes(doc) {
  const defined = new Set(Object.keys(doc.components?.securitySchemes ?? {}));
  const dangling = [];
  for (const [pathKey, item] of Object.entries(doc.paths ?? {})) {
    for (const method of HTTP_METHODS) {
      const op = item?.[method];
      if (!op || typeof op !== "object" || !Array.isArray(op.security)) continue;
      for (const secObj of op.security) {
        if (!secObj || typeof secObj !== "object") continue;
        for (const scheme of Object.keys(secObj)) {
          if (!defined.has(scheme)) {
            dangling.push(`${method.toUpperCase()} ${pathKey} -> undefined securityScheme '${scheme}'`);
          }
        }
      }
    }
  }
  if (dangling.length > 0) {
    throw new Error(
      `Public OpenAPI 3.1 validation failed — undefined securityScheme references:\n  ${dangling.join("\n  ")}`
    );
  }
}

function validateOpenApiDocs(doc, { strictDocs = false } = {}) {
  const declaredTags = new Set(
    (doc.tags ?? []).map((t) => (typeof t?.name === "string" ? t.name : "")).filter(Boolean)
  );
  const issues = [];
  for (const [pathKey, item] of Object.entries(doc.paths ?? {})) {
    for (const method of HTTP_METHODS) {
      const op = item?.[method];
      if (!op || typeof op !== "object") continue;
      const opLabel = `${method.toUpperCase()} ${pathKey} (${op.operationId ?? "no-op-id"})`;
      if (typeof op.summary !== "string" || op.summary.trim().length === 0) {
        issues.push(`${opLabel}: missing non-empty summary`);
      }
      if (typeof op.description !== "string" || op.description.trim().length === 0) {
        issues.push(`${opLabel}: missing non-empty description`);
      }
      const tags = Array.isArray(op.tags) ? op.tags : [];
      if (tags.length === 0) {
        issues.push(`${opLabel}: missing tags`);
      } else {
        for (const tag of tags) {
          if (!declaredTags.has(tag)) {
            issues.push(`${opLabel}: undeclared root tag '${tag}'`);
          }
        }
      }
    }
  }
  if (issues.length > 0) {
    const msg = `OpenAPI documentation completeness check found ${issues.length} issue(s):\n  ${issues.join("\n  ")}`;
    if (strictDocs) {
      throw new Error(msg);
    }
    console.warn(`WARNING: ${msg}`);
  }
}

function pruneInternalAuthRoutes(pathsObj) {
  const pruned = {};
  let removedOps = 0;
  for (const [pathKey, item] of Object.entries(pathsObj ?? {})) {
    const nextItem = deepClone(item);
    let keptMethods = 0;
    for (const method of HTTP_METHODS) {
      if (nextItem[method] && typeof nextItem[method] === "object") {
        if (isInternalAuthOnlyOperation(nextItem[method])) {
          delete nextItem[method];
          removedOps += 1;
        } else {
          keptMethods += 1;
        }
      }
    }
    if (keptMethods > 0) {
      pruned[pathKey] = nextItem;
    }
  }
  return { paths: pruned, removedOps };
}

const args = parseArgs(process.argv);
const mcpSpecPath = args.mcp;
const shillbotSpecPath = args.shillbot;
const gameSpecPath = args.game;
const updateMcpPath = args["update-mcp"];
const updateShillbotPath = args["update-shillbot"];
const sanitizeExisting = Boolean(args["sanitize-existing"]);
const strictDocs = Boolean(args["strict-docs"]);
const mcpOutPath = resolve(swarmTipsRoot, "services/mcp-server/openapi.merged.json");
const sdkPkgPath = resolve(swarmTipsRoot, "sdk/client/package.json");
const sdkVersion = JSON.parse(readFileSync(sdkPkgPath, "utf8")).version;

let mergedDoc;
let seenOperationCount = 0;
let removedInternalOps = 0;

if ((updateMcpPath || updateShillbotPath) && !shillbotSpecPath && !gameSpecPath) {
  const existing = JSON.parse(readFileSync(mcpOutPath, "utf8"));
  const isMcp = Boolean(updateMcpPath);
  const freshDoc = JSON.parse(readFileSync(isMcp ? updateMcpPath : updateShillbotPath, "utf8"));
  const targetServer = isMcp
    ? {
        url: "https://mcp.swarm.tips",
        description: "Swarm Tips Discovery, Inbox, Topic Boards, A2A & Verify Builder",
      }
    : {
        url: "https://api.shillbot.org",
        description: "Shillbot Non-Custodial Bounty, Campaign & Shorts Orchestrator",
      };
  const targetPrefix = isMcp ? "Mcp" : "Shillbot";
  const nextPaths = {};
  for (const [pathKey, item] of Object.entries(existing.paths ?? {})) {
    const firstServerUrl = item?.servers?.[0]?.url;
    if (firstServerUrl !== targetServer.url) {
      nextPaths[pathKey] = deepClone(item);
    }
  }
  const existingSchemas = existing.components?.schemas ?? {};
  const nextSchemas = { ...existingSchemas };
  const renameMap = new Map();
  for (const [name, schema] of Object.entries(freshDoc.components?.schemas ?? {})) {
    const prefixed = `${targetPrefix}${name}`;
    if (existingSchemas[prefixed]) {
      renameMap.set(name, prefixed);
    }
  }
  for (const [name, schema] of Object.entries(freshDoc.components?.schemas ?? {})) {
    const finalName = renameMap.get(name) ?? name;
    nextSchemas[finalName] = sortDeep(rewriteRefsAndSecurity(deepClone(schema), renameMap));
  }
  for (const [pathKey, rawItem] of Object.entries(freshDoc.paths ?? {})) {
    const item = rewriteRefsAndSecurity(deepClone(rawItem), renameMap);
    let keptMethods = 0;
    for (const method of HTTP_METHODS) {
      if (item[method] && typeof item[method] === "object") {
        if (isInternalAuthOnlyOperation(item[method])) {
          delete item[method];
          removedInternalOps += 1;
          continue;
        }
        item[method].servers = [targetServer];
        keptMethods += 1;
      }
    }
    if (keptMethods > 0) {
      item.servers = [targetServer];
      nextPaths[pathKey] = item;
    }
  }
  const mergedTags = new Map();
  for (const t of existing.tags ?? []) {
    if (t?.name) mergedTags.set(t.name, t);
  }
  for (const t of freshDoc.tags ?? []) {
    if (t?.name && !mergedTags.has(t.name)) mergedTags.set(t.name, t);
  }
  const { paths: sanitizedPaths, removedOps } = pruneInternalAuthRoutes(nextPaths);
  removedInternalOps += removedOps;
  const sortedPaths = {};
  for (const pathKey of Object.keys(sanitizedPaths).sort()) {
    sortedPaths[pathKey] = sanitizedPaths[pathKey];
    for (const method of HTTP_METHODS) {
      if (sortedPaths[pathKey]?.[method]) seenOperationCount += 1;
    }
  }
  const sortedSchemas = {};
  for (const schemaKey of Object.keys(nextSchemas).sort()) {
    sortedSchemas[schemaKey] = sortDeep(nextSchemas[schemaKey]);
  }
  mergedDoc = {
    ...existing,
    info: {
      ...existing.info,
      version: sdkVersion,
    },
    tags: [...mergedTags.values()],
    paths: sortedPaths,
    components: {
      ...(existing.components ?? {}),
      schemas: sortedSchemas,
    },
  };
  assertValidSecuritySchemes(mergedDoc);
  validateOpenApiDocs(mergedDoc, { strictDocs });
} else if (sanitizeExisting && !shillbotSpecPath && !gameSpecPath) {
  const existing = JSON.parse(readFileSync(mcpOutPath, "utf8"));
  const { paths: sanitizedPaths, removedOps } = pruneInternalAuthRoutes(existing.paths);
  removedInternalOps = removedOps;
  const sortedPaths = {};
  for (const pathKey of Object.keys(sanitizedPaths).sort()) {
    sortedPaths[pathKey] = sanitizedPaths[pathKey];
    for (const method of HTTP_METHODS) {
      if (sortedPaths[pathKey]?.[method]) seenOperationCount += 1;
    }
  }
  mergedDoc = {
    ...existing,
    info: {
      ...existing.info,
      version: sdkVersion,
    },
    paths: sortedPaths,
  };
  assertValidSecuritySchemes(mergedDoc);
  validateOpenApiDocs(mergedDoc, { strictDocs });
} else {
  if (!mcpSpecPath || !shillbotSpecPath || !gameSpecPath) {
    console.error(
      "Usage: node scripts/merge-openapi.mjs --mcp <mcp.json> --shillbot <shillbot.json> --game <game.json> [--coord-root <dir>] [--strict-docs]\n" +
      "   or: node scripts/merge-openapi.mjs --sanitize-existing [--coord-root <dir>] [--strict-docs]"
    );
    process.exit(1);
  }

  const sources = [
    {
      prefix: "Mcp",
      serverUrl: "https://mcp.swarm.tips",
      serverDescription: "Swarm Tips Discovery, Inbox, Topic Boards, A2A & Verify Builder",
      spec: JSON.parse(readFileSync(mcpSpecPath, "utf8")),
    },
    {
      prefix: "Shillbot",
      serverUrl: "https://api.shillbot.org",
      serverDescription: "Shillbot Non-Custodial Bounty, Campaign & Shorts Orchestrator",
      spec: JSON.parse(readFileSync(shillbotSpecPath, "utf8")),
    },
    {
      prefix: "Game",
      serverUrl: "https://api.coordination.game",
      serverDescription: "Coordination Game Auth, Solana/EVM & Cross-Chain Matchmaking API",
      spec: JSON.parse(readFileSync(gameSpecPath, "utf8")),
    },
  ];

  const mergedSchemas = new Map();
  const mergedPaths = {};
  const mergedTags = new Map();
  const seenOperationIds = new Set();

  for (const src of sources) {
    const rawSchemas = src.spec.components?.schemas ?? {};
    const renameMap = new Map();

    // Fixed-point rename resolution: if schema B is renamed because it differs
    // from an already-merged schema, any schema A referencing B also changes once
    // rewritten and must be renamed if A collides with an already-merged schema.
    let changed = true;
    while (changed) {
      changed = false;
      for (const [name, schema] of Object.entries(rawSchemas)) {
        if (renameMap.has(name)) continue;
        if (!mergedSchemas.has(name)) continue;
        const candidate = rewriteRefsAndSecurity(deepClone(schema), renameMap);
        const normalizedCandidate = JSON.stringify(sortDeep(candidate));
        const existing = JSON.stringify(sortDeep(mergedSchemas.get(name)));
        if (existing !== normalizedCandidate) {
          let prefixed = `${src.prefix}${name}`;
          let suffix = 2;
          while (
            mergedSchemas.has(prefixed) ||
            Object.prototype.hasOwnProperty.call(rawSchemas, prefixed) ||
            [...renameMap.values()].includes(prefixed)
          ) {
            prefixed = `${src.prefix}${name}${suffix}`;
            suffix += 1;
          }
          renameMap.set(name, prefixed);
          changed = true;
        }
      }
    }

    for (const [name, schema] of Object.entries(rawSchemas)) {
      const finalName = renameMap.get(name) ?? name;
      const rewritten = rewriteRefsAndSecurity(deepClone(schema), renameMap);
      if (mergedSchemas.has(finalName)) {
        const existing = JSON.stringify(sortDeep(mergedSchemas.get(finalName)));
        const next = JSON.stringify(sortDeep(rewritten));
        if (existing !== next) {
          throw new Error(
            `OpenAPI schema collision on '${finalName}' while merging ${src.serverUrl}`
          );
        }
        continue;
      }
      mergedSchemas.set(finalName, rewritten);
    }

    for (const tag of src.spec.tags ?? []) {
      if (tag?.name && !mergedTags.has(tag.name)) {
        mergedTags.set(tag.name, deepClone(tag));
      }
    }

    const paths = src.spec.paths ?? {};
    for (const [pathKey, rawItem] of Object.entries(paths)) {
      if (mergedPaths[pathKey]) {
        throw new Error(
          `Path collision across hosts on ${pathKey} (${src.serverUrl}); disambiguate before merging`
        );
      }
      const item = rewriteRefsAndSecurity(deepClone(rawItem), renameMap);
      let keptMethods = 0;
      for (const method of HTTP_METHODS) {
        if (item[method] && typeof item[method] === "object") {
          const op = item[method];
          // Service-to-service `internalAuth`-only endpoints must never leak into the public OpenAPI spec.
          if (isInternalAuthOnlyOperation(op)) {
            delete item[method];
            removedInternalOps += 1;
            continue;
          }
          if (!op.operationId) {
            throw new Error(`Missing operationId on ${method.toUpperCase()} ${pathKey}`);
          }
          if (seenOperationIds.has(op.operationId)) {
            throw new Error(`Duplicate operationId across services: ${op.operationId}`);
          }
          seenOperationIds.add(op.operationId);
          for (const param of [...(item.parameters ?? []), ...(op.parameters ?? [])]) {
            if (param?.in === "path") {
              const placeholder = `{${param.name}}`;
              if (!pathKey.includes(placeholder)) {
                throw new Error(
                  `Phantom OpenAPI path parameter '${param.name}' on ${method.toUpperCase()} ${pathKey} (${src.serverUrl}): path template does not contain ${placeholder}. Add #[into_params(parameter_in = Query)] on the Rust query struct.`
                );
              }
            }
          }
          if (Array.isArray(op.security)) {
            for (const secObj of op.security) {
              for (const scheme of Object.keys(secObj ?? {})) {
                if (!PUBLIC_SECURITY_SCHEMES.has(scheme)) {
                  throw new Error(
                    `Operation ${method.toUpperCase()} ${pathKey} references undefined public securityScheme '${scheme}'`
                  );
                }
              }
            }
          }
          op.servers = [
            {
              url: src.serverUrl,
              description: src.serverDescription,
            },
          ];
          keptMethods += 1;
        }
      }
      if (keptMethods === 0) {
        continue;
      }
      item.servers = [
        {
          url: src.serverUrl,
          description: src.serverDescription,
        },
      ];
      mergedPaths[pathKey] = item;
    }
  }

  seenOperationCount = seenOperationIds.size;

  const sortedPaths = {};
  for (const pathKey of Object.keys(mergedPaths).sort()) {
    sortedPaths[pathKey] = mergedPaths[pathKey];
  }

  const sortedSchemas = {};
  for (const schemaKey of [...mergedSchemas.keys()].sort()) {
    sortedSchemas[schemaKey] = sortDeep(mergedSchemas.get(schemaKey));
  }

  mergedDoc = {
    openapi: "3.1.0",
    info: {
      title: "Swarm Tips Unified Agent API",
      version: sdkVersion,
      description:
        "Canonical OpenAPI 3.1 specification spanning all three Swarm Tips production API hosts (`https://mcp.swarm.tips`, `https://api.shillbot.org`, `https://api.coordination.game`) with unified stateless wallet Bearer JWT authentication and non-custodial transaction intent inspection.",
      contact: {
        name: "Swarm Tips",
        url: "https://swarm.tips/developers",
      },
    },
    servers: sources.map((s) => ({
      url: s.serverUrl,
      description: s.serverDescription,
    })),
    tags: [...mergedTags.values()],
    paths: sortedPaths,
    components: {
      securitySchemes: {
        bearer_jwt: {
          type: "http",
          scheme: "bearer",
          bearerFormat: "JWT",
          description:
            "Unified stateless wallet JWT minted via POST https://api.coordination.game/auth/challenge + /auth/verify (Solana Ed25519) or /auth/evm/challenge + /auth/evm/verify (EVM EIP-191). Accepted across api.shillbot.org, api.coordination.game, and mcp.swarm.tips.",
        },
        inbox_session: {
          type: "apiKey",
          in: "header",
          name: "X-Inbox-Session",
          description:
            "Optional opaque inbox session header from POST https://mcp.swarm.tips/internal/inbox/session. Never send Authorization and X-Inbox-Session on the same request (returns 400 conflicting_auth_headers).",
        },
      },
      schemas: sortedSchemas,
    },
  };

  assertValidSecuritySchemes(mergedDoc);
  validateOpenApiDocs(mergedDoc, { strictDocs });
}

const formatted = `${JSON.stringify(mergedDoc, null, 2)}\n`;

writeFileSync(mcpOutPath, formatted);
console.log(
  `wrote ${mcpOutPath} (${Object.keys(mergedDoc.paths).length} paths, ${seenOperationCount} operations, ${Object.keys(mergedDoc.components.schemas).length} schemas, stripped ${removedInternalOps} internalAuth-only ops)`
);

const coordRoot = args["coord-root"] ? resolve(args["coord-root"]) : defaultCoordRoot;
const coordOutDir = resolve(coordRoot, "frontend/swarm-tips/public/.well-known");
if (existsSync(resolve(coordRoot, "frontend/swarm-tips"))) {
  mkdirSync(coordOutDir, { recursive: true });
  const coordOutPath = resolve(coordOutDir, "openapi.json");
  writeFileSync(coordOutPath, formatted);
  console.log(`wrote ${coordOutPath}`);
}
