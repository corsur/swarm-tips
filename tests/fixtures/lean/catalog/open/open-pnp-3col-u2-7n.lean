-- @lean-policy: 4
import Mathlib.Data.Fin.Basic
import SwarmProofs.Chains.Circuits.Defs.V1

/-- Number of undirected edges `C(v, 2) = v(v - 1)/2` on `v` labeled vertices. -/
def edgeCount (v : ℕ) : ℕ :=
  v * (v - 1) / 2

/-- Co-lexicographic index of undirected edge `{i, j}` (`i < j`): `j(j - 1)/2 + i`.
    Bijects `{ (i, j) | 0 ≤ i < j < v }` onto `{0, ..., edgeCount v - 1}` with zero
    subtraction underflow for every `i < j`. -/
def edgeIdx (i j : ℕ) : ℕ :=
  j * (j - 1) / 2 + i

/-- Undirected edge indicator read from an `edgeCount v`-bit adjacency vector `x`. -/
def hasEdge (v : ℕ) (x : Fin (edgeCount v) → Bool) (i j : Fin v) : Bool :=
  if i.val < j.val then
    if hlt : edgeIdx i.val j.val < edgeCount v then
      x ⟨edgeIdx i.val j.val, hlt⟩
    else
      false
  else
    false

/-- NP-complete Graph 3-Colorability predicate on `v` vertices encoded by `n = edgeCount v`
    edge bits `x`. -/
def Is3Colorable (v : ℕ) (x : Fin (edgeCount v) → Bool) : Prop :=
  ∃ (c : Fin v → Fin 3),
    ∀ (i j : Fin v), i.val < j.val → hasEdge v x i j = true → c i ≠ c j

/-- Millennium P vs NP Stepping Stone [Intermediate `U₂` Node]: `≥ 7n` Boolean circuit lower bound
    over the 14-gate De Morgan (`U₂`) basis (`isDeMorganOp`) for NP-complete Graph 3-Colorability,
    strictly strengthening `open-pnp-3col-u2-6n` and implied by `open-pnp-3col-superlinear-b2`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∃ (V₀ : ℕ), ∀ (v : ℕ), V₀ ≤ v →
    ∀ (s : ℕ), s < 7 * edgeCount v →
      ∀ (gates : ℕ → Gate),
        (∀ k : ℕ, k < s → isDeMorganOp (gates k).op) →
          ∃ (x : Fin (edgeCount v) → Bool),
            ¬ ((evalCircuitFin (edgeCount v) s gates x = true) ↔ Is3Colorable v x)
