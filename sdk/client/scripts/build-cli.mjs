import { chmodSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const cliOutDir = resolve(packageRoot, "dist", "cli");
const chunksDir = resolve(cliOutDir, "chunks");

rmSync(chunksDir, { recursive: true, force: true });

const entries = [
  resolve(packageRoot, "src", "cli", "swarm.ts"),
  resolve(packageRoot, "src", "cli", "swarm-tx.ts"),
  resolve(packageRoot, "src", "cli", "vow-verify.ts"),
];

const result = await build({
  entryPoints: entries,
  outdir: cliOutDir,
  bundle: true,
  splitting: true,
  format: "esm",
  platform: "node",
  target: "node20",
  packages: "external",
  chunkNames: "chunks/[name]-[hash]",
  metafile: true,
  logLevel: "warning",
});

for (const binFile of ["swarm.js", "swarm-tx.js", "vow-verify.js"]) {
  const abs = resolve(cliOutDir, binFile);
  const content = readFileSync(abs, "utf8");
  if (!content.startsWith("#!/usr/bin/env node\n")) {
    writeFileSync(abs, `#!/usr/bin/env node\n${content}`, "utf8");
  }
  chmodSync(abs, 0o755);
}

const outputs = Object.entries(result.metafile.outputs).filter(([p]) =>
  p.endsWith(".js")
);
const swarmEntry = outputs.find(([p]) => p.endsWith("/cli/swarm.js") || p.endsWith("\\cli\\swarm.js"));
const swarmKb = swarmEntry ? (swarmEntry[1].bytes / 1024).toFixed(1) : "?";
console.log(
  `bundled CLI binaries (${outputs.length} JS files incl. lazy chunks; swarm.js entry=${swarmKb} KiB)`
);
