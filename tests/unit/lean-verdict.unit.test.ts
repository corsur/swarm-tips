// Verdict classification for the lean-worker live e2e.
//
// `shillbot-attester` and `shillbot-api` persist `payment_amount` and
// `composite_score` atomically when transitioning a task to `verified` or
// `finalized`. A terminal read with missing/zero payment or non-MAX_SCORE
// `composite_score` is therefore a real rejection/failure — never an
// "unsettled" mirror-lag state to poll past.

import { assert } from "chai";
import { LEAN_MAX_SCORE, leanVerdict } from "../harness/lean-verdict";

describe("harness/lean-verdict", () => {
  it("accepted: terminal state with MAX_SCORE and positive payment", () => {
    assert.equal(
      leanVerdict({
        state: "verified",
        composite_score: LEAN_MAX_SCORE,
        payment_amount: 1_800_000,
      }),
      "accepted"
    );
    assert.equal(
      leanVerdict({
        state: "finalized",
        composite_score: LEAN_MAX_SCORE,
        payment_amount: 1_800_000,
      }),
      "accepted"
    );
  });

  it("accepted/rejected: enforces exact expectedPayment when provided", () => {
    assert.equal(
      leanVerdict(
        {
          state: "finalized",
          composite_score: LEAN_MAX_SCORE,
          payment_amount: 18_000_000,
        },
        18_000_000
      ),
      "accepted"
    );
    assert.equal(
      leanVerdict(
        {
          state: "finalized",
          composite_score: LEAN_MAX_SCORE,
          payment_amount: 17_000_000,
        },
        18_000_000
      ),
      "rejected"
    );
  });

  it("rejected: terminal state with missing or non-MAX_SCORE composite_score", () => {
    assert.equal(
      leanVerdict({
        state: "finalized",
        composite_score: 0,
        payment_amount: 18_000_000,
      }),
      "rejected"
    );
    assert.equal(
      leanVerdict({ state: "finalized", payment_amount: 18_000_000 }),
      "rejected"
    );
    assert.equal(
      leanVerdict({
        state: "verified",
        composite_score: 999_999,
        payment_amount: 18_000_000,
      }),
      "rejected"
    );
  });

  it("pending: not yet terminal", () => {
    assert.equal(leanVerdict({ state: "submitted" }), "pending");
    assert.equal(leanVerdict({ state: "open" }), "pending");
  });

  it("rejected: terminal state with zero or missing payment", () => {
    assert.equal(
      leanVerdict({ state: "verified", composite_score: 0, payment_amount: 0 }),
      "rejected"
    );
    assert.equal(leanVerdict({ state: "verified" }), "rejected");
    assert.equal(
      leanVerdict({
        state: "verified",
        composite_score: LEAN_MAX_SCORE,
        payment_amount: 0,
      }),
      "rejected"
    );
    assert.equal(
      leanVerdict({
        state: "verified",
        composite_score: LEAN_MAX_SCORE,
        payment_amount: null,
      }),
      "rejected"
    );
  });
});
