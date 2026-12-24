import { mkdtempSync, readFileSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { runSwarmCli } from "../src/cli/swarm.js";

describe("Claude Code & ephemeral worker CLI bootstrap", () => {
  it("swarm auth init --ephemeral creates 0600 keypair and swarm claude setup writes .mcp.json", async () => {
    const dir = mkdtempSync(join(tmpdir(), "swarm-claude-cli-"));
    const keyPath = join(dir, "worker.json");
    const payout = "11111111111111111111111111111111";

    let out1 = "";
    const rc1 = await runSwarmCli(
      ["auth", "init", "--ephemeral", "--payout", payout, "--output", keyPath, "--json"],
      {
        cwd: dir,
        stdout: {
          write: (s) => {
            out1 += s;
            return true;
          },
        },
        stderr: { write: () => true },
      },
    );
    expect(rc1).toBe(0);
    const res1 = JSON.parse(out1);
    expect(res1.ok).toBe(true);
    expect(res1.created).toBe(true);
    expect(res1.payoutTo).toBe(payout);
    expect(statSync(keyPath).mode & 0o777).toBe(0o600);
    const rawKey = JSON.parse(readFileSync(keyPath, "utf8"));
    expect(Array.isArray(rawKey)).toBe(true);
    expect(rawKey.length).toBe(64);

    let out2 = "";
    const rc2 = await runSwarmCli(["claude", "setup", "--output", keyPath, "--json"], {
      cwd: dir,
      stdout: {
        write: (s) => {
          out2 += s;
          return true;
        },
      },
      stderr: { write: () => true },
      spawn: (() => ({ status: 0 })) as never,
    });
    expect(rc2).toBe(0);
    const res2 = JSON.parse(out2);
    expect(res2.ok).toBe(true);
    expect(res2.keypairCreated).toBe(false);
    expect(res2.wallet).toBe(res1.wallet);
    expect(res2.mcpConfigWritten).toBe(true);
    const mcpJson = JSON.parse(readFileSync(join(dir, ".mcp.json"), "utf8"));
    expect(mcpJson.mcpServers["swarm-tips"].url).toBe("https://mcp.swarm.tips/mcp/code");
  });
});
