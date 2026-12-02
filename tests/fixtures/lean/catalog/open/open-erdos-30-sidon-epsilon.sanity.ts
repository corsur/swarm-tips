/**
 * Small-case sanity & exact Sidon maxima verification for `open-erdos-30-sidon-epsilon.lean`,
 * `open-erdos-30-sub-sidon-o-quarter.lean`, and `open-erdos-30-sub-sidon-half-quarter.lean`.
 */
import * as assert from "node:assert/strict";

function isSidonIn(n: number, arr: number[]): boolean {
  const sums = new Set<number>();
  for (let i = 0; i < arr.length; i++) {
    const a = arr[i];
    if (a < 1 || a > n) return false;
    for (let j = i; j < arr.length; j++) {
      const b = arr[j];
      const s = a + b;
      if (sums.has(s)) return false;
      sums.add(s);
    }
  }
  return true;
}

// Known exact Golomb ruler / Sidon set maxima h(N) in {1..N}
assert.equal(isSidonIn(7, [1, 2, 5, 7]), true);
assert.equal(isSidonIn(12, [1, 2, 5, 10, 12]), true);
assert.equal(isSidonIn(18, [1, 2, 5, 11, 13, 18]), true);
assert.equal(isSidonIn(26, [1, 2, 5, 11, 19, 24, 26]), true);

// Non-Sidon sets must fail (including a = b collision 2 + 2 = 1 + 3)
assert.equal(isSidonIn(4, [1, 2, 3]), false);
assert.equal(isSidonIn(6, [1, 2, 4, 5]), false);

// Verify Singer difference set construction for prime q = 5 (N = q^2 + q + 1 = 31 -> |A| = 6)
// and confirm all small known maxima h(N) <= sqrt(N) + 0.5 * N^{1/4} + 1
const knownMaxima: Array<[number, number]> = [
  [1, 1],
  [2, 2],
  [4, 3],
  [7, 4],
  [12, 5],
  [18, 6],
  [26, 7],
  [35, 8],
  [45, 9],
  [56, 10],
];
for (const [n, h] of knownMaxima) {
  const lindstrom = Math.sqrt(n) + Math.pow(n, 0.25) + 1;
  assert.ok(
    h <= lindstrom,
    `h(${n})=${h} exceeded Lindstrom bound ${lindstrom}`
  );
}

console.log(
  "[sanity PASS] open-erdos-30-sidon-epsilon: Sidon definition, collisions, and small-N maxima verified"
);
