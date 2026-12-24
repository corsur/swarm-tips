// Verdict classification for the lean-worker live e2e.
//
// `shillbot-attester` and `shillbot-api` persist `payment_amount` and
// `composite_score` atomically into `tasks/{id}` when transitioning to
// `verified`. A terminal read with missing/zero payment or non-MAX_SCORE
// composite_score is therefore a real failure/rejection, never a "lagging
// mirror" to keep polling past.

export const LEAN_MAX_SCORE = 1_000_000;

export interface LeanTaskRead {
  state?: string;
  composite_score?: number | null;
  payment_amount?: number | null;
}

export type LeanVerdict = "pending" | "rejected" | "accepted";

const TERMINAL = new Set(["verified", "finalized"]);

export function leanVerdict(
  task: LeanTaskRead,
  expectedPayment?: number
): LeanVerdict {
  if (!TERMINAL.has(String(task.state ?? ""))) return "pending";
  if (task.payment_amount === null || task.payment_amount === undefined) {
    return "rejected";
  }
  const payment = Number(task.payment_amount);
  const score = Number(task.composite_score ?? 0);
  if (score !== LEAN_MAX_SCORE) return "rejected";
  if (expectedPayment !== undefined) {
    return payment === expectedPayment ? "accepted" : "rejected";
  }
  return payment > 0 ? "accepted" : "rejected";
}
