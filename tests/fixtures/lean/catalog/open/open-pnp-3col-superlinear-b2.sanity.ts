/**
 * Small-case boundary & encoding sanity verification for `open-pnp-3col-superlinear-b2.lean`,
 * `open-pnp-3col-b2-4n.lean`, and `open-pnp-3col-u2-6n.lean`.
 */
import * as assert from "node:assert/strict";

function edgeCount(v: number): number {
  return v <= 1 ? 0 : Math.floor((v * (v - 1)) / 2);
}

function edgeIdx(i: number, j: number): number {
  return Math.floor((j * (j - 1)) / 2) + i;
}

function is3Colorable(v: number, bits: boolean[]): boolean {
  const total = Math.pow(3, v);
  for (let mask = 0; mask < total; mask++) {
    const colors: number[] = [];
    let tmp = mask;
    for (let u = 0; u < v; u++) {
      colors.push(tmp % 3);
      tmp = Math.floor(tmp / 3);
    }
    let ok = true;
    for (let i = 0; i < v && ok; i++) {
      for (let j = i + 1; j < v; j++) {
        if (bits[edgeIdx(i, j)] && colors[i] === colors[j]) {
          ok = false;
          break;
        }
      }
    }
    if (ok) return true;
  }
  return false;
}

// 1. Verify co-lexicographic edgeIdx is a bijection onto {0, ..., edgeCount(v) - 1} for v = 0..25
for (let v = 0; v <= 25; v++) {
  const n = edgeCount(v);
  const seen = new Set<number>();
  for (let i = 0; i < v; i++) {
    for (let j = i + 1; j < v; j++) {
      const idx = edgeIdx(i, j);
      assert.ok(
        idx >= 0 && idx < n,
        `edgeIdx(${i},${j})=${idx} out of [0,${n})`
      );
      assert.ok(!seen.has(idx), `duplicate edgeIdx(${i},${j})=${idx}`);
      seen.add(idx);
    }
  }
  assert.equal(seen.size, n, `bijection coverage failed for v=${v}`);
}

// 2. Verify canonical graphs: K3 = true, K4 = false, K4 minus 1 edge = true, C5 = true, W5 (odd wheel) = false
assert.equal(is3Colorable(3, Array(edgeCount(3)).fill(true)), true);
assert.equal(is3Colorable(4, Array(edgeCount(4)).fill(true)), false);
const k4MinusEdge = Array(edgeCount(4)).fill(true);
k4MinusEdge[0] = false;
assert.equal(is3Colorable(4, k4MinusEdge), true);

const c5 = Array(edgeCount(5)).fill(false);
for (const [a, b] of [
  [0, 1],
  [1, 2],
  [2, 3],
  [3, 4],
  [0, 4],
]) {
  c5[edgeIdx(a, b)] = true;
}
assert.equal(is3Colorable(5, c5), true);

// Wheel W5 (center vertex 5 connected to 5-cycle 0-1-2-3-4-0) requires 4 colors
const w5 = Array(edgeCount(6)).fill(false);
for (const [a, b] of [
  [0, 1],
  [1, 2],
  [2, 3],
  [3, 4],
  [0, 4],
  [0, 5],
  [1, 5],
  [2, 5],
  [3, 5],
  [4, 5],
]) {
  w5[edgeIdx(a, b)] = true;
}
assert.equal(is3Colorable(6, w5), false);

console.log(
  "[sanity PASS] open-pnp-3col-superlinear-b2: edgeIdx bijection (v=0..25) & K3/K4/C5/W5 3-colorability verified"
);
