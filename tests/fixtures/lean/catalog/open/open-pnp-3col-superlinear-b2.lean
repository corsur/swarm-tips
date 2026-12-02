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

/-- Millennium P vs NP Frontier [Parent]: Super-linear (`ω(n)`) Boolean circuit lower bound
    over the full binary basis `B₂` for NP-complete Graph 3-Colorability. For every linear
    factor `c : ℕ`, there exists a vertex threshold `V₀` such that for every `v ≥ V₀`, no
    `B₂`-circuit of size `s < c * edgeCount v` computes `Is3Colorable v`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (c : ℕ), ∃ (V₀ : ℕ), ∀ (v : ℕ), V₀ ≤ v →
    ∀ (s : ℕ), s < c * edgeCount v →
      ∀ (gates : ℕ → Gate),
        ∃ (x : Fin (edgeCount v) → Bool),
          ¬ ((evalCircuitFin (edgeCount v) s gates x = true) ↔ Is3Colorable v x)
