import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  createReadStream,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  statSync,
} from "node:fs";
import { open as openFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { Readable } from "node:stream";
import type { SwarmAgent } from "../agent.js";
import { SwarmClientError } from "../errors.js";
import type { FetchLike } from "../http.js";
import {
  DEFAULT_RESUMABLE_UPLOAD_CHUNK_BYTES,
  uploadLeanArtifactChunkedToSignedUrl,
  uploadLeanArtifactToSignedUrl,
  type LeanUploadArtifactKind,
  type LeanUploadSessionResponse,
  type UploadLeanArtifactChunkedOptions,
  type UploadLeanArtifactResult,
} from "../shillbot/api.js";
import { CliUsageError } from "./keyfile.js";

/**
 * Reserved root module/directory stems matching `shillbot-lean-runner/src/large.rs`
 * (`RESERVED_PROJECT_ROOTS`) that solver archives must never supply or shadow.
 */
const RESERVED_LEAN_ROOTS = new Set([
  "targetstatement",
  "check",
  "challenge",
  "lakefile",
  "swarmverifytarget",
  "lean",
  "lake",
  "system",
  "io",
]);

/** Explicitly excluded scaffold/toolchain/VCS entries matching `shillbot-lean-runner/src/large.rs`. */
const EXCLUDED_PROJECT_ENTRIES = new Set([
  ".lake",
  ".git",
  "lakefile.toml",
  "lakefile.lean",
  "lean-toolchain",
  "lake-manifest.json",
  "readme.md",
]);

const LEAN_MODULE_SEGMENT_RE = /^[A-Za-z_][A-Za-z0-9_']*$/;

function isValidLeanModuleSegment(seg: string): boolean {
  return LEAN_MODULE_SEGMENT_RE.test(seg);
}

export interface LocalFileDigest {
  sha256: string;
  size: number;
}

export interface PackedLeanProject {
  archivePath: string;
  fileCount: number;
  cleanup: () => void;
}

export interface UploadedLocalLeanFile {
  upload_id: string;
  sha256: string;
  size: number;
  gcs_uri: string;
  etag?: string;
}

export interface UploadLocalFileResumableOptions extends UploadLeanArtifactChunkedOptions {
  /** Optional known regular-file byte length (skips an extra stat when already computed). */
  size?: number;
  /** Human-readable file label for error messages (default: `"Artifact file"`). */
  label?: string;
}

/**
 * Stream-hash a local regular file using SHA-256 without loading the whole file
 * into memory (safe for multi-gigabyte Policy v5/v6 `.ndjson.zst` exports).
 */
export async function sha256LocalFile(
  filePath: string,
  label = "Artifact file",
): Promise<LocalFileDigest> {
  let stats;
  try {
    stats = statSync(filePath);
  } catch (err) {
    throw new CliUsageError(
      `Failed to stat ${label.toLowerCase()} ${filePath}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  if (!stats.isFile()) {
    throw new CliUsageError(`${label} ${filePath} is not a regular file.`);
  }
  if (stats.size <= 0) {
    throw new CliUsageError(`${label} ${filePath} is empty.`);
  }

  const hash = createHash("sha256");
  const stream = createReadStream(filePath);
  const sha256 = await new Promise<string>((resolveHash, rejectHash) => {
    stream.on("data", (chunk: Buffer | string) => {
      hash.update(chunk);
    });
    stream.on("end", () => {
      resolveHash(hash.digest("hex"));
    });
    stream.on("error", (err) => {
      rejectHash(
        new CliUsageError(
          `Failed to read ${label.toLowerCase()} ${filePath}: ${err instanceof Error ? err.message : String(err)}`,
        ),
      );
    });
  });

  return { sha256, size: stats.size };
}

/**
 * Recursively collect deterministic POSIX-relative `.lean` source paths for a Lean
 * project directory matching `shillbot-lean-runner/src/large.rs` (`extract_lake_project_safe`):
 * - Strictly excludes dotfiles/dotdirs (`.lake/`, `.git/`, etc.), symbolic links, non-regular files,
 *   build/toolchain/doc files (`lakefile.toml`, `lakefile.lean`, `lean-toolchain`, `lake-manifest.json`,
 *   `README.md`, and any non-`.lean` file), and reserved root modules/directories
 *   (`TargetStatement.lean`, `Check.lean`, `Challenge.lean`, `SwarmVerifyTarget.lean`, etc.).
 */
export function collectLeanProjectFiles(projectDir: string): string[] {
  const rootPath = resolve(projectDir);
  let rootStats;
  try {
    rootStats = lstatSync(rootPath);
  } catch (err) {
    throw new CliUsageError(
      `Failed to read project directory ${projectDir}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  if (rootStats.isSymbolicLink()) {
    throw new CliUsageError(`Project directory ${projectDir} must not be a symbolic link.`);
  }
  if (!rootStats.isDirectory()) {
    throw new CliUsageError(`Project path ${projectDir} is not a directory.`);
  }

  const relFiles: string[] = [];
  const walk = (absDir: string, relPrefix: string): void => {
    const entries = readdirSync(absDir, { withFileTypes: true });
    for (const entry of entries) {
      const lowerName = entry.name.toLowerCase();
      if (entry.name.startsWith(".") || EXCLUDED_PROJECT_ENTRIES.has(lowerName)) {
        continue;
      }
      const absEntry = join(absDir, entry.name);
      const st = lstatSync(absEntry);
      if (st.isSymbolicLink()) {
        continue;
      }
      const relPosix = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
      if (st.isDirectory()) {
        if (!relPrefix && RESERVED_LEAN_ROOTS.has(lowerName)) {
          continue;
        }
        if (!isValidLeanModuleSegment(entry.name)) {
          continue;
        }
        walk(absEntry, relPosix);
      } else if (st.isFile()) {
        if (relPosix.startsWith("-")) {
          throw new CliUsageError(
            `Refusing to archive project file starting with '-': ${relPosix}`,
          );
        }
        if (!entry.name.endsWith(".lean")) {
          continue;
        }
        const stem = entry.name.slice(0, -".lean".length);
        if (!isValidLeanModuleSegment(stem)) {
          continue;
        }
        if (!relPrefix && RESERVED_LEAN_ROOTS.has(stem.toLowerCase())) {
          continue;
        }
        relFiles.push(relPosix);
      }
    }
  };

  walk(rootPath, "");
  relFiles.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  if (relFiles.length === 0) {
    throw new CliUsageError(
      `Project directory ${projectDir} contains no archivable .lean source files (after excluding build/toolchain files, reserved modules, .lake, .git, and symlinks).`,
    );
  }
  return relFiles;
}

/**
 * Pack a Lean project directory into a deterministic `.tar.zst` archive accepted by
 * `shillbot-lean-runner` (`extract_lake_project_safe`):
 * - Excludes `.lake/`, `.git/`, dotfiles, symlinks, `lakefile.toml`, `lakefile.lean`,
 *   `lean-toolchain`, `README.md`, `TargetStatement.lean`, `Check.lean`, and non-`.lean` files.
 * - If root `Submission.lean` is absent and root `Solution.lean` exists (as scaffolded by
 *   `swarm tasks init`), maps `Solution.lean` -> `Submission.lean` inside the archive.
 */
export function packLeanProjectToTarZst(projectDir: string): PackedLeanProject {
  const rootPath = resolve(projectDir);
  const relFiles = collectLeanProjectFiles(rootPath);
  const hasRootSubmission = relFiles.includes("Submission.lean");
  const shouldMapSolutionToSubmission = !hasRootSubmission && relFiles.includes("Solution.lean");

  const tempDir = mkdtempSync(join(tmpdir(), "swarm-lean-project-"));
  const archivePath = join(tempDir, "lake-project.tar.zst");
  const cleanup = () => {
    rmSync(tempDir, { recursive: true, force: true });
  };

  try {
    const stageDir = join(tempDir, "stage");
    mkdirSync(stageDir, { recursive: true });

    const stagedRelFiles: string[] = [];
    for (const rel of relFiles) {
      const archiveRel =
        shouldMapSolutionToSubmission && rel === "Solution.lean" ? "Submission.lean" : rel;
      const srcPath = join(rootPath, ...rel.split("/"));
      const dstPath = join(stageDir, ...archiveRel.split("/"));
      mkdirSync(dirname(dstPath), { recursive: true });
      copyFileSync(srcPath, dstPath);
      stagedRelFiles.push(archiveRel);
    }
    stagedRelFiles.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

    const nulList = Buffer.from(`${stagedRelFiles.join("\0")}\0`, "utf8");
    const result = spawnSync(
      "tar",
      ["--zstd", "-cf", archivePath, "-C", stageDir, "--null", "-T", "-"],
      {
        input: nulList,
        env: { ...process.env, COPYFILE_DISABLE: "1" },
        encoding: "utf8",
      },
    );
    if (result.error) {
      throw new CliUsageError(
        `Failed to execute tar --zstd for project ${projectDir}: ${result.error.message}`,
      );
    }
    if (result.status !== 0) {
      const detail = (result.stderr || result.stdout || "").trim();
      throw new CliUsageError(
        `tar --zstd failed (exit ${String(result.status)}) packing ${projectDir}${detail ? `: ${detail}` : ""}`,
      );
    }
    return { archivePath, fileCount: stagedRelFiles.length, cleanup };
  } catch (err) {
    cleanup();
    throw err;
  }
}

/**
 * Upload a local regular file to a GCS resumable signed upload session:
 * - Files `<= chunkBytes` (default `64 MiB`): single-request streaming `PUT` (fast path).
 * - Files `> chunkBytes`: bounded-memory chunked resumable `PUT` (`Content-Range`) reading
 *   each `[offset, end]` slice directly from disk via `fs.open` + `fileHandle.read`, with
 *   `308` partial-range resume and exponential backoff retry + GCS offset recovery.
 */
export async function uploadLocalFileResumable(
  session: LeanUploadSessionResponse,
  filePath: string,
  opts?: UploadLocalFileResumableOptions,
): Promise<UploadLeanArtifactResult> {
  const label = opts?.label ?? "Artifact file";
  let size = opts?.size;
  if (size === undefined) {
    let stats;
    try {
      stats = statSync(filePath);
    } catch (err) {
      throw new CliUsageError(
        `Failed to stat ${label.toLowerCase()} ${filePath}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
    if (!stats.isFile()) {
      throw new CliUsageError(`${label} ${filePath} is not a regular file.`);
    }
    size = stats.size;
  }
  if (!Number.isSafeInteger(size) || size <= 0) {
    throw new CliUsageError(`${label} ${filePath} is empty.`);
  }
  if (typeof session.max_bytes === "number" && session.max_bytes > 0 && size > session.max_bytes) {
    throw new CliUsageError(
      `${label} ${filePath} (${size} bytes) exceeds upload session max_bytes (${session.max_bytes}).`,
    );
  }

  const chunkBytes = opts?.chunkBytes ?? DEFAULT_RESUMABLE_UPLOAD_CHUNK_BYTES;
  if (!Number.isSafeInteger(chunkBytes) || chunkBytes <= 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "lean.uploadLocalFileResumable",
      message: "chunkBytes must be a positive safe integer",
    });
  }

  if (size <= chunkBytes) {
    const nodeStream = createReadStream(filePath);
    try {
      const webStream = Readable.toWeb(nodeStream) as ReadableStream<Uint8Array>;
      return await uploadLeanArtifactToSignedUrl(session, webStream, {
        fetch: opts?.fetch,
        signal: opts?.signal,
      });
    } catch (err) {
      nodeStream.destroy();
      throw err;
    }
  }

  const handle = await openFile(filePath, "r");
  try {
    const readChunk = async (offset: number, length: number): Promise<Uint8Array> => {
      const buf = Buffer.allocUnsafe(length);
      let totalRead = 0;
      while (totalRead < length) {
        const { bytesRead } = await handle.read(
          buf,
          totalRead,
          length - totalRead,
          offset + totalRead,
        );
        if (bytesRead === 0) {
          throw new SwarmClientError({
            code: "STORAGE_ERROR",
            operation: "lean.uploadLocalFileResumable",
            message: `Unexpected EOF reading ${filePath} at offset ${offset + totalRead} (expected ${size} bytes)`,
          });
        }
        totalRead += bytesRead;
      }
      return buf;
    };

    return await uploadLeanArtifactChunkedToSignedUrl(session, size, readChunk, {
      ...opts,
      chunkBytes,
    });
  } finally {
    await handle.close();
  }
}

/**
 * Compute SHA-256, create a GCS signed upload session via `POST /tasks/:id/uploads`,
 * and upload the local file directly to the signed PUT URL (streaming single PUT for
 * `<= 64 MiB`, chunked resumable PUT + retry for `> 64 MiB`).
 * If the server returns `already_uploaded: true` (identical SHA-256 already finalized
 * in GCS staging), skips uploading bytes and returns the existing `upload_id` directly.
 */
export async function uploadLocalLeanArtifact(
  agent: SwarmAgent,
  taskId: string,
  filePath: string,
  artifactKind: LeanUploadArtifactKind,
  contentType: string,
  label = "Artifact file",
  opts?: UploadLocalFileResumableOptions,
): Promise<UploadedLocalLeanFile> {
  const { sha256, size } = await sha256LocalFile(filePath, label);
  const session = await agent.tasks.createLeanUploadSession(taskId, {
    artifact_kind: artifactKind,
    content_length: size,
    sha256,
    content_type: contentType,
  });
  if (session.already_uploaded) {
    opts?.onProgress?.(size, size);
    return {
      upload_id: session.upload_id,
      sha256,
      size,
      gcs_uri: session.gcs_uri,
    };
  }
  if (typeof session.max_bytes === "number" && session.max_bytes > 0 && size > session.max_bytes) {
    throw new CliUsageError(
      `${label} ${filePath} (${size} bytes) exceeds upload session max_bytes (${session.max_bytes}).`,
    );
  }

  const chunkBytes = opts?.chunkBytes ?? DEFAULT_RESUMABLE_UPLOAD_CHUNK_BYTES;
  let uploadRes: UploadLeanArtifactResult;
  if (size <= chunkBytes) {
    const nodeStream = createReadStream(filePath);
    try {
      const webStream = Readable.toWeb(nodeStream) as ReadableStream<Uint8Array>;
      uploadRes = await agent.tasks.uploadLeanArtifactToSignedUrl(session, webStream, {
        fetch: opts?.fetch,
        signal: opts?.signal,
      });
      opts?.onProgress?.(size, size);
    } catch (err) {
      nodeStream.destroy();
      throw err;
    }
  } else {
    const agentFetch = (agent as unknown as { fetchImpl?: FetchLike }).fetchImpl;
    uploadRes = await uploadLocalFileResumable(session, filePath, {
      ...opts,
      size,
      label,
      chunkBytes,
      fetch: opts?.fetch ?? agentFetch,
    });
  }

  return {
    upload_id: session.upload_id,
    sha256,
    size,
    gcs_uri: session.gcs_uri,
    ...(uploadRes.etag ? { etag: uploadRes.etag } : {}),
  };
}
