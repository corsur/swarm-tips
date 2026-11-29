-- swarm:polarity=bidirectional
-- @lean-policy: 4
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.Card
import Mathlib.Data.Finset.Fold
import Mathlib.Data.Fintype.Fin
import Mathlib.Order.Lattice.Nat
import Mathlib.Data.Real.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Bidirectional Software Formal Verification (Rung 1): Patched EigenTrust SCC Hop-Decay, Mass Conservation & Zero Rival-Slashing

Formal verification model of Swarm's patched reputation pipeline in
`crates/reputation-indexer/src/lib.rs` (`build_reputation`, `cap_at_entry_points`,
`direct_anchor_max_inflow`), `services/eigentrust/src/lib.rs` (`compute_eigentrust`),
and `services/mcp-server/src/web_position.rs` (`compute_web_positions`).

Over an arbitrary finite directed graph on `Fin n` with nonempty pre-trusted anchor set
`anchors`, non-negative edge weights `w`, and pre-trust damping `α ∈ (0, 1)`:
1. Self-loops (`u = v`) and non-anchor return edges targeting anchors
   (`u ∉ anchors ∧ v ∈ anchors`) are zeroed (`etSanitizedWeight`), while anchor-to-anchor
   edges are preserved.
2. Stationary EigenTrust scores `t` satisfy `t = (1 - α) · Cᵀ · t + α · p`, where
   stranded peers (`outSum = 0`) route uniformly to `anchors`.
3. Non-anchor peers are condensed into strongly connected components (`sccs`) in
   source-to-sink topological order. Each SCC `comp` computes per-node external inflow,
   applies exact intra-SCC shortest-hop decay `hopCap(v) = Σ_{u ∈ comp} ext(u) · (1 - α)^{d(u, v)}`,
   caps each node at `min(raw, hopCap)`, and enforces SCC mass conservation
   `Σ_{v ∈ comp} capped(v) ≤ Σ_{u ∈ comp} ext(u)` via proportional scaling.
4. Normalized `web_position` divides capped scores by `direct_anchor_max_inflow`
   (clamped to `[0, 1]`), anchoring the denominator strictly to direct single-hop
   anchor allocations.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver earns the
full bounty either by proving `theorem proof : statementProp` (certifying all three
universal security invariants across all finite graphs and attacker subgraphs) or by
proving `theorem disproof : ¬ statementProp` (exhibiting a genuine counterexample to
the patched specification).

For policy-4 registry promotion, solver proofs must start with
`-- SPDX-License-Identifier: Apache-2.0` and avoid `@[...]` attributes,
`instance`/`class`, and `open`/`local`/`scoped`.
-/

/-- Edge weight after self-loop removal and non-anchor -> anchor return-edge zeroing
    (`reputation-indexer::build_reputation` & `cap_at_entry_points`). -/
noncomputable def etSanitizedWeight {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : ℝ :=
  if u = v then 0
  else if u ∉ anchors ∧ v ∈ anchors then 0
  else w u v

/-- Total sanitized outgoing weight from vertex `u`. -/
noncomputable def etOutSum {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u : Fin n) : ℝ :=
  Finset.univ.sum fun v => etSanitizedWeight anchors w u v

/-- Row-normalized EigenTrust transition entry `C[u, v]`, routing stranded peers
    (`etOutSum = 0`) uniformly to `anchors` (`eigentrust::compute_eigentrust`). -/
noncomputable def etRowProb {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : ℝ :=
  if 0 < etOutSum anchors w u then
    etSanitizedWeight anchors w u v / etOutSum anchors w u
  else if v ∈ anchors then
    1 / (anchors.card : ℝ)
  else
    0

/-- Uniform pre-trust distribution `p` over `anchors`. -/
noncomputable def etPreTrust {n : ℕ} (anchors : Finset (Fin n)) (v : Fin n) : ℝ :=
  if v ∈ anchors then 1 / (anchors.card : ℝ) else 0

/-- Exact EigenTrust stationary fixed-point equation `t = (1 - α) · Cᵀ · t + α · p`. -/
def IsEigenTrustStationary {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (t : Fin n → ℝ) : Prop :=
  (∀ v : Fin n, 0 ≤ t v) ∧
  (Finset.univ.sum t = 1) ∧
  (∀ v : Fin n,
    t v = (1 - α) * (Finset.univ.sum fun u => t u * etRowProb anchors w u v) +
          α * etPreTrust anchors v)

/-- Positive sanitized directed edge between two non-anchor vertices. -/
def etPosEdge {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : Prop :=
  u ∉ anchors ∧ v ∉ anchors ∧ 0 < etSanitizedWeight anchors w u v

/-- Exact `k`-hop directed walk inside a vertex subset `S` using positive non-anchor edges. -/
inductive EtWalkIn {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (S : Finset (Fin n)) : ℕ → Fin n → Fin n → Prop where
  | refl (u : Fin n) (hu : u ∈ S) : EtWalkIn anchors w S 0 u u
  | step {k : ℕ} {u x v : Fin n} (hu : u ∈ S) (hx : x ∈ S)
      (hedge : etPosEdge anchors w u x)
      (hrest : EtWalkIn anchors w S k x v) :
      EtWalkIn anchors w S (k + 1) u v

/-- Directed reachability among non-anchor vertices. -/
def EtReach {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : Prop :=
  ∃ k : ℕ, EtWalkIn anchors w (Finset.univ \ anchors) k u v

/-- Mutual reachability (same strongly connected component) among non-anchor vertices. -/
def EtSameSCC {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : Prop :=
  EtReach anchors w u v ∧ EtReach anchors w v u

/-- Shortest directed intra-SCC hop distance from `u` to `v` within `comp`. -/
noncomputable def etDistIn {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (comp : Finset (Fin n)) (u v : Fin n) : ℕ :=
  sInf {k : ℕ | EtWalkIn anchors w comp k u v}

/-- Postcondition of source-to-sink topological Tarjan SCC condensation over `Finset.univ \ anchors`. -/
def IsValidSCCCondensation {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (sccs : List (Finset (Fin n))) : Prop :=
  (∀ comp ∈ sccs, comp.Nonempty ∧ comp ⊆ Finset.univ \ anchors) ∧
  (∀ v : Fin n, v ∉ anchors → ∃ comp ∈ sccs, v ∈ comp) ∧
  (∀ (i j : ℕ) (hi : i < sccs.length) (hj : j < sccs.length),
    i ≠ j → Disjoint sccs[i] sccs[j]) ∧
  (∀ comp ∈ sccs, ∀ u ∈ comp, ∀ v : Fin n, v ∉ anchors →
    (v ∈ comp ↔ EtSameSCC anchors w u v)) ∧
  (∀ (i j : ℕ) (hi : i < sccs.length) (hj : j < sccs.length),
    ∀ u ∈ sccs[i], ∀ v ∈ sccs[j],
    etPosEdge anchors w u v → i ≠ j → i < j)

/-- External trust inflow entering vertex `v` from all vertices outside `subset`. -/
noncomputable def etNodeExtInflow {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (cur : Fin n → ℝ)
    (subset : Finset (Fin n)) (v : Fin n) : ℝ :=
  (Finset.univ \ subset).sum fun u =>
    if 0 < etOutSum anchors w u then
      (1 - α) * max 0 (cur u) * (etSanitizedWeight anchors w u v / etOutSum anchors w u)
    else
      0

/-- Total external trust inflow entering a subset or SCC `subset`. -/
noncomputable def etSubsetExtInflow {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (cur : Fin n → ℝ)
    (subset : Finset (Fin n)) : ℝ :=
  subset.sum fun v => etNodeExtInflow anchors w α cur subset v

/-- Per-entry shortest-hop decayed upper bound inside SCC `comp`. -/
noncomputable def etHopCap {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (cur : Fin n → ℝ)
    (comp : Finset (Fin n)) (v : Fin n) : ℝ :=
  comp.sum fun u =>
    etNodeExtInflow anchors w α cur comp u * (1 - α) ^ (etDistIn anchors w comp u v)

/-- Single SCC capping step (`cap_at_entry_points`): clamp each vertex to `min(raw, hopCap)`
    and proportionally scale down whenever total component mass exceeds external inflow. -/
noncomputable def etCapOneSCC {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (cur : Fin n → ℝ)
    (comp : Finset (Fin n)) : Fin n → ℝ :=
  let extTotal := etSubsetExtInflow anchors w α cur comp
  let preEff : Fin n → ℝ := fun v =>
    min (max 0 (cur v)) (etHopCap anchors w α cur comp v)
  let compSum := comp.sum preEff
  let scale : ℝ := if extTotal < compSum ∧ 0 < compSum then extTotal / compSum else 1
  fun v => if v ∈ comp then scale * preEff v else cur v

/-- Full topological condensation fold of `cap_at_entry_points` over `sccs`. -/
noncomputable def etApplySCCaps {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (t : Fin n → ℝ)
    (sccs : List (Finset (Fin n))) : Fin n → ℝ :=
  sccs.foldl (etCapOneSCC anchors w α) t

/-- Direct single-hop trust inflow delivered by `anchors` to a non-anchor vertex `v`. -/
noncomputable def etDirectAnchorInflow {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (scores : Fin n → ℝ) (v : Fin n) : ℝ :=
  if v ∈ anchors then 0
  else anchors.sum fun a =>
    if 0 < etOutSum anchors w a then
      (1 - α) * max 0 (scores a) * (etSanitizedWeight anchors w a v / etOutSum anchors w a)
    else
      0

/-- Maximum direct single-hop inflow from `anchors` to any non-anchor vertex
    (`reputation-indexer::direct_anchor_max_inflow`). -/
noncomputable def etDirectAnchorMax {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (scores : Fin n → ℝ) : ℝ :=
  (Finset.univ \ anchors).fold max 0 (etDirectAnchorInflow anchors w α scores)

/-- Root-anchored normalized position in `[0, 1]` (`web_position::compute_web_positions`). -/
noncomputable def etWebPosition {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (capped : Fin n → ℝ) (v : Fin n) : ℝ :=
  let denom := etDirectAnchorMax anchors w α capped
  if 0 < denom then min 1 (max 0 (capped v / denom)) else 0

/-- Clause (a): Anchor invariance, pointwise non-amplification (`0 ≤ capped ≤ t`), exact
    per-SCC mass conservation (`Σ_{v ∈ comp} capped(v) ≤ ext(comp)`), zero-inflow
    elimination, and geometric cluster ceiling `α · Σ_{v ∈ S} capped(v) ≤ ext(S)` for
    every SCC-closed Sybil cluster `S ⊆ Finset.univ \ anchors`. -/
def EtSCCMassConservationSpec : Prop :=
  ∀ (n : ℕ) (anchors : Finset (Fin n)) (w : Fin n → Fin n → ℝ) (α : ℝ)
    (t : Fin n → ℝ) (sccs : List (Finset (Fin n))),
    anchors.Nonempty →
    (∀ u v : Fin n, 0 ≤ w u v) →
    0 < α → α < 1 →
    IsEigenTrustStationary anchors w α t →
    IsValidSCCCondensation anchors w sccs →
    let capped := etApplySCCaps anchors w α t sccs
    (∀ a ∈ anchors, capped a = t a) ∧
    (∀ v : Fin n, 0 ≤ capped v ∧ capped v ≤ t v) ∧
    (∀ comp ∈ sccs,
      comp.sum capped ≤ etSubsetExtInflow anchors w α capped comp ∧
      (etSubsetExtInflow anchors w α capped comp = 0 → ∀ v ∈ comp, capped v = 0)) ∧
    (∀ (S : Finset (Fin n)),
      S ⊆ Finset.univ \ anchors →
      (∀ comp ∈ sccs, (∃ u ∈ comp, u ∈ S) → comp ⊆ S) →
      α * S.sum capped ≤ etSubsetExtInflow anchors w α capped S)

/-- Clause (b): Exact intra-SCC hop-decay ceiling `(1 - α)^d` for every depth-`d` follower,
    plus strict decay `capped v ≤ (1 - α)^d · capped entry` (and `capped v < capped entry`
    for `v ≠ entry`) inside every single-entry SCC (including arbitrary `k`-node Sybil rings). -/
def EtSCCHopDecaySpec : Prop :=
  ∀ (n : ℕ) (anchors : Finset (Fin n)) (w : Fin n → Fin n → ℝ) (α : ℝ)
    (t : Fin n → ℝ) (sccs : List (Finset (Fin n))),
    anchors.Nonempty →
    (∀ u v : Fin n, 0 ≤ w u v) →
    0 < α → α < 1 →
    IsEigenTrustStationary anchors w α t →
    IsValidSCCCondensation anchors w sccs →
    let capped := etApplySCCaps anchors w α t sccs
    ∀ comp ∈ sccs,
      (∀ (v : Fin n), v ∈ comp → ∀ (d : ℕ),
        (∀ u ∈ comp, 0 < etNodeExtInflow anchors w α capped comp u →
          d ≤ etDistIn anchors w comp u v) →
        capped v ≤ (1 - α) ^ d * etSubsetExtInflow anchors w α capped comp) ∧
      (∀ (entry : Fin n), entry ∈ comp →
        (∀ u ∈ comp, u ≠ entry → etNodeExtInflow anchors w α capped comp u = 0) →
        0 < etNodeExtInflow anchors w α capped comp entry →
        ∀ (v : Fin n), v ∈ comp →
          capped v ≤ (1 - α) ^ (etDistIn anchors w comp entry v) * capped entry ∧
          (v ≠ entry → capped v < capped entry))

/-- Clause (c): Uniform anchor proportionality and zero rival-slashing under arbitrary
    non-anchor outgoing edge perturbations `w'` (including pooled attacker edges targeting
    a rival, arbitrary Sybil rings, and attempted non-anchor -> anchor return edges). -/
def EtZeroRivalSlashingSpec : Prop :=
  ∀ (n : ℕ) (anchors : Finset (Fin n)) (w w' : Fin n → Fin n → ℝ) (α : ℝ)
    (t t' : Fin n → ℝ) (sccs sccs' : List (Finset (Fin n))),
    anchors.Nonempty →
    (∀ u v : Fin n, 0 ≤ w u v) →
    (∀ u v : Fin n, 0 ≤ w' u v) →
    (∀ a ∈ anchors, ∀ v : Fin n, w' a v = w a v) →
    0 < α → α < 1 →
    IsEigenTrustStationary anchors w α t →
    IsEigenTrustStationary anchors w' α t' →
    IsValidSCCCondensation anchors w sccs →
    IsValidSCCCondensation anchors w' sccs' →
    let capped := etApplySCCaps anchors w α t sccs
    let capped' := etApplySCCaps anchors w' α t' sccs'
    (∃ (lam : ℝ), 0 < lam ∧ ∀ a ∈ anchors, t' a = lam * t a) ∧
    (∀ (h : Fin n), h ∉ anchors →
      (∀ u : Fin n, u ∉ anchors → w u h = 0) →
      ({h} : Finset (Fin n)) ∈ sccs' →
      etWebPosition anchors w α capped h ≤ etWebPosition anchors w' α capped' h)

/-- Universal bidirectional security specification of Swarm's patched EigenTrust
    SCC-capped, root-anchored reputation pipeline across all finite graphs. -/
def statementProp : Prop :=
  EtSCCMassConservationSpec ∧ EtSCCHopDecaySpec ∧ EtZeroRivalSlashingSpec
