import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { defineConfig } from "vitest/config";

const rootDir = import.meta.dirname;
const hasAnvilAndEvmArtifacts =
  existsSync(join(rootDir, "evm/out/ShillbotEscrow.sol/ShillbotEscrow.json")) &&
  existsSync(
    join(rootDir, "evm/out/CoordinationGameV4.sol/CoordinationGameV4.json")
  ) &&
  existsSync(join(rootDir, "evm/out/ERC1967Proxy.sol/ERC1967Proxy.json")) &&
  spawnSync("anvil", ["--version"], { stdio: "ignore" }).status === 0;

export default defineConfig({
  test: {
    globals: true,
    environment: "node",
    testTimeout: 1_000_000,
    hookTimeout: 1_000_000,
    fileParallelism: false,
    setupFiles: ["./tests/vitest.setup.ts"],
    include: ["tests/**/*.ts", "scripts/**/*.test.ts"],
    exclude: [
      "tests/harness/**",
      "tests/helpers/**",
      "tests/fixtures/**",
      ...(process.env.RUN_LIVE_TESTS === "1" ? [] : ["tests/live/**"]),
      "tests/coordination-game/**",
      "tests/shillbot/**",
      ...(hasAnvilAndEvmArtifacts ? [] : ["tests/anvil-evm-e2e.ts"]),
      ...(process.env.ANCHOR_PROVIDER_URL
        ? []
        : [
            "tests/coordination-game.ts",
            "tests/shillbot.ts",
            "tests/solana-finalize-season.ts",
            "tests/xchain.ts",
          ]),
      "tests/vitest.setup.ts",
      "**/node_modules/**",
      "**/*.d.ts",
    ],
  },
});
