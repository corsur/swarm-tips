import { describe, expect, it, vi } from "vitest";
import { SwarmClientError } from "./errors.js";
import { HttpClient } from "./http.js";

describe("HttpClient browser-safe headers", () => {
  it("keeps bodyless GET requests simple", async () => {
    const fetch = vi.fn(async () => new Response(JSON.stringify({ ok: true })));
    const client = new HttpClient({ baseUrl: "https://example.test", fetch });

    await client.get("/public");

    expect(fetch).toHaveBeenCalledWith("https://example.test/public", {
      method: "GET",
      token: undefined,
      headers: {},
      redirect: "error",
    });
  });

  it("sets JSON content type when sending a body", async () => {
    let observedInit: RequestInit | undefined;
    const fetch = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      observedInit = init;
      return new Response(JSON.stringify({ ok: true }));
    });
    const client = new HttpClient({ baseUrl: "https://example.test", fetch });

    await client.post("/items", { value: 1 });

    expect(observedInit?.headers).toEqual({
      "Content-Type": "application/json",
    });
  });

  it("P4-L2: preserves HTTP 402 PAYMENT-REQUIRED header on SwarmClientError.paymentRequired", async () => {
    const challenge = "eyJ4NDAyVmVyc2lvbiI6Mn0=";
    const fetch = vi.fn(
      async () =>
        new Response(JSON.stringify({ error: "payment_required", message: "x402 required" }), {
          status: 402,
          headers: {
            "content-type": "application/json",
            "PAYMENT-REQUIRED": challenge,
          },
        }),
    );
    const client = new HttpClient({ baseUrl: "https://example.test", fetch });

    let caught: unknown;
    try {
      await client.post("/v1/credits/prepaid/deposit", { network: "eip155:8453" });
    } catch (err) {
      caught = err;
    }

    expect(caught).toBeInstanceOf(SwarmClientError);
    const err = caught as SwarmClientError;
    expect(err.status).toBe(402);
    expect(err.code).toBe("HTTP_ERROR");
    expect(err.paymentRequired).toBe(challenge);
  });

  it("X402-4: preserves Headers instances and [string, string][] tuple-array headers without dropping them", async () => {
    const seen: Array<Record<string, string>> = [];
    const fetch = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      seen.push({ ...((init?.headers ?? {}) as Record<string, string>) });
      return new Response(JSON.stringify({ ok: true }));
    });
    const client = new HttpClient({
      baseUrl: "https://example.test",
      fetch,
      getToken: () => "fresh-jwt",
    });

    // 1. Headers instance with custom Content-Type and PAYMENT-SIGNATURE
    const hdrInstance = new Headers({
      "X-Custom-Header": "from-headers",
      "PAYMENT-SIGNATURE": "sig-from-headers",
      "Content-Type": "text/plain",
      Authorization: "Bearer stale-jwt",
    });
    await client.requestRaw("/items", {
      method: "POST",
      headers: hdrInstance,
      body: "hello",
    });
    expect(seen[0]).toEqual({
      "x-custom-header": "from-headers",
      "payment-signature": "sig-from-headers",
      "content-type": "text/plain",
      Authorization: "Bearer fresh-jwt",
    });

    // 2. [string, string][] tuple array
    await client.requestRaw("/items", {
      method: "POST",
      headers: [
        ["X-Custom-Tuple", "from-tuple"],
        ["PAYMENT-SIGNATURE", "sig-from-tuple"],
      ],
      body: JSON.stringify({ a: 1 }),
    });
    expect(seen[1]).toEqual({
      "x-custom-tuple": "from-tuple",
      "payment-signature": "sig-from-tuple",
      "Content-Type": "application/json",
      Authorization: "Bearer fresh-jwt",
    });
  });
});
