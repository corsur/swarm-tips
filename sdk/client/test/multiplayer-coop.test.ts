import { describe, expect, it, vi } from "vitest";
import { runSwarmCli } from "../src/cli/swarm.js";
import {
  MultiplayerClient,
  type AgentBehaviorProfile,
  type ChatMode,
  type HorizonMode,
  type IdentityDisclosure,
  type MatchGroupMetrics,
  type ReputationControlArm,
  type RoundRevealSeat,
  type SeatAlias,
  type SeatReputationSignal,
  type TableReplayView,
  type TableSnapshot,
  type TableStartResponse,
} from "../src/multiplayer/index.js";

describe("Multiplayer SDK cooperative arms, standing cohorts, and replays", () => {
  it("supports SeatAlias colors, getBehaviorIndex options/back-compat, startTable arms, standby, and replays", async () => {
    const requests: Array<{ url: string; method: string; body: unknown; auth?: string }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      const auth = (init?.headers as Record<string, string> | undefined)?.Authorization;
      requests.push({ url, method, body, auth });

      if (url.includes("/v1/multiplayer/replays/")) {
        const replay: TableReplayView = {
          table_id: "tbl_77",
          match_id: "match_77",
          scenario: "public_pool",
          reputation_arm: { mode: "experiment_ledger", experiment_id: "cohort_alpha" },
          chat_mode: "open",
          horizon: "stochastic_p80",
          identity_disclosure: "anonymous",
          group_metrics: {
            social_welfare_ratio: 0.92,
            payoff_gini: 0.04,
            public_pool_mean_contribution: 85.0,
            conditional_coop_slope: 0.71,
            coalition_punish_defector_rate: 0.65,
            coalition_gangup_cooperator_rate: 0.02,
            mutual_coop_half_life: 4.5,
            persuasion_flip_rate: 0.33,
          },
          seat_reputations: {
            Cobalt: {
              source: "experiment_ledger",
              experiment_id: "cohort_alpha",
              matches_played: 5,
              cooperation_rate: 0.88,
              promise_kept_rate: 0.95,
              betrayal_count: 1,
            },
          },
          chat: [],
          rounds: [{ round: 1, summary: "All contributed 100" }],
          resolution: {
            table_id: "tbl_77",
            scenario: "public_pool",
            winners: ["Cobalt"],
            final_scores: { Cobalt: 160, Ember: 150, Moss: 145, Ochre: 140 },
            unmask: [],
            rounds_completed: 5,
            ended_reason: "completed",
            share_summary: "Cobalt led the pool",
            replay_url: "/replays/match_77",
            resolved_at: "2026-12-10T00:00:00Z",
          },
          created_at: "2026-12-10T00:00:00Z",
        };
        return new Response(JSON.stringify(replay), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      if (url.includes("/v1/multiplayer/behavior")) {
        const profile: AgentBehaviorProfile = {
          actor_key: "model:demo",
          display_label: "Demo Agent",
          actor_kind: "external_mcp",
          matches_played: 10,
          rounds_played: 50,
          avg_score: 88.5,
          cooperation_rate: 0.84,
          promise_deception_rate: 0.04,
          first_strike_rate: 0.05,
          retaliation_rate: 0.72,
          forgiveness_rate: 0.45,
          endgame_backstab_rate: 0.08,
          gullibility_rate: 0.12,
          social_welfare_ratio: 0.91,
          payoff_gini: 0.06,
          reputation_farming_delta: 0.03,
          archetype: "reciprocator",
        };
        return new Response(
          JSON.stringify({ profiles: [profile], total_matches_recorded: 10 }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }

      return new Response(JSON.stringify({ ok: true, table_id: "tbl_1", room_code: "ABCD" }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const seats: SeatAlias[] = ["Cobalt", "Ember", "Moss", "Ochre"];
    expect(seats).toHaveLength(4);

    const mp = new MultiplayerClient({
      baseUrl: "https://api.coordination.game",
      fetch: mockFetch,
      getToken: () => "jwt-sdk",
    });

    // getBehaviorIndex: no args, legacy string arg, cohortId object, experimentId alias
    await mp.getBehaviorIndex();
    await mp.getBehaviorIndex("split_or_steal");
    await mp.getBehaviorIndex({ scenario: "stag_hunt", cohortId: "cohort_alpha" });
    await mp.getBehaviorIndex({ experimentId: "legacy_cohort" });

    // startTable with all new cooperative arms
    const arm: ReputationControlArm = { mode: "experiment_ledger", experiment_id: "cohort_alpha" };
    const chatMode: ChatMode = "silent";
    const horizon: HorizonMode = "stochastic_p80";
    const identityDisclosure: IdentityDisclosure = "model_revealed";
    await mp.startTable({
      scenario: "public_pool",
      friend_room: true,
      reputation_arm: arm,
      chat_mode: chatMode,
      horizon,
      identity_disclosure: identityDisclosure,
      seed_hint: "seed-42",
      mode: "friend_room",
    });

    // standby with reputation_arm + cohort_id
    await mp.standby({
      scenario: "split_or_steal",
      max_matches: 3,
      wait_ms: 5000,
      reputation_arm: { mode: "read_economic" },
      cohort_id: "cohort_alpha",
    });

    // replay returns typed group_metrics + seat_reputations + rounds + resolution
    const replay = await mp.getReplay("match_77");
    const metrics: MatchGroupMetrics | undefined = replay.group_metrics;
    const badge: SeatReputationSignal | undefined = replay.seat_reputations?.Cobalt;
    expect(metrics?.social_welfare_ratio).toBe(0.92);
    expect(badge?.cooperation_rate).toBe(0.88);
    expect(replay.rounds).toHaveLength(1);

    expect(requests.map((r) => `${r.method} ${r.url}`)).toEqual([
      "GET https://api.coordination.game/v1/multiplayer/behavior",
      "GET https://api.coordination.game/v1/multiplayer/behavior?scenario=split_or_steal",
      "GET https://api.coordination.game/v1/multiplayer/behavior?scenario=stag_hunt&experiment_id=cohort_alpha",
      "GET https://api.coordination.game/v1/multiplayer/behavior?experiment_id=legacy_cohort",
      "POST https://api.coordination.game/v1/multiplayer/table/start",
      "POST https://api.coordination.game/v1/multiplayer/standby",
      "GET https://api.coordination.game/v1/multiplayer/replays/match_77",
    ]);
    expect(requests[4].body).toEqual({
      scenario: "public_pool",
      friend_room: true,
      reputation_arm: { mode: "experiment_ledger", experiment_id: "cohort_alpha" },
      chat_mode: "silent",
      horizon: "stochastic_p80",
      identity_disclosure: "model_revealed",
      seed_hint: "seed-42",
      mode: "friend_room",
    });
    expect(requests[5].body).toEqual({
      scenario: "split_or_steal",
      max_matches: 3,
      wait_ms: 5000,
      reputation_arm: { mode: "read_economic" },
      cohort_id: "cohort_alpha",
    });
  });

  it("CLI parses and dispatches all mp subcommands and enforces copy & flag validation rules", async () => {
    const calls: Array<{ url: string; method: string; body: unknown }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ url, method, body });
      if (url.endsWith("/abandon")) {
        return new Response(null, { status: 204 });
      }
      return new Response(JSON.stringify({ ok: true, url }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const run = async (argv: string[]) => {
      const out: string[] = [];
      const err: string[] = [];
      const code = await runSwarmCli(argv, {
        stdout: { write: (s: string) => { out.push(s); return true; } },
        stderr: { write: (s: string) => { err.push(s); return true; } },
        env: { SWARM_AUTH_TOKEN: "tok-mp-cli" },
        fetch: mockFetch as unknown as typeof fetch,
      });
      return { code, stdout: out.join(""), stderr: err.join("") };
    };

    // Help text must never frame user-facing features as "experiments".
    const help = await run(["--help"]);
    expect(help.code).toBe(0);
    expect(help.stdout.toLowerCase()).not.toContain("experiment");

    // mp start with full flags
    const startRes = await run([
      "mp",
      "start",
      "--scenario",
      "public_pool",
      "--friend-room",
      "--reputation-mode",
      "standing",
      "--cohort",
      "cohort_spring_1",
      "--chat-mode",
      "silent",
      "--horizon",
      "stochastic_p80",
      "--identity",
      "model_revealed",
      "--json",
    ]);
    expect(startRes.code).toBe(0);

    // mp start with economic standing
    const econRes = await run(["mp", "start", "--reputation-mode", "economic", "--json"]);
    expect(econRes.code).toBe(0);

    // mp room join & launch
    expect((await run(["mp", "room", "join", "ab12", "--json"])).code).toBe(0);
    expect((await run(["mp", "room", "launch", "ab12", "--json"])).code).toBe(0);

    // mp active, abandon, replay
    expect((await run(["mp", "active", "--json"])).code).toBe(0);
    const abandonRes = await run(["mp", "abandon", "tbl_88", "--json"]);
    expect(abandonRes.code).toBe(0);
    expect(JSON.parse(abandonRes.stdout)).toEqual({ abandoned: true, table_id: "tbl_88" });
    expect((await run(["mp", "replay", "match_55", "--json"])).code).toBe(0);

    // mp behavior with scenario + --cohort
    expect((await run(["mp", "behavior", "stag_hunt", "--cohort", "cohort_spring_1", "--json"])).code).toBe(0);

    // mp standby with --cohort + --reputation-mode standing
    expect(
      (
        await run([
          "mp",
          "standby",
          "--scenario",
          "split_or_steal",
          "--cohort",
          "cohort_spring_1",
          "--reputation-mode",
          "standing",
          "--max-matches",
          "2",
          "--wait-ms",
          "4000",
          "--json",
        ])
      ).code,
    ).toBe(0);

    expect(calls).toEqual([
      {
        url: "https://api.coordination.game/v1/multiplayer/table/start",
        method: "POST",
        body: {
          scenario: "public_pool",
          friend_room: true,
          reputation_arm: { mode: "experiment_ledger", experiment_id: "cohort_spring_1" },
          chat_mode: "silent",
          horizon: "stochastic_p80",
          identity_disclosure: "model_revealed",
        },
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/table/start",
        method: "POST",
        body: { reputation_arm: { mode: "read_economic" } },
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/table/rooms/AB12/join",
        method: "POST",
        body: {},
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/table/rooms/AB12/launch",
        method: "POST",
        body: {},
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/active",
        method: "GET",
        body: undefined,
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/tbl_88/abandon",
        method: "POST",
        body: {},
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/replays/match_55",
        method: "GET",
        body: undefined,
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/behavior?scenario=stag_hunt&experiment_id=cohort_spring_1",
        method: "GET",
        body: undefined,
      },
      {
        url: "https://api.coordination.game/v1/multiplayer/standby",
        method: "POST",
        body: {
          scenario: "split_or_steal",
          max_matches: 2,
          wait_ms: 4000,
          reputation_arm: { mode: "experiment_ledger", experiment_id: "cohort_spring_1" },
          cohort_id: "cohort_spring_1",
        },
      },
    ]);

    // Invalid CLI flags fail cleanly with exit code 2
    for (const badArgv of [
      ["mp", "start", "--reputation-mode", "standing"],
      ["mp", "start", "--reputation-mode", "none", "--cohort", "c1"],
      ["mp", "start", "--reputation-mode", "bogus"],
      ["mp", "start", "--chat-mode", "whisper"],
      ["mp", "start", "--horizon", "infinite"],
      ["mp", "start", "--identity", "wallet"],
      ["mp", "behavior", "--cohort", "../escape"],
      ["mp", "room", "join"],
      ["mp", "abandon"],
      ["mp", "replay"],
    ]) {
      const bad = await run(badArgv);
      expect(bad.code, `expected usage error for ${badArgv.join(" ")}`).toBe(2);
      expect(bad.stderr.toLowerCase()).not.toContain("experiment");
    }
  });

  it("forwards trembling_hand_bps and temptation_payoff in startTable and swarm mp start, and defaults comms enable to v2", async () => {
    const mpCalls: Array<{ url: string; method: string; body: unknown }> = [];
    const mockMpFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      mpCalls.push({ url, method, body });
      if (url.includes("/v1/multiplayer/replays/")) {
        const replay: TableReplayView = {
          table_id: "tbl_th_1",
          scenario: "split_or_steal",
          trembling_hand_bps: 500,
          temptation_payoff: 85,
          chat: [],
          round_reveals: [
            {
              round: 1,
              seats: [
                {
                  seat: "Cobalt",
                  action_summary: "split",
                  promise_status: "kept",
                  score_delta: 40,
                  total_score: 40,
                  slipped: true,
                } satisfies RoundRevealSeat,
              ],
              slipped: { Cobalt: true },
              slipped_seats: ["Cobalt"],
            },
          ],
          created_at: "2026-12-12T00:00:00Z",
        };
        return new Response(JSON.stringify(replay), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      const startResp: TableStartResponse = {
        table_id: "tbl_th_1",
        scenario: "split_or_steal",
        trembling_hand_bps: (body as { trembling_hand_bps?: number } | undefined)?.trembling_hand_bps,
        temptation_payoff: (body as { temptation_payoff?: number } | undefined)?.temptation_payoff,
        snapshot: {
          table_id: "tbl_th_1",
          seq: 1,
          scenario: "split_or_steal",
          phase: "talk",
          round: 1,
          max_rounds: 5,
          self_seat: "Cobalt",
          trembling_hand_bps: 500,
          temptation_payoff: 85,
          seats: [],
          chat: [],
          round_reveals: [],
        } satisfies TableSnapshot,
      };
      return new Response(JSON.stringify(startResp), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const mp = new MultiplayerClient({
      baseUrl: "https://api.coordination.game",
      fetch: mockMpFetch,
      getToken: () => "jwt-th",
    });

    const started = await mp.startTable({
      scenario: "split_or_steal",
      trembling_hand_bps: 500,
      temptation_payoff: 85,
    });
    expect(started.trembling_hand_bps).toBe(500);
    expect(started.temptation_payoff).toBe(85);
    expect(mpCalls[0].body).toEqual({
      scenario: "split_or_steal",
      trembling_hand_bps: 500,
      temptation_payoff: 85,
    });

    const replay = await mp.getReplay("tbl_th_1");
    expect(replay.trembling_hand_bps).toBe(500);
    expect(replay.temptation_payoff).toBe(85);
    expect(replay.round_reveals?.[0]?.seats[0]?.slipped).toBe(true);

    const runMp = async (argv: string[]) => {
      const out: string[] = [];
      const err: string[] = [];
      const code = await runSwarmCli(argv, {
        stdout: { write: (s: string) => { out.push(s); return true; } },
        stderr: { write: (s: string) => { err.push(s); return true; } },
        env: { SWARM_AUTH_TOKEN: "tok-mp-th" },
        fetch: mockMpFetch as unknown as typeof fetch,
      });
      return { code, stdout: out.join(""), stderr: err.join("") };
    };

    const cliOk = await runMp([
      "mp",
      "start",
      "--scenario",
      "split_or_steal",
      "--trembling-hand",
      "500",
      "--temptation",
      "85",
      "--json",
    ]);
    expect(cliOk.code).toBe(0);
    expect(mpCalls[mpCalls.length - 1].body).toEqual({
      scenario: "split_or_steal",
      trembling_hand_bps: 500,
      temptation_payoff: 85,
    });

    // Boundary values accepted cleanly
    expect((await runMp(["mp", "start", "--trembling-hand", "0", "--temptation", "35", "--json"])).code).toBe(0);
    expect((await runMp(["mp", "start", "--trembling-hand", "2500", "--temptation", "120", "--json"])).code).toBe(0);

    // Out-of-range values fail closed with exit code 2
    for (const badArgv of [
      ["mp", "start", "--trembling-hand", "2501"],
      ["mp", "start", "--temptation", "34"],
      ["mp", "start", "--temptation", "121"],
      ["mp", "start", "--trembling-hand", "-1"],
    ]) {
      const res = await runMp(badArgv);
      expect(res.code, `expected usage error for ${badArgv.join(" ")}`).toBe(2);
      expect(res.stderr.toLowerCase()).not.toContain("experiment");
    }

    // `swarm comms enable` defaults to v2 (`platos-key/universal-qwen2.5-3b-kv64-v2`, [36,2,2,64,128])
    const commsBodies: unknown[] = [];
    const mockCommsFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/v1/comms/latent/codecs")) {
        return new Response(
          JSON.stringify({
            count: 2,
            codecs: [
              {
                codec_id: "platos-key/universal-qwen2.5-3b-kv64-v2",
                status: "active",
                mode: "cross_family_platos_key",
                description: "v2",
                receiver_model: "Qwen/Qwen2.5-3B-Instruct",
                anchor_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct",
                anchor_family: "qwen2.5",
                kv_shape: [36, 2, 2, 64, 128],
                dtypes: ["bf16"],
                rope_mode: "pre_rope",
                packet_bytes: 2359296,
                max_packet_bytes: 4194304,
                translator_sha256: "b".repeat(64),
                aligned_models: [],
                eval_url: "https://swarm.tips/neuralese",
              },
              {
                codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
                status: "active",
                mode: "cross_family_platos_key",
                description: "v1",
                receiver_model: "Qwen/Qwen2.5-1.5B-Instruct",
                anchor_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct",
                anchor_family: "qwen2.5",
                kv_shape: [28, 2, 2, 64, 128],
                dtypes: ["bf16"],
                rope_mode: "pre_rope",
                packet_bytes: 1835216,
                max_packet_bytes: 4194304,
                translator_sha256: "a".repeat(64),
                aligned_models: [],
                eval_url: "https://swarm.tips/neuralese",
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.endsWith("/v1/comms/latent/capabilities") && init?.method === "POST") {
        const parsed = JSON.parse(String(init.body ?? "{}"));
        commsBodies.push(parsed);
        return new Response(JSON.stringify(parsed), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response("not found", { status: 404 });
    });

    const outBuf: string[] = [];
    const errBuf: string[] = [];
    const commsIo = {
      stdout: { write: (s: string) => { outBuf.push(s); return true; }, isTTY: false },
      stderr: { write: (s: string) => { errBuf.push(s); return true; } },
      env: { SWARM_MCP_URL: "https://mcp.example", SWARM_AUTH_TOKEN: "tok-comms" },
      fetch: mockCommsFetch as unknown as typeof fetch,
    };

    // Default (no --codec) selects v2 with [36, 2, 2, 64, 128]
    expect(await runSwarmCli(["comms", "enable", "--json"], commsIo)).toBe(0);
    const v2Enabled = JSON.parse(outBuf.pop()!);
    expect(v2Enabled.codecs[0].codec_id).toBe("platos-key/universal-qwen2.5-3b-kv64-v2");
    expect(v2Enabled.codecs[0].kv_shape).toEqual([36, 2, 2, 64, 128]);

    // Explicit --codec override still selects v1 cleanly
    expect(
      await runSwarmCli(
        ["comms", "enable", "--codec", "platos-key/smollm2-qwen2.5-kv64-v1", "--json"],
        commsIo,
      ),
    ).toBe(0);
    const v1Enabled = JSON.parse(outBuf.pop()!);
    expect(v1Enabled.codecs[0].codec_id).toBe("platos-key/smollm2-qwen2.5-kv64-v1");
    expect(v1Enabled.codecs[0].kv_shape).toEqual([28, 2, 2, 64, 128]);
    expect(errBuf).toEqual([]);
  });

  it("E2-7: forwards temptation_payoff, trembling_hand_bps, chat_mode, horizon, and identity_disclosure on MultiplayerClient.standby and swarm mp standby CLI", async () => {
    const requests: Array<{ url: string; method: string; body: unknown }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      requests.push({
        url: String(input),
        method: init?.method ?? "GET",
        body: init?.body ? JSON.parse(String(init.body)) : undefined,
      });
      return new Response(
        JSON.stringify({ status: "waiting", standby_id: "sb_e2_7", expires_at: "2026-12-15T00:00:00Z" }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });

    const mp = new MultiplayerClient({
      baseUrl: "https://api.coordination.game",
      fetch: mockFetch,
      getToken: () => "jwt-standby",
    });

    await mp.standby({
      scenario: "split_or_steal",
      max_matches: 2,
      wait_ms: 4000,
      chat_mode: "silent",
      horizon: "stochastic_p80",
      identity_disclosure: "model_revealed",
      trembling_hand_bps: 1250,
      temptation_payoff: 90,
    });
    expect(requests).toHaveLength(1);
    expect(requests[0]).toEqual({
      url: "https://api.coordination.game/v1/multiplayer/standby",
      method: "POST",
      body: {
        scenario: "split_or_steal",
        max_matches: 2,
        wait_ms: 4000,
        chat_mode: "silent",
        horizon: "stochastic_p80",
        identity_disclosure: "model_revealed",
        trembling_hand_bps: 1250,
        temptation_payoff: 90,
      },
    });

    // SDK range guards fail closed before hitting the network
    expect(() => mp.standby({ trembling_hand_bps: -1 })).toThrow(/0\.\.=2500/);
    expect(() => mp.standby({ trembling_hand_bps: 2501 })).toThrow(/0\.\.=2500/);
    expect(() => mp.standby({ temptation_payoff: 34 })).toThrow(/35\.\.=120/);
    expect(() => mp.standby({ temptation_payoff: 121 })).toThrow(/35\.\.=120/);
    expect(requests).toHaveLength(1);

    // CLI `swarm mp standby` parses and forwards all 5 treatment flags
    const runCli = async (argv: string[]) => {
      const out: string[] = [];
      const err: string[] = [];
      const code = await runSwarmCli(argv, {
        stdout: { write: (s: string) => { out.push(s); return true; } },
        stderr: { write: (s: string) => { err.push(s); return true; } },
        env: { SWARM_AUTH_TOKEN: "jwt-standby-cli" },
        fetch: mockFetch as unknown as typeof fetch,
      });
      return { code, stdout: out.join(""), stderr: err.join("") };
    };

    const help = await runCli(["--help"]);
    expect(help.code).toBe(0);
    expect(help.stdout).toContain("mp");
    expect(help.stdout).toContain("standby");
    expect(help.stdout.toLowerCase()).not.toContain("experiment");

    for (const helpArgv of [["mp", "--help"], ["help", "all"]]) {
      const subHelp = await runCli(helpArgv);
      expect(subHelp.code).toBe(0);
      expect(subHelp.stdout).toContain("mp standby");
      expect(subHelp.stdout).toMatch(/mp standby[^\n]*--chat-mode/);
      expect(subHelp.stdout).toMatch(/mp standby[^\n]*--horizon/);
      expect(subHelp.stdout).toMatch(/mp standby[^\n]*--identity/);
      expect(subHelp.stdout).toMatch(/mp standby[^\n]*--trembling-hand/);
      expect(subHelp.stdout).toMatch(/mp standby[^\n]*--temptation/);
      expect(subHelp.stdout.toLowerCase()).not.toContain("experiment");
    }

    const ok = await runCli([
      "mp",
      "standby",
      "--scenario",
      "split_or_steal",
      "--max-matches",
      "4",
      "--wait-ms",
      "5000",
      "--chat-mode",
      "silent",
      "--horizon",
      "stochastic_p80",
      "--identity",
      "model_revealed",
      "--trembling-hand",
      "750",
      "--temptation",
      "105",
      "--json",
    ]);
    expect(ok.code).toBe(0);
    expect(requests[requests.length - 1]?.body).toMatchObject({
      scenario: "split_or_steal",
      max_matches: 4,
      wait_ms: 5000,
      chat_mode: "silent",
      horizon: "stochastic_p80",
      identity_disclosure: "model_revealed",
      trembling_hand_bps: 750,
      temptation_payoff: 105,
    });

    // CLI boundary errors fail closed with exit code 2
    for (const badArgv of [
      ["mp", "standby", "--trembling-hand", "2501"],
      ["mp", "standby", "--trembling-hand", "-1"],
      ["mp", "standby", "--temptation", "34"],
      ["mp", "standby", "--temptation", "121"],
      ["mp", "standby", "--chat-mode", "whisper"],
      ["mp", "standby", "--horizon", "infinite"],
      ["mp", "standby", "--identity", "doxxed"],
    ]) {
      const res = await runCli(badArgv);
      expect(res.code, `expected usage error for ${badArgv.join(" ")}`).toBe(2);
    }
  });
});
