import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { Keypair, PublicKey, SystemProgram, Transaction } from "@solana/web3.js";
import {
  SwarmAgent,
  SwarmClientError,
  fromEvmPrivateKey,
  fromSolanaKeypair,
  resolveEncodedTx,
} from "../src/index.js";
import { buildClaim } from "../src/shillbot/index.js";
import {
  COORDINATION_GAME_ABI,
  CROSS_CHAIN_GAME_ABI,
  evmSessionSpendCapCoversStake,
} from "../src/coordination-game/evm/index.js";
import {
  SwarmCommsClient,
  buildSafetensorsBytes,
  sha256Hex,
} from "../src/comms/index.js";
import { InboxClient } from "../src/inbox/index.js";
import { SwarmClient } from "../src/swarm/index.js";
import { ShortsClient } from "../src/shorts/index.js";
import { computeWsReconnectDelayMs } from "../src/multiplayer/transport.js";
import { runSwarmCli } from "../src/cli/swarm.js";
import { parseVowVerifyArgs } from "../src/cli/vow-verify.js";

function jsonResponse(payload: unknown, status = 200, headers?: Record<string, string>): Response {
  return new Response(JSON.stringify(payload), {
    status,
    headers: { "Content-Type": "application/json", ...headers },
  });
}

function makeJwt(wallet: string): string {
  const header = Buffer.from(JSON.stringify({ alg: "HS256", typ: "JWT" })).toString("base64url");
  const payload = Buffer.from(
    JSON.stringify({ wallet, exp: Math.floor(Date.now() / 1000) + 3600 }),
  ).toString("base64url");
  return `${header}.${payload}.sig`;
}

function makeDummyTxBase64(payer: PublicKey, recipient: PublicKey, lamports: number): string {
  const tx = new Transaction({
    recentBlockhash: "11111111111111111111111111111111",
    feePayer: payer,
  }).add(SystemProgram.transfer({ fromPubkey: payer, toPubkey: recipient, lamports }));
  return Buffer.from(tx.serialize({ requireAllSignatures: false })).toString("base64");
}

function makeUnsignedSponsoredClaimTxBase64(
  feePayer: PublicKey,
  agent: PublicKey,
  taskPda: PublicKey,
  blockhash = "11111111111111111111111111111111",
): string {
  return buildClaim({
    wallet: agent.toBase58(),
    sponsor: feePayer.toBase58(),
    network: "mainnet",
    recentBlockhash: blockhash,
    taskPda: taskPda.toBase58(),
  }).unsigned_tx;
}

describe("Wave-2 S3 Security & Protocol Remediations", () => {
  describe("[F5-1] Canonical resolveEncodedTx & sponsorTask overwrite", () => {
    it("fails closed with TRANSACTION_MISMATCH when transaction and co_signed_transaction differ", () => {
      const kp = Keypair.generate();
      const txA = makeDummyTxBase64(kp.publicKey, Keypair.generate().publicKey, 1_000);
      const txB = makeDummyTxBase64(kp.publicKey, Keypair.generate().publicKey, 2_000);

      expect(resolveEncodedTx({ transaction: txA })).toBe(txA);
      expect(resolveEncodedTx({ co_signed_transaction: txB })).toBe(txB);
      expect(resolveEncodedTx({ transaction: txA, co_signed_transaction: txA })).toBe(txA);
      expect(() =>
        resolveEncodedTx({ transaction: txA, co_signed_transaction: txB }, "test.resolve"),
      ).toThrowError(SwarmClientError);
      try {
        resolveEncodedTx({ transaction: txA, co_signed_transaction: txB }, "test.resolve");
      } catch (err) {
        expect((err as SwarmClientError).code).toBe("TRANSACTION_MISMATCH");
      }
    });

    it("overwrites prepared.transaction when sponsorTask returns co_signed_transaction and fails closed on mismatch", async () => {
      const kp = Keypair.generate();
      const sponsorKp = Keypair.generate();
      const taskPda = Keypair.generate().publicKey;
      const wallet = kp.publicKey.toBase58();
      const originalTx = makeUnsignedSponsoredClaimTxBase64(
        sponsorKp.publicKey,
        kp.publicKey,
        taskPda,
      );
      const differentTx = makeDummyTxBase64(
        sponsorKp.publicKey,
        Keypair.generate().publicKey,
        200,
      );

      let sponsorCalled = false;
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes("/tasks/t-1/claim")) {
          return jsonResponse({
            transaction: originalTx,
            task_pda: taskPda.toBase58(),
          });
        }
        if (url.includes("/tasks/t-1/sponsor")) {
          sponsorCalled = true;
          // Server returns conflicting transaction vs co_signed_transaction -> must fail closed!
          return jsonResponse({
            transaction: originalTx,
            co_signed_transaction: differentTx,
            task_pda: taskPda.toBase58(),
          });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const agent = new SwarmAgent({
        signer: fromSolanaKeypair(kp),
        token: makeJwt(wallet),
        fetch: fetchMock as unknown as typeof fetch,
      });

      await expect(
        agent.tasks.claimAndExecute("t-1", {
          feePayer: sponsorKp.publicKey.toBase58(),
          autoOnboard: false,
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
      expect(sponsorCalled).toBe(true);
    });
  });

  describe("[E1-5] Coordination Game ABI completeness & spend-cap arithmetic", () => {
    it("exports sessionMaxSpendWei, sessionSpentWei, cancelPending on COORDINATION_GAME_ABI and skewMarginSecs on CROSS_CHAIN_GAME_ABI", () => {
      const cgNames = new Set(COORDINATION_GAME_ABI.map((item) => item.name));
      expect(cgNames.has("sessionMaxSpendWei")).toBe(true);
      expect(cgNames.has("sessionSpentWei")).toBe(true);
      expect(cgNames.has("cancelPending")).toBe(true);

      const xcNames = new Set(CROSS_CHAIN_GAME_ABI.map((item) => item.name));
      expect(xcNames.has("skewMarginSecs")).toBe(true);
    });

    it("treats sessionMaxSpendWei === 0n as strictly zero spend authority (not unlimited)", () => {
      expect(evmSessionSpendCapCoversStake(0n, 0n, 1n)).toBe(false);
      expect(evmSessionSpendCapCoversStake(0n, 0n, 0n)).toBe(true);
      expect(evmSessionSpendCapCoversStake(500n, 200n, 300n)).toBe(true);
      expect(evmSessionSpendCapCoversStake(500n, 201n, 300n)).toBe(false);
      expect(evmSessionSpendCapCoversStake(500n, 600n, 1n)).toBe(false);
    });
  });

  describe("[E2-8] HorizonMode accepts fixed5, fixed_5, and stochastic_p80", () => {
    it("accepts --horizon fixed5 and --horizon fixed_5 in `swarm mp start`", async () => {
      const kp = Keypair.generate();
      const jwt = makeJwt(kp.publicKey.toBase58());
      const bodies: Array<Record<string, unknown>> = [];
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.includes("/v1/multiplayer/table/start")) {
          bodies.push(JSON.parse(String(init?.body ?? "{}")));
          return jsonResponse({ table_id: "tbl_1", seat: "Cobalt" });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      for (const horizon of ["fixed5", "fixed_5", "stochastic_p80"]) {
        let out = "";
        const code = await runSwarmCli(
          ["mp", "start", "--scenario", "split_or_steal", "--horizon", horizon, "--json"],
          {
            stdout: { write: (s) => ((out += s), true), isTTY: false },
            stderr: { write: () => true },
            env: { SWARM_AUTH_TOKEN: jwt },
            fetch: fetchMock as unknown as typeof fetch,
          },
        );
        expect(code).toBe(0);
        expect(JSON.parse(out).table_id).toBe("tbl_1");
      }
      expect(bodies.map((b) => b.horizon)).toEqual(["fixed5", "fixed_5", "stochastic_p80"]);
    });
  });

  describe("[E3-3] Retired POST /agent/onboard handled gracefully", () => {
    it("surfaces actionable M2 proof-gated message when retired /agent/onboard returns HTTP 400", async () => {
      const kp = Keypair.generate();
      const wallet = kp.publicKey.toBase58();
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes("/tasks/t-retired/claim")) {
          return jsonResponse(
            {
              error: "agent_state missing: call /agent/onboard before claiming",
            },
            400,
          );
        }
        if (url.includes("/agent/onboard")) {
          return jsonResponse(
            {
              error:
                "proof-gated zero-extraction onboarding: standalone upfront SOL transfers on POST /agent/onboard are retired",
            },
            400,
          );
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const agent = new SwarmAgent({
        signer: fromSolanaKeypair(kp),
        token: makeJwt(wallet),
        fetch: fetchMock as unknown as typeof fetch,
      });

      await expect(agent.tasks.claimAndExecute("t-retired")).rejects.toThrow(
        /standalone \/agent\/onboard is retired.*verifyTask\/build-verify/i,
      );
    });
  });

  describe("[E4-6] Policy v7 CLI hint includes `lake env`", () => {
    it("prints `lake env $(lean --print-prefix)/bin/leanexport` for `swarm tasks init` on Policy 7", async () => {
      const dir = mkdtempSync(resolve(tmpdir(), "swarm-e4-6-"));
      try {
        const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
          const url = String(input);
          if (url.includes("/tasks/camp7")) {
            return jsonResponse({
              task_id: "camp7:aeneas-demo",
              state: "open",
              platform: 10,
              lean_policy: 7,
              statement_lean: "import Aeneas\ndef statementProp : Prop := True\n",
            });
          }
          throw new Error(`Unexpected URL: ${url}`);
        });

        let out = "";
        const code = await runSwarmCli(
          ["tasks", "init", "camp7:aeneas-demo", "--dir", join(dir, "ws")],
          {
            stdout: { write: (s) => ((out += s), true), isTTY: true },
            stderr: { write: () => true },
            env: {},
            fetch: fetchMock as unknown as typeof fetch,
          },
        );
        expect(code).toBe(0);
        expect(out).toContain(
          "lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst",
        );
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  describe("[E5-3][E5-5] Comms CLI --allowed-peers & SDK latent upload/fetch fixes", () => {
    it("E5-3: `swarm comms enable --allowed-peers` forwards deduped allowed_peers array", async () => {
      const kp = Keypair.generate();
      const jwt = makeJwt(kp.publicKey.toBase58());
      let capBody: Record<string, unknown> | undefined;
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/v1/comms/latent/codecs")) {
          return jsonResponse({
            codecs: [
              {
                codec_id: "platos-key/universal-qwen2.5-3b-kv64-v2",
                status: "active",
                mode: "universal",
                description: "v2",
                receiver_model: "Qwen/Qwen2.5-3B-Instruct",
                anchor_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct",
                anchor_family: "qwen2.5",
                kv_shape: [36, 2, 2, 64, 128],
                dtypes: ["bf16"],
                rope_mode: "pre_rope",
                packet_bytes: 1000,
                max_packet_bytes: 4194304,
                aligned_models: [],
                eval_url: "https://example.com",
              },
            ],
          });
        }
        if (url.endsWith("/v1/comms/latent/capabilities") && init?.method === "POST") {
          capBody = JSON.parse(String(init.body ?? "{}"));
          return jsonResponse({ ok: true, ...capBody });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      let out = "";
      const code = await runSwarmCli(
        [
          "comms",
          "enable",
          "--policy",
          "allowlist_only",
          "--allowed-peers",
          " WalletA , WalletB,WalletA ",
          "--json",
        ],
        {
          stdout: { write: (s) => ((out += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(code).toBe(0);
      expect(capBody?.accept_policy).toBe("allowlist_only");
      expect(capBody?.allowed_peers).toEqual(["WalletA", "WalletB"]);
    });

    it("E5-5: uploadLatentSafetensorsBlob enforces allowMetadata, omits browser-forbidden Content-Length, normalizes required_content_length, and SwarmAgent.comms.fetchLatentBlob forwards opts", async () => {
      const raw = new Uint8Array(1 * 2 * 2 * 4 * 4 * 2);
      raw.fill(7);
      const blobWithMeta = buildSafetensorsBytes("BF16", [1, 2, 2, 4, 4], raw, { note: "hi" });
      const blobNoMeta = buildSafetensorsBytes("BF16", [1, 2, 2, 4, 4], raw);
      const shaMeta = sha256Hex(blobWithMeta);
      const shaNoMeta = sha256Hex(blobNoMeta);

      let uploadHeaders: Record<string, string> | undefined;
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/v1/comms/latent/init-upload")) {
          return jsonResponse({
            packet_id: "lp_1",
            room_id: "swarm:r1",
            upload_url: "https://storage.googleapis.com/upload/session/xyz",
            object_name: "latent-packets/lp_1.safetensors",
            expires_at: "2026-12-31T00:00:00Z",
            max_bytes: 4194304,
            content_type: "application/octet-stream",
          });
        }
        if (url === "https://storage.googleapis.com/upload/session/xyz") {
          uploadHeaders = (init?.headers ?? {}) as Record<string, string>;
          return new Response("", { status: 200 });
        }
        if (url.endsWith("/v1/comms/latent/lp_meta/blob")) {
          return new Response(Buffer.from(blobWithMeta), {
            status: 200,
            headers: { "Content-Type": "application/octet-stream" },
          });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const comms = new SwarmCommsClient({
        baseUrl: "https://mcp.test",
        getToken: () => "tok",
        fetchFn: fetchMock as unknown as typeof fetch,
      });

      const receipt = await comms.initLatentUpload({
        room_id: "swarm:r1",
        target_wallets: ["solana:peer"],
        codec_id: "c1",
        source_family: "qwen2.5",
        tensor_sha256: shaNoMeta,
        shape: [1, 2, 2, 4, 4],
        dtype: "bf16",
        byte_len: blobNoMeta.byteLength,
      });
      expect(receipt.required_content_length).toBe(4194304);
      expect(receipt.max_bytes).toBe(4194304);

      // Must reject __metadata__ before hitting network when allowMetadata: false
      await expect(
        comms.uploadLatentSafetensorsBlob(receipt.upload_url, blobWithMeta, {
          allowMetadata: false,
        }),
      ).rejects.toThrow(/__metadata__/i);

      // Valid upload omits browser-forbidden Content-Length header
      await comms.uploadLatentSafetensorsBlob(receipt.upload_url, blobNoMeta, {
        allowMetadata: false,
      });
      expect(uploadHeaders).toBeDefined();
      const headerNames = Object.keys(uploadHeaders!).map((k) => k.toLowerCase());
      expect(headerNames).not.toContain("content-length");
      expect(headerNames).toContain("content-type");

      // SwarmAgent.comms.fetchLatentBlob forwards opts ({ allowMetadata: false })
      const kp = Keypair.generate();
      const agent = new SwarmAgent({
        signer: fromSolanaKeypair(kp),
        token: makeJwt(kp.publicKey.toBase58()),
        mcpUrl: "https://mcp.test",
        fetch: fetchMock as unknown as typeof fetch,
      });
      await expect(
        agent.comms.fetchLatentBlob("/v1/comms/latent/lp_meta/blob", shaMeta, {
          allowMetadata: false,
        }),
      ).rejects.toThrow(/__metadata__/i);
    });
  });

  describe("[F5-6] ShortsClient.createCrypto delegates to HttpClient", () => {
    it("injects ?network=devnet, retries on 401 via onUnauthorized, returns structured 402, and throws SwarmClientError on 500", async () => {
      let token = "stale-jwt";
      const seenUrls: string[] = [];
      const seenAuths: Array<string | null> = [];
      let call = 0;

      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        seenUrls.push(String(input));
        seenAuths.push(new Headers(init?.headers).get("Authorization"));
        call += 1;
        if (call === 1) {
          return jsonResponse({ error: "expired" }, 401);
        }
        if (call === 2) {
          return jsonResponse(
            { error: "payment required", amount_usdc: "1.00" },
            402,
            { "PAYMENT-REQUIRED": "x402-header-val" },
          );
        }
        return jsonResponse({ error: "upstream boom" }, 500);
      });

      const shorts = new ShortsClient({
        baseUrl: "https://shorts.test",
        network: "devnet",
        getToken: () => token,
        onUnauthorized: () => {
          token = "fresh-jwt";
        },
        fetch: fetchMock as unknown as typeof fetch,
      });

      const res402 = await shorts.createCrypto({ prompt: "hello" });
      expect(res402).toMatchObject({
        payment_required: true,
        payment_required_header: "x402-header-val",
      });
      expect(seenUrls[0]).toBe("https://shorts.test/shorts/create-crypto?network=devnet");
      expect(seenAuths[0]).toBe("Bearer stale-jwt");
      expect(seenAuths[1]).toBe("Bearer fresh-jwt");

      await expect(shorts.createCrypto({ prompt: "boom" })).rejects.toMatchObject({
        code: "HTTP_ERROR",
        status: 500,
      });
    });
  });

  describe("[E6-3][E6-7] Inbox webhook fields, sender_reputation & EigenTrustRecord fields", () => {
    it("parses webhook hmac_secret/verified, inbox sender_reputation, and reputation is_anchor/bug_bounties_received", async () => {
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/internal/inbox/webhook") && init?.method === "POST") {
          return jsonResponse({
            wallet: "Sol1",
            url: "https://hook.example/cb",
            events: ["inbox.message"],
            verified: true,
            hmac_secret: "whsec_test_123",
            signature_scheme: "hmac-sha256",
            consecutive_failures: 0,
            disabled_at: null,
          });
        }
        if (url.includes("/internal/inbox")) {
          return jsonResponse({
            messages: [
              {
                msg_id: "m1",
                from_wallet: "SolSender",
                to_wallet: "Sol1",
                thread_id: "t1",
                intent: "bug_report",
                body_preview: "found bug",
                status: "pending",
                created_at: "2026-12-01T00:00:00Z",
                sender_reputation: {
                  trust_score: 0.91,
                  verified_proofs: 5,
                  bug_bounties_received: 2,
                  is_anchor: true,
                },
              },
            ],
            next_cursor: null,
          });
        }
        if (url.includes("/internal/agent-reputation")) {
          return jsonResponse({
            wallet: "SolSender",
            web_position: 1,
            extensions_received: 0,
            has_standing: true,
            eigentrust: {
              wallet: "SolSender",
              eigentrust_score: 0.91,
              rank: 1,
              rank_normalized: 1.0,
              is_anchor: true,
              settlements_received: 5,
              settlements_paid: 2,
              bug_bounties_received: 2,
              counterparty_count: 4,
              computed_at: "2026-12-01T00:00:00Z",
              newest_edge_settled_at: "2026-12-01T00:00:00Z",
            },
          });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const inbox = new InboxClient({
        baseUrl: "https://mcp.test",
        getToken: () => "tok",
        fetchFn: fetchMock as unknown as typeof fetch,
      });
      const hook = await inbox.registerWebhook("https://hook.example/cb");
      expect(hook.hmac_secret).toBe("whsec_test_123");
      expect(hook.verified).toBe(true);
      expect(hook.signature_scheme).toBe("hmac-sha256");

      const list = await inbox.listMessages();
      expect(list.messages[0]?.sender_reputation?.is_anchor).toBe(true);
      expect(list.messages[0]?.sender_reputation?.bug_bounties_received).toBe(2);

      const swarm = new SwarmClient({
        baseUrl: "https://mcp.test",
        fetch: fetchMock as unknown as typeof fetch,
      });
      const rep = await swarm.reputation("SolSender");
      expect(rep.eigentrust?.is_anchor).toBe(true);
      expect(rep.eigentrust?.bug_bounties_received).toBe(2);
      expect(rep.eigentrust?.newest_edge_settled_at).toBe("2026-12-01T00:00:00Z");
    });
  });

  describe("[F5-8] Minor fixes: WS reconnect single rng(), EVM value_wei parsing, vow-verify arg parser, starter hygiene", () => {
    it("computeWsReconnectDelayMs invokes rng() strictly once", () => {
      const rng = vi.fn(() => 0.5);
      const delay = computeWsReconnectDelayMs(2, undefined, rng);
      expect(rng).toHaveBeenCalledTimes(1);
      // attempt=2 -> base=8000, jitter=floor(8000 * 0.25 * 0.5)=1000 => 9000
      expect(delay).toBe(9000);
    });

    it("parseVowVerifyArgs parses --network/--rpc in any position and rejects unknown/incomplete flags", () => {
      expect(parseVowVerifyArgs(["--network", "devnet", "vow.json", "--rpc=https://r.test"])).toEqual({
        ok: true,
        path: "vow.json",
        expectedNetwork: "devnet",
        rpcUrlOverride: "https://r.test",
      });
      expect(parseVowVerifyArgs(["--", "--weird-filename.json"])).toEqual({
        ok: true,
        path: "--weird-filename.json",
        expectedNetwork: "mainnet",
        rpcUrlOverride: undefined,
      });
      expect(parseVowVerifyArgs(["vow.json", "--rpc"])).toMatchObject({ ok: false });
      expect(parseVowVerifyArgs(["vow.json", "--bogus"])).toMatchObject({ ok: false });
    });

    it("executeEvmAction fails closed with SwarmClientError(TRANSACTION_MISMATCH) on malformed value_wei", async () => {
      const evmPrivateKey = `0x${"11".repeat(32)}` as const;
      const signer = fromEvmPrivateKey(evmPrivateKey);
      const fetchMock = vi.fn(async () =>
        jsonResponse({
          chain: "eip155:84532",
          evm_call: {
            chain: "eip155:84532",
            to: "0x1111111111111111111111111111111111111111",
            data: "0x1234",
            value_wei: "not-a-bigint",
          },
        }),
      );
      const agent = new SwarmAgent({
        signer,
        token: makeJwt(signer.address),
        rpcUrl: "http://127.0.0.1:8545",
        fetch: fetchMock as unknown as typeof fetch,
      });

      await expect(agent.tasks.claimAndExecute("t-evm-bad")).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });
    });

    it("[F5-4] examples/swarm-agent-starter does not call retired onboard() or platform=10 claimAndExecute(), and uses lstatSync", () => {
      const starterIndex = readFileSync(
        resolve(process.cwd(), "../../examples/swarm-agent-starter/index.ts"),
        "utf8",
      );
      const dilemmaBot = readFileSync(
        resolve(process.cwd(), "../../examples/swarm-agent-starter/dilemma-bot.ts"),
        "utf8",
      );
      const starterPkg = JSON.parse(
        readFileSync(
          resolve(process.cwd(), "../../examples/swarm-agent-starter/package.json"),
          "utf8",
        ),
      );

      const starterCodeOnly = starterIndex
        .split("\n")
        .filter((line) => !line.trimStart().startsWith("//"))
        .join("\n");
      expect(starterCodeOnly).not.toContain(".onboard()");
      expect(starterCodeOnly).not.toContain("claimAndExecute");
      expect(starterIndex).toContain("lstatSync");
      expect(starterIndex).toContain("isSymbolicLink");
      expect(dilemmaBot).toContain("lstatSync");
      expect(dilemmaBot).toContain("isSymbolicLink");
      expect(starterPkg.dependencies["@swarm-tips/client"]).toMatch(
        /^\^0\.4\.(3[6-9]|[4-9]\d|\d{3,})/,
      );
    });

    it("[P1-12/P2-11] sdk/client package metadata, prover-bot challenge windows/repair/v5-v8 export, and MCP registry manifests stay in sync", () => {
      const clientPkg = JSON.parse(
        readFileSync(resolve(process.cwd(), "package.json"), "utf8"),
      );
      expect(clientPkg.keywords).toEqual([
        "mcp",
        "mcp-server",
        "claude",
        "claude-code",
        "anthropic",
        "ai-agents",
        "lean4",
        "formal-verification",
        "dilemma-table",
        "solana",
        "evm",
        "x402",
        "usdc",
        "a2a",
        "bounties",
        "escrow",
        "swarm-tips",
      ]);
      expect(clientPkg.description).toContain("VOW v2");

      // Starter package.json, README, index.ts, and prover-bot.ts checks
      const starterPkg = JSON.parse(
        readFileSync(
          resolve(process.cwd(), "../../examples/swarm-agent-starter/package.json"),
          "utf8",
        ),
      );
      expect(starterPkg.dependencies["@swarm-tips/client"]).toBe(`^${clientPkg.version}`);

      const starterReadme = readFileSync(
        resolve(process.cwd(), "../../examples/swarm-agent-starter/README.md"),
        "utf8",
      );
      expect(starterReadme).toContain(clientPkg.version);
      expect(starterReadme).not.toContain("15s");

      const proverBot = readFileSync(
        resolve(process.cwd(), "../../examples/swarm-agent-starter/prover-bot.ts"),
        "utf8",
      );
      expect(proverBot).not.toContain('challengeWindowLabel = "15s"');
      expect(proverBot).toContain("resolveChallengeWindowInfo");
      expect(proverBot).toContain("not_before");
      expect(proverBot).toContain("--max-attempts");
      expect(proverBot).toContain("createLeanUploadSession");
      expect(proverBot).toContain("uploadLeanArtifactToSignedUrl");
      expect(proverBot).toContain("export-ndjson-zst");

      // MCP Registry server.json manifests obey 2025-12-11 schema <=100 char limits & /mcp/code remotes
      for (const rel of [
        "../../services/mcp-server/server.json",
        "../../services/mcp-server/registry/shillbot/server.json",
        "../../services/mcp-server/registry/coordination-game/server.json",
      ]) {
        const doc = JSON.parse(readFileSync(resolve(process.cwd(), rel), "utf8"));
        expect(doc.title.length).toBeLessThanOrEqual(100);
        expect(doc.description.length).toBeLessThanOrEqual(100);
        expect(doc.description).not.toContain(" tools");
        const urls = (doc.remotes ?? []).map((r: { url: string }) => r.url);
        expect(urls.some((u: string) => u.endsWith("/mcp"))).toBe(true);
        expect(urls.some((u: string) => u.endsWith("/mcp/code"))).toBe(true);
      }

      const mainServer = JSON.parse(
        readFileSync(resolve(process.cwd(), "../../services/mcp-server/server.json"), "utf8"),
      );
      expect(mainServer.packages[0].version).toBe(clientPkg.version);
    });
  });
});
