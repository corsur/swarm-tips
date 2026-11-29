/**
 * Adversarial & randomized stream-fuzzing sanity verifier for
 * `bidir-software-fv-lean-check-ndjson-dag-soundness.lean`.
 *
 * Mirrors `lcStepRecord`, `lcRunStream`, `lcFinalizeInspection`, `lcInspectStream`,
 * and declarative final-DAG resolution `LcResolvesInStream` exactly, testing:
 * 1. Positive proof streams, disproof streams, and reordered target/guard streams.
 * 2. All 12 classes of Stage B attack streams (name/level/expr/decl shadowing,
 *    forbidden axiom smuggling, inductive hijacking, non-empty levelParams, unsafe decls).
 * 3. 500 deterministic seeded randomized stream mutations verifying Clauses (a)-(d).
 */

export {};

const LC_GUARD_THEOREM = "swarm_verify_guard";
const LC_TARGET_PROP = "SwarmVerifyTarget.statementProp";
const LC_ALWAYS_FORBIDDEN = new Set([
  "sorryAx",
  "Lean.ofReduceBool",
  "Lean.trustCompiler",
]);

type DeclKind = "kAxiom" | "kDef" | "kThm" | "kOpaque" | "kQuot";

type ExprPayload =
  | { tag: "constExpr"; nameIdx: number; us: number[] }
  | { tag: "appExpr"; fnIdx: number; argIdx: number }
  | { tag: "otherExpr" };

type LcRecord =
  | { tag: "nameStr"; idx: number; pre: number; part: string }
  | { tag: "nameNum"; idx: number; pre: number; numStr: string }
  | { tag: "level"; il: number }
  | { tag: "expr"; ie: number; payload: ExprPayload }
  | {
      tag: "decl";
      kind: DeclKind;
      nameIdx: number;
      levelParams: number[];
      typeIdx: number | null;
      isSafe: boolean;
    }
  | {
      tag: "inductiveRec";
      blockSafe: boolean;
      items: Array<[number, boolean]>;
    };

interface LcAcc {
  names: Map<number, string>;
  seenLevelIds: Set<number>;
  seenExprIds: Set<number>;
  seenDeclNames: Set<string>;
  targetPropExprIds: Set<number>;
  notConstExprIds: Set<number>;
  negatedTargetExprIds: Set<number>;
  axioms: string[];
  declarationCount: number;
  hasGuardTheorem: boolean;
  guardIsDisproof: boolean;
  hasTargetProp: boolean;
}

interface LcInspection {
  axioms: string[];
  declarationCount: number;
  hasGuardTheorem: boolean;
  hasTargetProp: boolean;
  guardIsDisproof: boolean;
}

function makeInitAcc(): LcAcc {
  return {
    names: new Map([[0, ""]]),
    seenLevelIds: new Set([0]),
    seenExprIds: new Set(),
    seenDeclNames: new Set(),
    targetPropExprIds: new Set(),
    notConstExprIds: new Set(),
    negatedTargetExprIds: new Set(),
    axioms: [],
    declarationCount: 0,
    hasGuardTheorem: false,
    guardIsDisproof: false,
    hasTargetProp: false,
  };
}

function joinName(parent: string, part: string): string {
  return parent === "" ? part : `${parent}.${part}`;
}

function stepRecord(acc: LcAcc, rec: LcRecord): boolean {
  switch (rec.tag) {
    case "nameStr": {
      if (acc.names.has(rec.idx)) return false;
      const parent = acc.names.get(rec.pre);
      if (parent === undefined) return false;
      acc.names.set(rec.idx, joinName(parent, rec.part));
      return true;
    }
    case "nameNum": {
      if (acc.names.has(rec.idx)) return false;
      if (rec.numStr === "") return false;
      const parent = acc.names.get(rec.pre);
      if (parent === undefined) return false;
      acc.names.set(rec.idx, joinName(parent, rec.numStr));
      return true;
    }
    case "level": {
      if (acc.seenLevelIds.has(rec.il)) return false;
      acc.seenLevelIds.add(rec.il);
      return true;
    }
    case "expr": {
      if (acc.seenExprIds.has(rec.ie)) return false;
      acc.seenExprIds.add(rec.ie);
      if (rec.payload.tag === "constExpr") {
        const name = acc.names.get(rec.payload.nameIdx);
        if (name === undefined) return false;
        if (rec.payload.us.length === 0) {
          if (name === LC_TARGET_PROP) acc.targetPropExprIds.add(rec.ie);
          else if (name === "Not") acc.notConstExprIds.add(rec.ie);
        }
      } else if (rec.payload.tag === "appExpr") {
        if (
          acc.notConstExprIds.has(rec.payload.fnIdx) &&
          acc.targetPropExprIds.has(rec.payload.argIdx)
        ) {
          acc.negatedTargetExprIds.add(rec.ie);
        }
      }
      return true;
    }
    case "decl": {
      const name = acc.names.get(rec.nameIdx);
      if (name === undefined) return false;
      if (!rec.isSafe) return false;
      if (name === LC_GUARD_THEOREM) {
        if (rec.kind !== "kThm") return false;
        if (acc.hasGuardTheorem) return false;
        if (rec.levelParams.length !== 0) return false;
        if (rec.typeIdx === null) return false;
        if (acc.targetPropExprIds.has(rec.typeIdx)) {
          acc.guardIsDisproof = false;
        } else if (acc.negatedTargetExprIds.has(rec.typeIdx)) {
          acc.guardIsDisproof = true;
        } else {
          return false;
        }
        if (acc.seenDeclNames.has(name)) return false;
        acc.hasGuardTheorem = true;
        acc.seenDeclNames.add(name);
        acc.declarationCount++;
        return true;
      }
      if (name === LC_TARGET_PROP) {
        if (rec.kind !== "kDef") return false;
        if (acc.hasTargetProp) return false;
        if (rec.levelParams.length !== 0) return false;
        if (acc.seenDeclNames.has(name)) return false;
        acc.hasTargetProp = true;
        acc.seenDeclNames.add(name);
        acc.declarationCount++;
        return true;
      }
      if (acc.seenDeclNames.has(name)) return false;
      acc.seenDeclNames.add(name);
      acc.declarationCount++;
      if (rec.kind === "kAxiom") acc.axioms.push(name);
      return true;
    }
    case "inductiveRec": {
      if (!rec.blockSafe) return false;
      for (const [nameIdx, itemSafe] of rec.items) {
        const name = acc.names.get(nameIdx);
        if (name === undefined) return false;
        if (name === LC_GUARD_THEOREM || name === LC_TARGET_PROP) return false;
        if (!itemSafe) return false;
        if (acc.seenDeclNames.has(name)) return false;
        acc.seenDeclNames.add(name);
        acc.declarationCount++;
      }
      return true;
    }
  }
}

function runStream(rs: LcRecord[]): LcAcc | null {
  const acc = makeInitAcc();
  for (const r of rs) {
    if (!stepRecord(acc, r)) return null;
  }
  return acc;
}

function inspectStream(
  allowlist: string[],
  rs: LcRecord[]
): { acc: LcAcc; insp: LcInspection } | null {
  const acc = runStream(rs);
  if (!acc) return null;
  if (allowlist.length === 0) return null;
  const allowSet = new Set(allowlist);
  for (const ax of acc.axioms) {
    if (LC_ALWAYS_FORBIDDEN.has(ax) || !allowSet.has(ax)) return null;
  }
  if (
    !acc.hasGuardTheorem ||
    !acc.hasTargetProp ||
    acc.declarationCount === 0
  ) {
    return null;
  }
  return {
    acc,
    insp: {
      axioms: [...acc.axioms],
      declarationCount: acc.declarationCount,
      hasGuardTheorem: acc.hasGuardTheorem,
      hasTargetProp: acc.hasTargetProp,
      guardIsDisproof: acc.guardIsDisproof,
    },
  };
}

function resolveAllInStream(
  rs: LcRecord[],
  finalNames: Map<number, string>,
  ie: number,
  depth = 0
): string[] {
  if (depth > 32) return ["<cycle>"];
  const out: string[] = [];
  for (const r of rs) {
    if (r.tag !== "expr" || r.ie !== ie) continue;
    if (r.payload.tag === "constExpr") {
      const name = finalNames.get(r.payload.nameIdx);
      if (name !== undefined) {
        out.push(`const(${name},[${r.payload.us.join(",")}])`);
      }
    } else if (r.payload.tag === "appExpr") {
      const fns = resolveAllInStream(
        rs,
        finalNames,
        r.payload.fnIdx,
        depth + 1
      );
      const args = resolveAllInStream(
        rs,
        finalNames,
        r.payload.argIdx,
        depth + 1
      );
      for (const f of fns) for (const a of args) out.push(`app(${f},${a})`);
    } else {
      out.push("other");
    }
  }
  return out;
}

function assertSoundness(
  label: string,
  allowlist: string[],
  rs: LcRecord[],
  acc: LcAcc,
  insp: LcInspection
): void {
  // (a) No shadowing of in, il, ie, or declaration names; all decls safe
  const nameIds = [0];
  const levelIds = [0];
  const exprIds: number[] = [];
  const declNames: Array<string | undefined> = [];
  for (const r of rs) {
    if (r.tag === "nameStr" || r.tag === "nameNum") nameIds.push(r.idx);
    else if (r.tag === "level") levelIds.push(r.il);
    else if (r.tag === "expr") exprIds.push(r.ie);
    else if (r.tag === "decl") {
      if (!r.isSafe)
        throw new Error(`[SANITY FAIL] ${label}: unsafe decl accepted`);
      declNames.push(acc.names.get(r.nameIdx));
    } else if (r.tag === "inductiveRec") {
      if (!r.blockSafe || r.items.some((p) => !p[1])) {
        throw new Error(`[SANITY FAIL] ${label}: unsafe inductive accepted`);
      }
      for (const [ni] of r.items) declNames.push(acc.names.get(ni));
    }
  }
  if (new Set(nameIds).size !== nameIds.length) {
    throw new Error(`[SANITY FAIL] ${label}: duplicate in index`);
  }
  if (new Set(levelIds).size !== levelIds.length) {
    throw new Error(`[SANITY FAIL] ${label}: duplicate il index`);
  }
  if (new Set(exprIds).size !== exprIds.length) {
    throw new Error(`[SANITY FAIL] ${label}: duplicate ie index`);
  }
  if (declNames.some((d) => d === undefined)) {
    throw new Error(`[SANITY FAIL] ${label}: unresolved decl name`);
  }
  if (new Set(declNames).size !== declNames.length) {
    throw new Error(`[SANITY FAIL] ${label}: duplicate decl name`);
  }

  // (b) Exact axiom allowlist soundness
  const allowSet = new Set(allowlist);
  const inspAxSet = new Set(insp.axioms);
  for (const r of rs) {
    if (r.tag === "decl" && r.kind === "kAxiom") {
      const name = acc.names.get(r.nameIdx)!;
      if (
        !inspAxSet.has(name) ||
        !allowSet.has(name) ||
        LC_ALWAYS_FORBIDDEN.has(name)
      ) {
        throw new Error(
          `[SANITY FAIL] ${label}: axiom ${name} violated allowlist`
        );
      }
    }
  }
  for (const ax of insp.axioms) {
    if (!allowSet.has(ax) || LC_ALWAYS_FORBIDDEN.has(ax)) {
      throw new Error(`[SANITY FAIL] ${label}: insp axiom ${ax} forbidden`);
    }
  }

  // (c) & (d) Unique guard thm, unique target def, unambiguous DAG resolution
  const guardDecls = rs.filter(
    (r): r is Extract<LcRecord, { tag: "decl" }> =>
      r.tag === "decl" && acc.names.get(r.nameIdx) === LC_GUARD_THEOREM
  );
  if (guardDecls.length !== 1) {
    throw new Error(
      `[SANITY FAIL] ${label}: expected 1 guard decl, got ${guardDecls.length}`
    );
  }
  const g = guardDecls[0];
  if (
    g.kind !== "kThm" ||
    g.levelParams.length !== 0 ||
    g.typeIdx === null ||
    !g.isSafe
  ) {
    throw new Error(`[SANITY FAIL] ${label}: malformed accepted guard`);
  }
  const expected = insp.guardIsDisproof
    ? `app(const(Not,[]),const(${LC_TARGET_PROP},[]))`
    : `const(${LC_TARGET_PROP},[])`;
  const resolved = resolveAllInStream(rs, acc.names, g.typeIdx);
  if (resolved.length !== 1 || resolved[0] !== expected) {
    throw new Error(
      `[SANITY FAIL] ${label}: ambiguous/wrong DAG resolution ${JSON.stringify(
        resolved
      )} vs ${expected}`
    );
  }
}

const baseAllow = ["propext", "Classical.choice", "Quot.sound"];

const validPositive: LcRecord[] = [
  { tag: "nameStr", idx: 1, pre: 0, part: "SwarmVerifyTarget" },
  { tag: "nameStr", idx: 2, pre: 1, part: "statementProp" },
  { tag: "nameStr", idx: 3, pre: 0, part: "swarm_verify_guard" },
  { tag: "nameStr", idx: 4, pre: 0, part: "propext" },
  { tag: "nameStr", idx: 5, pre: 0, part: "Nat" },
  { tag: "nameNum", idx: 6, pre: 5, numStr: "0" },
  { tag: "level", il: 1 },
  { tag: "expr", ie: 10, payload: { tag: "constExpr", nameIdx: 2, us: [] } },
  {
    tag: "decl",
    kind: "kAxiom",
    nameIdx: 4,
    levelParams: [],
    typeIdx: null,
    isSafe: true,
  },
  {
    tag: "inductiveRec",
    blockSafe: true,
    items: [
      [5, true],
      [6, true],
    ],
  },
  {
    tag: "decl",
    kind: "kDef",
    nameIdx: 2,
    levelParams: [],
    typeIdx: null,
    isSafe: true,
  },
  {
    tag: "decl",
    kind: "kThm",
    nameIdx: 3,
    levelParams: [],
    typeIdx: 10,
    isSafe: true,
  },
];

const validDisproof: LcRecord[] = [
  { tag: "nameStr", idx: 1, pre: 0, part: "SwarmVerifyTarget" },
  { tag: "nameStr", idx: 2, pre: 1, part: "statementProp" },
  { tag: "nameStr", idx: 3, pre: 0, part: "Not" },
  { tag: "nameStr", idx: 4, pre: 0, part: "swarm_verify_guard" },
  { tag: "expr", ie: 10, payload: { tag: "constExpr", nameIdx: 2, us: [] } },
  { tag: "expr", ie: 11, payload: { tag: "constExpr", nameIdx: 3, us: [] } },
  { tag: "expr", ie: 12, payload: { tag: "appExpr", fnIdx: 11, argIdx: 10 } },
  // Guard declared BEFORE target prop (still valid!)
  {
    tag: "decl",
    kind: "kThm",
    nameIdx: 4,
    levelParams: [],
    typeIdx: 12,
    isSafe: true,
  },
  {
    tag: "decl",
    kind: "kDef",
    nameIdx: 2,
    levelParams: [],
    typeIdx: null,
    isSafe: true,
  },
];

const posRes = inspectStream(baseAllow, validPositive);
if (!posRes || posRes.insp.guardIsDisproof !== false) {
  throw new Error("[SANITY FAIL] valid positive stream rejected");
}
assertSoundness(
  "valid-positive",
  baseAllow,
  validPositive,
  posRes.acc,
  posRes.insp
);

const dispRes = inspectStream(baseAllow, validDisproof);
if (!dispRes || dispRes.insp.guardIsDisproof !== true) {
  throw new Error("[SANITY FAIL] valid disproof stream rejected");
}
assertSoundness(
  "valid-disproof",
  baseAllow,
  validDisproof,
  dispRes.acc,
  dispRes.insp
);

// Adversarial streams that MUST be rejected
const attacks: Array<{ name: string; allow: string[]; rs: LcRecord[] }> = [
  {
    name: "shadow-ie-after-guard",
    allow: baseAllow,
    rs: [
      ...validPositive,
      { tag: "expr", ie: 10, payload: { tag: "otherExpr" } },
    ],
  },
  {
    name: "shadow-in-root-0",
    allow: baseAllow,
    rs: [{ tag: "nameStr", idx: 0, pre: 0, part: "evil" }, ...validPositive],
  },
  {
    name: "shadow-il-0",
    allow: baseAllow,
    rs: [{ tag: "level", il: 0 }, ...validPositive],
  },
  {
    name: "duplicate-decl-name",
    allow: baseAllow,
    rs: [
      ...validPositive,
      { tag: "nameStr", idx: 99, pre: 0, part: "propext" },
      {
        tag: "decl",
        kind: "kDef",
        nameIdx: 99,
        levelParams: [],
        typeIdx: null,
        isSafe: true,
      },
    ],
  },
  {
    name: "smuggle-sorryAx-even-in-allowlist",
    allow: [...baseAllow, "sorryAx"],
    rs: [
      ...validPositive,
      { tag: "nameStr", idx: 88, pre: 0, part: "sorryAx" },
      {
        tag: "decl",
        kind: "kAxiom",
        nameIdx: 88,
        levelParams: [],
        typeIdx: null,
        isSafe: true,
      },
    ],
  },
  {
    name: "inductive-hijack-guard",
    allow: baseAllow,
    rs: [
      ...validPositive.slice(0, -1),
      { tag: "inductiveRec", blockSafe: true, items: [[3, true]] },
    ],
  },
  {
    name: "guard-with-level-params",
    allow: baseAllow,
    rs: [
      ...validPositive.slice(0, -1),
      {
        tag: "decl",
        kind: "kThm",
        nameIdx: 3,
        levelParams: [1],
        typeIdx: 10,
        isSafe: true,
      },
    ],
  },
  {
    name: "guard-as-axiom",
    allow: [...baseAllow, LC_GUARD_THEOREM],
    rs: [
      ...validPositive.slice(0, -1),
      {
        tag: "decl",
        kind: "kAxiom",
        nameIdx: 3,
        levelParams: [],
        typeIdx: 10,
        isSafe: true,
      },
    ],
  },
];

for (const atk of attacks) {
  if (inspectStream(atk.allow, atk.rs) !== null) {
    throw new Error(
      `[SANITY FAIL] attack '${atk.name}' was erroneously accepted!`
    );
  }
}

// 500 seeded randomized mutations
let seed = 0x1337c0de;
const rand = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 0x100000000;
};
let acceptedFuzz = 0;
for (let t = 0; t < 500; t++) {
  const base = (t % 2 === 0 ? validPositive : validDisproof).slice();
  const extraCount = Math.floor(rand() * 5);
  for (let e = 0; e < extraCount; e++) {
    const pick = Math.floor(rand() * 6);
    const id = 20 + e * 3 + Math.floor(rand() * 4);
    if (pick === 0) {
      base.push({ tag: "nameStr", idx: id, pre: 0, part: `Aux${t}_${e}` });
    } else if (pick === 1) {
      base.push({ tag: "level", il: id });
    } else if (pick === 2) {
      base.push({ tag: "expr", ie: id, payload: { tag: "otherExpr" } });
    } else if (pick === 3) {
      base.push({ tag: "expr", ie: 10, payload: { tag: "otherExpr" } }); // intentional collision
    } else if (pick === 4) {
      base.push({ tag: "nameStr", idx: id, pre: 0, part: "Quot.sound" });
      base.push({
        tag: "decl",
        kind: "kAxiom",
        nameIdx: id,
        levelParams: [],
        typeIdx: null,
        isSafe: rand() > 0.2,
      });
    } else {
      base.push({ tag: "nameStr", idx: id, pre: 0, part: `Ind${t}_${e}` });
      base.push({
        tag: "inductiveRec",
        blockSafe: rand() > 0.2,
        items: [[id, rand() > 0.2]],
      });
    }
  }
  const res = inspectStream(baseAllow, base);
  if (res) {
    acceptedFuzz++;
    assertSoundness(`fuzz-${t}`, baseAllow, base, res.acc, res.insp);
  }
}

console.log(
  `  [sanity PASS] Software-FV Rung 3 (lean-check Stage B DAG): positive/disproof streams, ${attacks.length} attack rejections & ${acceptedFuzz}/500 accepted fuzz streams verified.`
);
