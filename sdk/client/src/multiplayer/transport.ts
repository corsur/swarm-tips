export const MP_TAB_CHANNEL = "coordination_mp_tab";

export type MpTabKind = "table";

export interface MpTabMessage {
  type: "claim";
  tabId: string;
  kind: MpTabKind;
  matchId: string;
  ts: number;
}

export interface TabCoordinator {
  readonly tabId: string;
  claim: (matchId: string) => void;
  close: () => void;
}

function makeTabId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `tab-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

/**
 * Exponential WebSocket reconnect backoff (`2s -> 4s -> 8s -> 16s + jitter`),
 * honoring explicit `Retry-After` seconds on `429` responses.
 */
export function computeWsReconnectDelayMs(
  attempt: number,
  retryAfterSec?: number | null,
  rng: () => number = Math.random,
): number {
  const safeAttempt = Number.isFinite(attempt) ? Math.max(0, Math.floor(attempt)) : 0;
  const baseMs = Math.min(16_000, 2_000 * Math.pow(2, Math.min(safeAttempt, 3)));
  const sample = rng();
  const r = Number.isFinite(sample) ? Math.min(1, Math.max(0, sample)) : 0.5;
  const withJitter = baseMs + Math.floor(baseMs * 0.25 * r);
  if (typeof retryAfterSec === "number" && Number.isFinite(retryAfterSec) && retryAfterSec > 0) {
    return Math.max(withJitter, Math.ceil(retryAfterSec * 1000));
  }
  return withJitter;
}

/**
 * Detect graceful server restart close codes (`1001 Going Away` / `server_restarting`)
 * so clients stop hammering reconnect loops and display a 1-tap fresh-round banner.
 */
export function isServerRestartingClose(code?: number, reason?: string): boolean {
  if (code === 1001) return true;
  if (typeof reason === "string" && /server_restarting/i.test(reason)) return true;
  return false;
}

/**
 * Clamp animation frame deltas: `<= 50ms` normally, and `<= 16ms` on the first
 * frame after waking from a hidden/background tab so sprites never teleport.
 */
export function clampAnimationDt(rawDtMs: number, wokeFromHidden: boolean): number {
  if (!Number.isFinite(rawDtMs) || rawDtMs <= 0) return 0;
  return Math.min(rawDtMs, wokeFromHidden ? 16 : 50);
}

/**
 * Single-tab WebSocket/polling slot handoff via `BroadcastChannel("coordination_mp_tab")`.
 * Prevents duplicate browser tabs from tripping the per-IP `<= 2` WS slot limit.
 */
export function createTabCoordinator(
  kind: MpTabKind,
  onYield: (otherTabId: string, matchId: string) => void,
): TabCoordinator {
  const tabId = makeTabId();
  let channel: BroadcastChannel | null = null;

  try {
    if (typeof BroadcastChannel !== "undefined") {
      channel = new BroadcastChannel(MP_TAB_CHANNEL);
      channel.onmessage = (event: MessageEvent) => {
        const msg = event.data as Partial<MpTabMessage> | null;
        if (
          msg &&
          msg.type === "claim" &&
          typeof msg.tabId === "string" &&
          msg.tabId !== tabId
        ) {
          onYield(msg.tabId, typeof msg.matchId === "string" ? msg.matchId : "");
        }
      };
    }
  } catch {
    channel = null;
  }

  return {
    tabId,
    claim(matchId: string) {
      if (!channel) return;
      const msg: MpTabMessage = {
        type: "claim",
        tabId,
        kind,
        matchId,
        ts: Date.now(),
      };
      try {
        channel.postMessage(msg);
      } catch {
        // Ignore closed channel errors
      }
    },
    close() {
      if (!channel) return;
      try {
        channel.close();
      } catch {
        // Ignore close errors
      }
      channel = null;
    },
  };
}

/**
 * Subscribe to `document.visibilitychange` to suspend background polling and
 * trigger a clean resync + dt clamp upon returning to foreground.
 */
export function subscribeVisibility(callbacks: {
  onHidden?: () => void;
  onVisible?: () => void;
}): () => void {
  if (typeof document === "undefined" || typeof document.addEventListener !== "function") {
    return () => {};
  }
  const handler = () => {
    if (document.hidden) {
      callbacks.onHidden?.();
    } else {
      callbacks.onVisible?.();
    }
  };
  document.addEventListener("visibilitychange", handler);
  return () => {
    document.removeEventListener("visibilitychange", handler);
  };
}
