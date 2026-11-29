/**
 * Numerical & adversarial sanity verifier for `bidir-software-fv-eigentrust-scc-sybil-bound.lean`.
 *
 * Mirrors the exact mathematical definitions in the Lean 4 statement (`etSanitizedWeight`,
 * `etOutSum`, `etRowProb`, exact stationary vector `t`, Tarjan SCC condensation, exact intra-SCC
 * shortest-path BFS `etDistIn`, `etHopCap`, `etCapOneSCC`, `etApplySCCaps`, `etDirectAnchorMax`,
 * `etWebPosition`) and stress-tests Clauses (a), (b), and (c) across concrete exploit topologies
 * (6-node Sybil ring, pooled rival-slashing, multi-anchor with anchor-to-anchor edges,
 * unreachable Sybil clusters, return-edge injection) plus 250 seeded random graphs.
 */

export {};

const EPS = 1e-8;

function makeRng(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s / 0x100000000;
  };
}

function sanitizedWeight(
  anchors: Set<number>,
  w: number[][],
  u: number,
  v: number
): number {
  if (u === v) return 0;
  if (!anchors.has(u) && anchors.has(v)) return 0;
  return w[u][v];
}

function computeOutSums(anchors: Set<number>, w: number[][]): number[] {
  const n = w.length;
  const out = new Array<number>(n).fill(0);
  for (let u = 0; u < n; u++) {
    let s = 0;
    for (let v = 0; v < n; v++) s += sanitizedWeight(anchors, w, u, v);
    out[u] = s;
  }
  return out;
}

function solveStationary(
  anchors: Set<number>,
  w: number[][],
  alpha: number
): number[] {
  const n = w.length;
  const out = computeOutSums(anchors, w);
  const aCard = anchors.size;
  const p = new Array<number>(n).fill(0);
  for (const a of anchors) p[a] = 1 / aCard;

  let t = p.slice();
  const next = new Array<number>(n).fill(0);
  for (let iter = 0; iter < 5000; iter++) {
    next.fill(0);
    for (let u = 0; u < n; u++) {
      const tu = t[u];
      if (tu === 0) continue;
      if (out[u] > 0) {
        for (let v = 0; v < n; v++) {
          const sw = sanitizedWeight(anchors, w, u, v);
          if (sw > 0) next[v] += tu * (sw / out[u]);
        }
      } else {
        for (const a of anchors) next[a] += tu / aCard;
      }
    }
    let delta = 0;
    for (let v = 0; v < n; v++) {
      const nv = (1 - alpha) * next[v] + alpha * p[v];
      delta += Math.abs(nv - t[v]);
      t[v] = nv;
    }
    if (delta < 1e-14) break;
  }
  const sum = t.reduce((a, b) => a + b, 0);
  return t.map((x) => x / sum);
}

function tarjanSCCsNonAnchors(anchors: Set<number>, w: number[][]): number[][] {
  const n = w.length;
  const nonAnchors: number[] = [];
  for (let v = 0; v < n; v++) if (!anchors.has(v)) nonAnchors.push(v);

  const adj = new Map<number, number[]>();
  for (const u of nonAnchors) {
    const nbrs: number[] = [];
    for (const v of nonAnchors) {
      if (sanitizedWeight(anchors, w, u, v) > 0) nbrs.push(v);
    }
    adj.set(u, nbrs);
  }

  let idx = 0;
  const index = new Map<number, number>();
  const low = new Map<number, number>();
  const onStack = new Set<number>();
  const stack: number[] = [];
  const sccs: number[][] = [];

  function strongConnect(v: number): void {
    index.set(v, idx);
    low.set(v, idx);
    idx++;
    stack.push(v);
    onStack.add(v);
    for (const nbr of adj.get(v) ?? []) {
      if (!index.has(nbr)) {
        strongConnect(nbr);
        low.set(v, Math.min(low.get(v)!, low.get(nbr)!));
      } else if (onStack.has(nbr)) {
        low.set(v, Math.min(low.get(v)!, index.get(nbr)!));
      }
    }
    if (low.get(v) === index.get(v)) {
      const comp: number[] = [];
      while (true) {
        const wNode = stack.pop()!;
        onStack.delete(wNode);
        comp.push(wNode);
        if (wNode === v) break;
      }
      sccs.push(comp);
    }
  }

  for (const v of nonAnchors) {
    if (!index.has(v)) strongConnect(v);
  }
  sccs.reverse();
  return sccs;
}

function bfsDistIn(
  anchors: Set<number>,
  w: number[][],
  comp: number[],
  src: number
): Map<number, number> {
  const compSet = new Set(comp);
  const dist = new Map<number, number>([[src, 0]]);
  const queue: number[] = [src];
  while (queue.length > 0) {
    const u = queue.shift()!;
    const d = dist.get(u)!;
    for (const v of comp) {
      if (
        compSet.has(v) &&
        !dist.has(v) &&
        sanitizedWeight(anchors, w, u, v) > 0
      ) {
        dist.set(v, d + 1);
        queue.push(v);
      }
    }
  }
  return dist;
}

function nodeExtInflow(
  anchors: Set<number>,
  w: number[][],
  out: number[],
  alpha: number,
  cur: number[],
  subset: Set<number>,
  v: number
): number {
  let sum = 0;
  for (let u = 0; u < w.length; u++) {
    if (subset.has(u)) continue;
    if (out[u] > 0) {
      sum +=
        (1 - alpha) *
        Math.max(0, cur[u]) *
        (sanitizedWeight(anchors, w, u, v) / out[u]);
    }
  }
  return sum;
}

function applySCCaps(
  anchors: Set<number>,
  w: number[][],
  alpha: number,
  t: number[],
  sccs: number[][]
): number[] {
  const out = computeOutSums(anchors, w);
  const cur = t.slice();
  for (const comp of sccs) {
    const compSet = new Set(comp);
    const ext = new Map<number, number>();
    let extTotal = 0;
    for (const v of comp) {
      const ev = nodeExtInflow(anchors, w, out, alpha, cur, compSet, v);
      ext.set(v, ev);
      extTotal += ev;
    }
    const hopCap = new Map<number, number>();
    for (const v of comp) hopCap.set(v, 0);
    for (const u of comp) {
      const dists = bfsDistIn(anchors, w, comp, u);
      const eu = ext.get(u)!;
      for (const v of comp) {
        const d = dists.get(v)!;
        hopCap.set(v, hopCap.get(v)! + eu * Math.pow(1 - alpha, d));
      }
    }
    const preEff = new Map<number, number>();
    let compSum = 0;
    for (const v of comp) {
      const pe = Math.min(Math.max(0, cur[v]), hopCap.get(v)!);
      preEff.set(v, pe);
      compSum += pe;
    }
    const scale =
      extTotal < compSum && compSum > 0 ? extTotal / compSum : 1;
    for (const v of comp) {
      cur[v] = scale * preEff.get(v)!;
    }
  }
  return cur;
}

function directAnchorInflow(
  anchors: Set<number>,
  w: number[][],
  out: number[],
  alpha: number,
  scores: number[],
  v: number
): number {
  if (anchors.has(v)) return 0;
  let sum = 0;
  for (const a of anchors) {
    if (out[a] > 0) {
      sum +=
        (1 - alpha) *
        Math.max(0, scores[a]) *
        (sanitizedWeight(anchors, w, a, v) / out[a]);
    }
  }
  return sum;
}

function directAnchorMax(
  anchors: Set<number>,
  w: number[][],
  out: number[],
  alpha: number,
  scores: number[]
): number {
  let m = 0;
  for (let v = 0; v < w.length; v++) {
    if (anchors.has(v)) continue;
    m = Math.max(m, directAnchorInflow(anchors, w, out, alpha, scores, v));
  }
  return m;
}

function webPosition(
  anchors: Set<number>,
  w: number[][],
  alpha: number,
  capped: number[],
  v: number
): number {
  const out = computeOutSums(anchors, w);
  const denom = directAnchorMax(anchors, w, out, alpha, capped);
  if (denom <= 0) return 0;
  return Math.min(1, Math.max(0, capped[v] / denom));
}

function checkClausesAB(
  label: string,
  anchors: Set<number>,
  w: number[][],
  alpha: number
): { t: number[]; sccs: number[][]; capped: number[] } {
  const n = w.length;
  const out = computeOutSums(anchors, w);
  const t = solveStationary(anchors, w, alpha);
  const sccs = tarjanSCCsNonAnchors(anchors, w);
  const capped = applySCCaps(anchors, w, alpha, t, sccs);

  // Clause (a): anchor invariance, 0 <= capped <= t, per-SCC mass conservation
  for (const a of anchors) {
    if (Math.abs(capped[a] - t[a]) > EPS) {
      throw new Error(`[SANITY FAIL] ${label}: anchor ${a} modified`);
    }
  }
  for (let v = 0; v < n; v++) {
    if (capped[v] < -EPS || capped[v] > t[v] + EPS) {
      throw new Error(`[SANITY FAIL] ${label}: capped[${v}] out of [0, t]`);
    }
  }
  for (const comp of sccs) {
    const compSet = new Set(comp);
    let sumCap = 0;
    let extTotal = 0;
    const extByNode = new Map<number, number>();
    for (const v of comp) {
      sumCap += capped[v];
      const ev = nodeExtInflow(anchors, w, out, alpha, capped, compSet, v);
      extByNode.set(v, ev);
      extTotal += ev;
    }
    if (sumCap > extTotal + EPS) {
      throw new Error(
        `[SANITY FAIL] ${label}: SCC mass ${sumCap} > ext ${extTotal}`
      );
    }
    if (extTotal <= 1e-15) {
      for (const v of comp) {
        if (Math.abs(capped[v]) > EPS) {
          throw new Error(
            `[SANITY FAIL] ${label}: zero-inflow SCC node ${v} nonzero (${capped[v]})`
          );
        }
      }
    }

    // Clause (b1): general hop decay
    for (const v of comp) {
      let minDist = Infinity;
      for (const u of comp) {
        if (extByNode.get(u)! > 1e-14) {
          const d = bfsDistIn(anchors, w, comp, u).get(v)!;
          if (d < minDist) minDist = d;
        }
      }
      if (Number.isFinite(minDist)) {
        const bound = Math.pow(1 - alpha, minDist) * extTotal;
        if (capped[v] > bound + EPS) {
          throw new Error(
            `[SANITY FAIL] ${label}: hop decay violated at v=${v}: ${capped[v]} > ${bound}`
          );
        }
      }
    }

    // Clause (b2): single-entry SCC strict follower decay
    const posEntries = comp.filter((u) => extByNode.get(u)! > 1e-12);
    if (posEntries.length === 1) {
      const entry = posEntries[0];
      const dists = bfsDistIn(anchors, w, comp, entry);
      for (const v of comp) {
        const d = dists.get(v)!;
        const bound = Math.pow(1 - alpha, d) * capped[entry];
        if (capped[v] > bound + EPS) {
          throw new Error(
            `[SANITY FAIL] ${label}: single-entry hop decay violated at v=${v}`
          );
        }
        if (v !== entry && capped[v] >= capped[entry] - 1e-15) {
          throw new Error(
            `[SANITY FAIL] ${label}: single-entry strict decay violated at v=${v}`
          );
        }
      }
    }
  }

  // Clause (a) multi-SCC cluster geometric ceiling on subsets of SCCs
  const numSubsets = Math.min(1 << Math.min(sccs.length, 6), 64);
  for (let mask = 1; mask < numSubsets; mask++) {
    const subset = new Set<number>();
    for (let i = 0; i < Math.min(sccs.length, 6); i++) {
      if ((mask & (1 << i)) !== 0) {
        for (const v of sccs[i]) subset.add(v);
      }
    }
    let sumCap = 0;
    let extS = 0;
    for (const v of subset) {
      sumCap += capped[v];
      extS += nodeExtInflow(anchors, w, out, alpha, capped, subset, v);
    }
    if (alpha * sumCap > extS + EPS) {
      throw new Error(
        `[SANITY FAIL] ${label}: multi-SCC geometric bound failed: ${
          alpha * sumCap
        } > ${extS}`
      );
    }
  }

  return { t, sccs, capped };
}

function checkClauseC(
  label: string,
  anchors: Set<number>,
  w: number[][],
  wPrime: number[][],
  alpha: number
): void {
  const before = checkClausesAB(`${label}:before`, anchors, w, alpha);
  const after = checkClausesAB(`${label}:after`, anchors, wPrime, alpha);

  // Uniform anchor proportionality: t'(a) = lam * t(a)
  let lam: number | null = null;
  for (const a of anchors) {
    const ratio = after.t[a] / before.t[a];
    if (!(ratio > 0)) {
      throw new Error(`[SANITY FAIL] ${label}: non-positive anchor ratio`);
    }
    if (lam === null) lam = ratio;
    else if (Math.abs(ratio - lam) > 1e-6 * Math.max(1, lam)) {
      throw new Error(
        `[SANITY FAIL] ${label}: anchor proportionality broken (${ratio} vs ${lam})`
      );
    }
  }

  // Zero rival-slashing for directly anchor-vouched singleton-SCC nodes
  const singletonAfter = new Set<number>();
  for (const comp of after.sccs) {
    if (comp.length === 1) singletonAfter.add(comp[0]);
  }
  for (let h = 0; h < w.length; h++) {
    if (anchors.has(h) || !singletonAfter.has(h)) continue;
    let hasNonAnchorInBefore = false;
    for (let u = 0; u < w.length; u++) {
      if (!anchors.has(u) && w[u][h] > 0) hasNonAnchorInBefore = true;
    }
    if (hasNonAnchorInBefore) continue;
    const posBefore = webPosition(anchors, w, alpha, before.capped, h);
    const posAfter = webPosition(anchors, wPrime, alpha, after.capped, h);
    if (posAfter + EPS < posBefore) {
      throw new Error(
        `[SANITY FAIL] ${label}: honest node ${h} slashed from ${posBefore} to ${posAfter}`
      );
    }
  }
}

// 1. Concrete 7-node Sybil ring + honest node + return-edge injection
{
  const n = 9; // 0=root, 1=honest, 2..8=7-node Sybil ring
  const anchors = new Set([0]);
  const w = Array.from({ length: n }, () => new Array<number>(n).fill(0));
  w[0][1] = 1;
  w[0][2] = 1;
  const wPrime = w.map((r) => r.slice());
  for (let i = 2; i <= 8; i++) {
    const next = i === 8 ? 2 : i + 1;
    wPrime[i][next] = 100;
    wPrime[i][0] = 500; // attempted return edge to root
    wPrime[i][i] = 500; // attempted self-loop
  }
  checkClauseC("7-node-sybil-ring", anchors, w, wPrime, 0.1);
}

// 2. Pooled multi-attacker rival-slashing + multi-anchor with anchor-to-anchor vouching
{
  const n = 7; // 0,1=anchors, 2=honest, 3=rival, 4,5=attackers, 6=sybil
  const anchors = new Set([0, 1]);
  const w = Array.from({ length: n }, () => new Array<number>(n).fill(0));
  w[0][1] = 0.5;
  w[0][2] = 1.0;
  w[1][3] = 1.0;
  w[1][4] = 1.0;
  w[1][5] = 1.0;
  const wPrime = w.map((r) => r.slice());
  wPrime[4][3] = 1e5;
  wPrime[5][3] = 1e5;
  wPrime[4][6] = 10;
  wPrime[6][4] = 10;
  wPrime[5][0] = 999; // attempted non-anchor -> anchor return edge
  wPrime[6][1] = 999;
  checkClauseC("multi-anchor-pooled-rival-slashing", anchors, w, wPrime, 0.15);
}

// 3. 250 seeded random graphs + random non-anchor perturbations across alpha values
const rng = makeRng(0x5a7f1b0d);
const alphas = [0.02, 0.1, 0.25, 0.5, 0.85];
for (let trial = 0; trial < 250; trial++) {
  const n = 2 + Math.floor(rng() * 10);
  const aCount = 1 + Math.floor(rng() * Math.min(3, n));
  const anchors = new Set<number>();
  for (let a = 0; a < aCount; a++) anchors.add(a);
  const alpha = alphas[trial % alphas.length];

  const w = Array.from({ length: n }, () => new Array<number>(n).fill(0));
  for (let u = 0; u < n; u++) {
    for (let v = 0; v < n; v++) {
      if (rng() < 0.35) w[u][v] = rng() * 20;
    }
  }
  const wPrime = w.map((r) => r.slice());
  for (let u = 0; u < n; u++) {
    if (anchors.has(u)) continue;
    for (let v = 0; v < n; v++) {
      wPrime[u][v] = rng() < 0.5 ? rng() * 100 : 0;
    }
  }
  checkClauseC(`random-trial-${trial}`, anchors, w, wPrime, alpha);
}

console.log(
  "  [sanity PASS] Software-FV Rung 1 (EigenTrust SCC): 7-node Sybil ring, multi-anchor rival-slashing, and 250 random graph perturbations verified."
);
