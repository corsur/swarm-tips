import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  createReadStream,
  lstatSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  statSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Readable } from "node:stream";
import type { SwarmAgent } from "../agent.js";
import type { LeanUploadArtifactKind } from "../shillbot/api.js";
import { CliUsageError } from "./keyfile.js";

const EXCLUDED_PROJECT_ENTRIES = new Set([".lake", ".git"]);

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
}

/**
 * Stream-hash a local regular file using SHA-256 without loading the whole file
 * into memory (safe for multi-gigabyte Policy v5 `.ndjson.zst` exports).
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
 * Recursively collect deterministic POSIX-relative file paths for a Lean project
 * directory, strictly excluding `.lake`, `.git`, symbolic links, and non-regular files.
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
      if (EXCLUDED_PROJECT_ENTRIES.has(entry.name)) {
        continue;
      }
      const absEntry = join(absDir, entry.name);
      const st = lstatSync(absEntry);
      if (st.isSymbolicLink()) {
        continue;
      }
      const relPosix = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
      if (st.isDirectory()) {
        walk(absEntry, relPosix);
      } else if (st.isFile()) {
        if (relPosix.startsWith("-")) {
          throw new CliUsageError(
            `Refusing to archive project file starting with '-': ${relPosix}`,
          );
        }
        relFiles.push(relPosix);
      }
    }
  };

  walk(rootPath, "");
  relFiles.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  if (relFiles.length === 0) {
    throw new CliUsageError(
      `Project directory ${projectDir} contains no archivable files (after excluding .lake, .git, and symlinks).`,
    );
  }
  return relFiles;
}

/**
 * Pack a Lean project directory into a deterministic `.tar.zst` archive using
 * `tar --zstd` over the vetted regular-file list (excluding `.lake`, `.git`, symlinks).
 */
export function packLeanProjectToTarZst(projectDir: string): PackedLeanProject {
  const rootPath = resolve(projectDir);
  const relFiles = collectLeanProjectFiles(rootPath);
  const tempDir = mkdtempSync(join(tmpdir(), "swarm-lean-project-"));
  const archivePath = join(tempDir, "lake-project.tar.zst");
  const cleanup = () => {
    rmSync(tempDir, { recursive: true, force: true });
  };

  try {
    const nulList = Buffer.from(`${relFiles.join("\0")}\0`, "utf8");
    const result = spawnSync(
      "tar",
      ["--zstd", "-cf", archivePath, "-C", rootPath, "--null", "-T", "-"],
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
    return { archivePath, fileCount: relFiles.length, cleanup };
  } catch (err) {
    cleanup();
    throw err;
  }
}

/**
 * Compute SHA-256, create a GCS signed upload session via `POST /tasks/:id/uploads`,
 * and stream the local file directly to the signed PUT URL.
 */
export async function uploadLocalLeanArtifact(
  agent: SwarmAgent,
  taskId: string,
  filePath: string,
  artifactKind: LeanUploadArtifactKind,
  contentType: string,
  label = "Artifact file",
): Promise<UploadedLocalLeanFile> {
  const { sha256, size } = await sha256LocalFile(filePath, label);
  const session = await agent.tasks.createLeanUploadSession(taskId, {
    artifact_kind: artifactKind,
    content_length: size,
    sha256,
    content_type: contentType,
  });
  if (typeof session.max_bytes === "number" && session.max_bytes > 0 && size > session.max_bytes) {
    throw new CliUsageError(
      `${label} ${filePath} (${size} bytes) exceeds upload session max_bytes (${session.max_bytes}).`,
    );
  }
  const nodeStream = createReadStream(filePath);
  try {
    const webStream = Readable.toWeb(nodeStream) as ReadableStream<Uint8Array>;
    await agent.tasks.uploadLeanArtifactToSignedUrl(session, webStream);
  } catch (err) {
    nodeStream.destroy();
    throw err;
  }
  return {
    upload_id: session.upload_id,
    sha256,
    size,
    gcs_uri: session.gcs_uri,
  };
}
