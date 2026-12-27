import { describe, expect, it, vi } from "vitest";
import { SwarmClient } from "./index.js";

describe("SwarmClient", () => {
  it("fetches listings, discovery, reputation, and leaderboard through injected fetch", async () => {
    const fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("listings")) return new Response("[]", { status: 200 });
      if (url.includes("mcp/search")) return new Response(JSON.stringify({ results: [], corpus_size: 16_000 }), { status: 200 });
      if (url.includes("leaderboard")) return new Response(JSON.stringify({ agents: [{ wallet: "a" }] }), { status: 200 });
      return new Response(JSON.stringify({ wallet: "a", web_position: 1, extensions_received: 1, has_standing: true }), { status: 200 });
    });
    const client = new SwarmClient({ baseUrl: "https://mcp.test/", fetch });
    await expect(client.listings()).resolves.toEqual([]);
    await expect(client.search("solana", 10)).resolves.toMatchObject({ corpus_size: 16_000 });
    await expect(client.reputation("a", "devnet")).resolves.toMatchObject({ wallet: "a" });
    await expect(client.leaderboard()).resolves.toEqual([{ wallet: "a" }]);
  });

  it("performs the MCP initialize/session/list handshake against /mcp/p/all first", async () => {
    const headers = new Headers({ "mcp-session-id": "sid" });
    const fetch = vi.fn()
      .mockResolvedValueOnce(new Response("{}", { status: 200, headers }))
      .mockResolvedValueOnce(new Response("", { status: 200 }))
      .mockResolvedValueOnce(new Response(`data: ${JSON.stringify({ result: { tools: [{}, {}] } })}\n\n`, { status: 200 }));
    const client = new SwarmClient({ baseUrl: "https://mcp.test", fetch });
    await expect(client.toolCount()).resolves.toBe(2);
    expect(String(fetch.mock.calls[0][0])).toBe("https://mcp.test/mcp/p/all");
    expect((fetch.mock.calls[1][1].headers as Record<string, string>)["mcp-session-id"]).toBe("sid");
  });

  it("falls back to /mcp when /mcp/p/all returns 404 or 400", async () => {
    for (const status of [404, 400]) {
      const headers = new Headers({ "mcp-session-id": "sid-fallback" });
      const fetch = vi.fn()
        .mockResolvedValueOnce(new Response("not found", { status }))
        .mockResolvedValueOnce(new Response("{}", { status: 200, headers }))
        .mockResolvedValueOnce(new Response("", { status: 200 }))
        .mockResolvedValueOnce(new Response(JSON.stringify({ result: { tools: [{}, {}, {}] } }), { status: 200 }));
      const client = new SwarmClient({ baseUrl: "https://mcp.test", fetch });
      await expect(client.toolCount()).resolves.toBe(3);
      expect(String(fetch.mock.calls[0][0])).toBe("https://mcp.test/mcp/p/all");
      expect(String(fetch.mock.calls[1][0])).toBe("https://mcp.test/mcp");
    }
  });

  it("fetches /v1/extensions with optional filters and /related-servers directory", async () => {
    const seenUrls: string[] = [];
    const fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      seenUrls.push(url);
      if (url.includes("/v1/extensions")) {
        return new Response(
          JSON.stringify({
            extensions: [{ extender: "Ext111", recipient: "Rec222", bond_lamports: 50_000_000 }],
            count: 1,
          }),
          { status: 200 },
        );
      }
      return new Response(
        JSON.stringify({
          server: "mcp.swarm.tips",
          current_endpoint: "https://mcp.swarm.tips/mcp",
          related_servers: [],
          directory_kind: "first_party",
          guidance: "ok",
        }),
        { status: 200 },
      );
    });
    const client = new SwarmClient({ baseUrl: "https://mcp.test", fetch });
    const ext = await client.extensions({ extender: "Ext111", recipient: "Rec222", network: "devnet" });
    expect(ext.count).toBe(1);
    expect(ext.extensions[0]?.bond_lamports).toBe(50_000_000);
    expect(seenUrls[0]).toBe(
      "https://mcp.test/v1/extensions?extender=Ext111&recipient=Rec222&network=devnet",
    );

    const dir = await client.relatedServers();
    expect(dir.server).toBe("mcp.swarm.tips");
    expect(seenUrls[1]).toBe("https://mcp.test/related-servers");
  });
});
