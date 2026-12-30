import {
  existsSync,
  mkdtempSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { spawnSync } from "node:child_process";

const tarball = process.argv[2];
if (!tarball) throw new Error("usage: verify-packed.mjs <client.tgz>");
const resolvedTarball = resolve(tarball);

const noPeersFixture = mkdtempSync(resolve(tmpdir(), "swarm-client-nopeers-"));
const fullPeersFixture = mkdtempSync(resolve(tmpdir(), "swarm-client-packed-"));

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: fullPeersFixture,
    encoding: "utf8",
    stdio: "pipe",
    ...options,
  });
  if (result.status !== 0) {
    process.stderr.write(result.stdout ?? "");
    process.stderr.write(result.stderr ?? "");
    throw new Error(
      `${command} ${args.join(" ")} failed with ${result.status}`
    );
  }
  return result;
}

function countInstalledPackages(nodeModulesDir) {
  let count = 0;
  function walk(dir) {
    if (!existsSync(dir)) return;
    for (const entry of readdirSync(dir)) {
      if (entry === ".bin" || entry.startsWith(".")) continue;
      const full = join(dir, entry);
      const st = statSync(full);
      if (!st.isDirectory()) continue;
      if (entry.startsWith("@")) {
        walk(full);
        continue;
      }
      if (existsSync(join(full, "package.json"))) {
        count += 1;
      }
      const nested = join(full, "node_modules");
      if (existsSync(nested)) {
        walk(nested);
      }
    }
  }
  walk(nodeModulesDir);
  return count;
}

try {
  // 1. Verify ZERO-OPTIONAL-PEER install (<= 10 packages total, < 1s cold CLI, all zero-peer subpaths & tx/vow CLIs work).
  run("npm", ["init", "--yes"], { cwd: noPeersFixture });
  run("npm", ["install", "--ignore-scripts", resolvedTarball], {
    cwd: noPeersFixture,
  });
  const installedPackageCount = countInstalledPackages(
    resolve(noPeersFixture, "node_modules")
  );
  if (installedPackageCount > 10) {
    throw new Error(
      `Zero-peer install pulled ${installedPackageCount} packages (budget: <= 10)`
    );
  }

  const zeroPeerSpecifiers = [
    "@swarm-tips/client",
    "@swarm-tips/client/shillbot",
    "@swarm-tips/client/shillbot/api",
    "@swarm-tips/client/coordination-game",
    "@swarm-tips/client/coordination-game/api",
    "@swarm-tips/client/multiplayer",
    "@swarm-tips/client/shorts",
    "@swarm-tips/client/comms",
    "@swarm-tips/client/networks",
    "@swarm-tips/client/dag",
    "@swarm-tips/client/inbox",
    "@swarm-tips/client/swarm",
    "@swarm-tips/client/codemode",
    "@swarm-tips/client/vow",
    "@swarm-tips/client/x402",
  ];
  run(
    "node",
    [
      "--input-type=module",
      "--eval",
      `for (const specifier of ${JSON.stringify(zeroPeerSpecifiers)}) {
  await import(specifier);
}
const root = await import("@swarm-tips/client");
if (typeof root.SwarmAgent !== "function" || typeof root.signX402Payment !== "function") {
  throw new Error("Root exports missing in zero-peer install");
}`,
    ],
    { cwd: noPeersFixture }
  );

  const noPeersBinPath = `${resolve(noPeersFixture, "node_modules", ".bin")}${delimiter}${
    process.env.PATH ?? ""
  }`;
  const t0 = performance.now();
  const noPeersSwarmHelp = spawnSync("swarm", ["--help"], {
    cwd: noPeersFixture,
    encoding: "utf8",
    env: { ...process.env, PATH: noPeersBinPath },
  });
  const helpElapsedMs = Math.round(performance.now() - t0);
  if (noPeersSwarmHelp.status !== 0 || !noPeersSwarmHelp.stdout.includes("Usage:")) {
    throw new Error(
      `swarm --help failed without optional peers: ${noPeersSwarmHelp.stderr}`
    );
  }
  if (helpElapsedMs > 1000) {
    throw new Error(
      `Cold swarm --help took ${helpElapsedMs}ms (budget: <= 1000ms)`
    );
  }
  // Outside a Rust workspace checkout, internal extract-rust / extract-solidity must stay hidden.
  if (
    noPeersSwarmHelp.stdout.includes("extract-rust") ||
    noPeersSwarmHelp.stdout.includes("extract-solidity")
  ) {
    throw new Error(
      "swarm --help leaked internal workspace-only fv extract-* commands outside a checkout"
    );
  }

  const noPeersCodeSearch = spawnSync(
    "swarm",
    ["code", "search", "lean", "--json"],
    {
      cwd: noPeersFixture,
      encoding: "utf8",
      env: { ...process.env, PATH: noPeersBinPath },
    }
  );
  if (noPeersCodeSearch.status !== 0) {
    throw new Error(
      `swarm code search failed without optional peers: ${noPeersCodeSearch.stderr}`
    );
  }
  const searchPayload = JSON.parse(noPeersCodeSearch.stdout);
  if (
    searchPayload.source !== "local" ||
    !Array.isArray(searchPayload.matches) ||
    searchPayload.matches.length === 0
  ) {
    throw new Error(
      `Unexpected swarm code search --json schema: ${noPeersCodeSearch.stdout}`
    );
  }

  const noPeersBuiltClaimJson = run(
    "node",
    [
      "--input-type=module",
      "--eval",
      `const { buildClaim } = await import("@swarm-tips/client/shillbot");
const wallet = "11111111111111111111111111111111";
const taskPda = "SysvarRent111111111111111111111111111111111";
const built = buildClaim({
  wallet,
  network: "mainnet",
  recentBlockhash: "11111111111111111111111111111111",
  taskPda,
});
process.stdout.write(JSON.stringify({ wallet, taskPda, tx: built.unsigned_tx }));`,
    ],
    { cwd: noPeersFixture }
  ).stdout;
  const noPeersClaim = JSON.parse(noPeersBuiltClaimJson);
  const noPeersVerifyRes = spawnSync(
    "swarm",
    [
      "tx",
      "verify",
      "--action",
      "claim",
      "--wallet",
      noPeersClaim.wallet,
      "--task-pda",
      noPeersClaim.taskPda,
      "--json",
    ],
    {
      cwd: noPeersFixture,
      input: noPeersClaim.tx,
      encoding: "utf8",
      env: { ...process.env, PATH: noPeersBinPath },
    }
  );
  if (noPeersVerifyRes.status !== 0 || !JSON.parse(noPeersVerifyRes.stdout).ok) {
    throw new Error(
      `Zero-peer swarm tx verify failed: ${noPeersVerifyRes.stdout} ${noPeersVerifyRes.stderr}`
    );
  }

  const noPeersVowHelp = spawnSync("vow-verify", ["--help"], {
    cwd: noPeersFixture,
    encoding: "utf8",
    env: { ...process.env, PATH: noPeersBinPath },
  });
  if (
    noPeersVowHelp.status !== 2 ||
    !noPeersVowHelp.stderr.includes("Usage: vow-verify")
  ) {
    throw new Error("Zero-peer vow-verify --help contract failed");
  }

  // 2. Verify full ESM + CJS + browser bundles with ALL optional peerDependencies installed.
  run("npm", ["init", "--yes"]);
  run("npm", [
    "install",
    "--ignore-scripts",
    resolvedTarball,
    "@coral-xyz/anchor@0.32.1",
    "@solana/web3.js@1.99.0",
    "@switchboard-xyz/common@5.8.5",
    "bn.js@5.2.5",
    "viem@2.52.2",
    "wagmi@2.19.5",
    "esbuild@0.25.9",
  ]);

  const imports = [
    "@swarm-tips/client",
    "@swarm-tips/client/shillbot",
    "@swarm-tips/client/shillbot/api",
    "@swarm-tips/client/coordination-game",
    "@swarm-tips/client/coordination-game/solana",
    "@swarm-tips/client/coordination-game/evm",
    "@swarm-tips/client/coordination-game/api",
    "@swarm-tips/client/evm",
    "@swarm-tips/client/evm/testing",
    "@swarm-tips/client/inbox",
    "@swarm-tips/client/comms",
    "@swarm-tips/client/dag",
    "@swarm-tips/client/multiplayer",
    "@swarm-tips/client/shorts",
    "@swarm-tips/client/vow",
    "@swarm-tips/client/swarm",
    "@swarm-tips/client/codemode",
    "@swarm-tips/client/x402",
  ];
  run("node", [
    "--input-type=module",
    "--eval",
    `await Promise.all(${JSON.stringify(
      imports
    )}.map((specifier) => import(specifier)));
const root = await import("@swarm-tips/client");
if (typeof root.SwarmAgent !== "function" || typeof root.createSwarmAgent !== "function") {
  throw new Error("SwarmAgent missing from root export");
}
await import("@swarm-tips/client/idl/shillbot", { with: { type: "json" } });
await import("@swarm-tips/client/idl/coordination-game", { with: { type: "json" } });`,
  ]);
  run("node", [
    "--eval",
    `for (const specifier of ${JSON.stringify(imports)}) require(specifier);`,
  ]);

  const browserImports = {
    root: "@swarm-tips/client",
    shillbot: "@swarm-tips/client/shillbot",
    coordination: "@swarm-tips/client/coordination-game",
    coordinationSolana: "@swarm-tips/client/coordination-game/solana",
    coordinationEvm: "@swarm-tips/client/coordination-game/evm",
    coordinationApi: "@swarm-tips/client/coordination-game/api",
    evm: "@swarm-tips/client/evm",
    evmTesting: "@swarm-tips/client/evm/testing",
    inbox: "@swarm-tips/client/inbox",
    comms: "@swarm-tips/client/comms",
    dag: "@swarm-tips/client/dag",
    multiplayer: "@swarm-tips/client/multiplayer",
    shorts: "@swarm-tips/client/shorts",
    vow: "@swarm-tips/client/vow",
    shillbotApi: "@swarm-tips/client/shillbot/api",
    swarm: "@swarm-tips/client/swarm",
    codemode: "@swarm-tips/client/codemode",
    x402: "@swarm-tips/client/x402",
  };
  mkdirSync(resolve(fullPeersFixture, "browser"));
  for (const [name, specifier] of Object.entries(browserImports)) {
    const entry = resolve(fullPeersFixture, "browser", `${name}.ts`);
    writeFileSync(entry, `export * from ${JSON.stringify(specifier)};\n`);
    const outfile = resolve(fullPeersFixture, "browser", `${name}.js`);
    const args = [
      entry,
      "--bundle",
      "--platform=browser",
      "--format=esm",
      "--define:Buffer=undefined",
      `--outfile=${outfile}`,
    ];
    run(resolve(fullPeersFixture, "node_modules", ".bin", "esbuild"), args);
    const bundled = readFileSync(outfile, "utf8");
    for (const leaked of ["CLAUDE.md", "~/swarm"]) {
      if (bundled.includes(leaked)) {
        throw new Error(
          `Browser bundle ${name}.js leaked internal doc reference "${leaked}"`
        );
      }
    }
    if (
      name === "coordination" ||
      name === "coordinationSolana" ||
      name === "coordinationApi"
    ) {
      for (const shillbotToken of [
        "approve_task",
        "claim_task",
        "submit_work",
        "verify_task",
      ]) {
        if (bundled.includes(shillbotToken)) {
          throw new Error(
            `Coordination Game browser bundle ${name}.js unexpectedly bundled Shillbot IDL token "${shillbotToken}"`
          );
        }
      }
    }
  }

  const installed = resolve(fullPeersFixture, "node_modules", "@swarm-tips", "client");
  JSON.parse(readFileSync(resolve(installed, "SBOM.spdx.json"), "utf8"));
  const binPath = `${resolve(fullPeersFixture, "node_modules", ".bin")}${delimiter}${
    process.env.PATH ?? ""
  }`;
  const help = spawnSync("vow-verify", ["--help"], {
    cwd: fullPeersFixture,
    encoding: "utf8",
    env: { ...process.env, PATH: binPath },
  });
  if (help.status !== 2 || !help.stderr.includes("Usage: vow-verify"))
    throw new Error("vow-verify command contract failed");
  const swarmTx = spawnSync(
    "swarm-tx",
    ["unknown", resolve(installed, "package.json")],
    { cwd: fullPeersFixture, encoding: "utf8", env: { ...process.env, PATH: binPath } }
  );
  if (swarmTx.status !== 1 || !swarmTx.stderr.includes("usage: swarm-tx"))
    throw new Error("swarm-tx command contract failed");

  for (const binName of ["swarm", "client"]) {
    const swarmHelp = spawnSync(binName, ["--help"], {
      cwd: fullPeersFixture,
      encoding: "utf8",
      env: { ...process.env, PATH: binPath },
    });
    if (swarmHelp.status !== 0 || !swarmHelp.stdout.includes("Usage:"))
      throw new Error(`${binName} --help command contract failed`);
  }

  const activeHandleRes = spawnSync(
    process.execPath,
    [
      "--import",
      "data:text/javascript,setInterval(()=>{},60000);",
      resolve(installed, "dist", "cli", "swarm.js"),
      "--version",
      "--json",
    ],
    { cwd: fullPeersFixture, encoding: "utf8", timeout: 4000 }
  );
  if (activeHandleRes.error || activeHandleRes.status !== 0) {
    throw new Error(
      `packed swarm CLI hung or failed with active handle: status=${activeHandleRes.status} err=${activeHandleRes.error}`
    );
  }

  const builtClaimJson = run("node", [
    "--input-type=module",
    "--eval",
    `const { buildClaim } = await import("@swarm-tips/client/shillbot");
const wallet = "11111111111111111111111111111111";
const taskPda = "SysvarRent111111111111111111111111111111111";
const built = buildClaim({
  wallet,
  network: "mainnet",
  recentBlockhash: "11111111111111111111111111111111",
  taskPda,
});
process.stdout.write(JSON.stringify({ wallet, taskPda, tx: built.unsigned_tx }));`,
  ]).stdout;
  const { wallet, taskPda, tx } = JSON.parse(builtClaimJson);
  const verifyRes = spawnSync(
    "swarm",
    [
      "tx",
      "verify",
      "--action",
      "claim",
      "--wallet",
      wallet,
      "--task-pda",
      taskPda,
      "--json",
    ],
    {
      cwd: fullPeersFixture,
      input: tx,
      encoding: "utf8",
      env: { ...process.env, PATH: binPath },
    }
  );
  if (verifyRes.status !== 0 || !JSON.parse(verifyRes.stdout).ok) {
    throw new Error(`swarm tx verify contract failed: ${verifyRes.stdout} ${verifyRes.stderr}`);
  }

  console.log(
    `verified packed client: zero-peer packages=${installedPackageCount} (<=10), cold swarm --help=${helpElapsedMs}ms, full-peer ESM/CJS/browser (${imports.length} subpaths) OK`
  );
} finally {
  rmSync(noPeersFixture, { recursive: true, force: true });
  rmSync(fullPeersFixture, { recursive: true, force: true });
}
