import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = resolve(packageRoot, "../..");
const readmePath = resolve(packageRoot, "README.md");
const pkgPath = resolve(packageRoot, "package.json");

const readme = readFileSync(readmePath, "utf8");
const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));

// 1. Fail on relative parent links (`](../...`) that break on npmjs.com.
const relativeLinkViolations = [];
const lines = readme.split(/\r?\n/);
for (let i = 0; i < lines.length; i += 1) {
  const line = lines[i];
  const matches = line.match(/\]\(\.\.[^)]*\)/g);
  if (matches) {
    relativeLinkViolations.push(`README.md:${i + 1}: ${matches.join(", ")}`);
  }
}
if (relativeLinkViolations.length > 0) {
  process.stderr.write(
    `Relative parent markdown links break on npmjs.com — replace with absolute GitHub URLs:\n${relativeLinkViolations.join("\n")}\n`,
  );
  process.exit(1);
}

// 2. Extract every fenced ```ts / ```typescript snippet from README.md.
const fenceRe = /```(?:ts|typescript)\r?\n([\s\S]*?)```/g;
const snippets = [];
let m;
while ((m = fenceRe.exec(readme)) !== null) {
  const startLine = readme.slice(0, m.index).split(/\r?\n/).length;
  snippets.push({ startLine, code: m[1] });
}
if (snippets.length === 0) {
  process.stderr.write("No fenced TypeScript snippets found in sdk/client/README.md\n");
  process.exit(1);
}

// 3. Build path mappings from package.json exports (prefer dist/*.d.ts when built, else src/*.ts).
const useDist = existsSync(resolve(packageRoot, "dist", "index.d.ts"));
const paths = {};
for (const [subpath, target] of Object.entries(pkg.exports ?? {})) {
  if (subpath === "./package.json") continue;
  const spec = subpath === "." ? pkg.name : `${pkg.name}/${subpath.slice(2)}`;
  if (typeof target === "string") {
    const resolved = useDist
      ? resolve(packageRoot, target)
      : resolve(packageRoot, target.replace(/^\.\/dist\//, "src/"));
    paths[spec] = [resolved];
  } else if (target && typeof target === "object" && typeof target.types === "string") {
    const resolved = useDist
      ? resolve(packageRoot, target.types)
      : resolve(
          packageRoot,
          target.types.replace(/^\.\/dist\//, "src/").replace(/\.d\.ts$/, ".ts"),
        );
    paths[spec] = [resolved];
  }
}

const tscCandidates = [
  resolve(packageRoot, "node_modules", ".bin", "tsc"),
  resolve(repoRoot, "node_modules", ".bin", "tsc"),
];
const tscBin = tscCandidates.find((p) => existsSync(p));
if (!tscBin) {
  process.stderr.write("Could not locate local tsc binary to type-check README snippets.\n");
  process.exit(1);
}

const typeRoots = [
  resolve(packageRoot, "node_modules", "@types"),
  resolve(repoRoot, "node_modules", "@types"),
].filter((p) => existsSync(p));

const workDir = mkdtempSync(join(tmpdir(), "swarm-readme-check-"));
try {
  const fileList = [];
  for (let i = 0; i < snippets.length; i += 1) {
    const file = join(workDir, `snippet-${i + 1}-line-${snippets[i].startLine}.mts`);
    // Append `export {};` so each snippet is an isolated ESM module supporting top-level await.
    writeFileSync(file, `${snippets[i].code}\nexport {};\n`, "utf8");
    fileList.push(file);
  }
  const tsconfigPath = join(workDir, "tsconfig.json");
  writeFileSync(
    tsconfigPath,
    JSON.stringify(
      {
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "Bundler",
          lib: ["ES2022", "DOM"],
          strict: true,
          noEmit: true,
          esModuleInterop: true,
          resolveJsonModule: true,
          skipLibCheck: true,
          types: ["node"],
          typeRoots,
          paths,
        },
        files: fileList,
      },
      null,
      2,
    ),
    "utf8",
  );

  const res = spawnSync(tscBin, ["-p", tsconfigPath, "--noEmit"], {
    cwd: packageRoot,
    encoding: "utf8",
    stdio: "pipe",
  });
  if (res.status !== 0) {
    process.stderr.write("README TypeScript snippet type-check failed:\n");
    if (res.stdout) process.stderr.write(res.stdout);
    if (res.stderr) process.stderr.write(res.stderr);
    process.exit(res.status ?? 1);
  }
  console.log(
    `verified ${snippets.length} README TypeScript snippet(s) against ${useDist ? "dist/*.d.ts" : "src/*.ts"} (0 relative link issues)`,
  );
} finally {
  rmSync(workDir, { recursive: true, force: true });
}
