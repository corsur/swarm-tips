-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import SwarmProofs.Chains.Circuits.Defs.V1

/-!
# Master Reduction Verification: Millennium P vs NP Boolean Circuit Diamond DAG

Zero-`sorry` Lean 4 kernel verification linking the super-linear `B₂` Graph 3-Colorability
circuit lower bound (`open-pnp-3col-superlinear-b2.lean`) across both the `B₂` and `U₂`
multi-level ladders:
1. `PnP3ColSuperlinearB2 → PnP3ColB2_5n`
2. `PnP3ColB2_5n → PnP3ColB2_4n`
3. `PnP3ColSuperlinearB2 → PnP3ColU2_7n`
4. `PnP3ColU2_7n → PnP3ColU2_6n`
5. Contrapositive refutation chains:
   - `¬ PnP3ColB2_4n → ¬ PnP3ColB2_5n` and `¬ PnP3ColB2_5n → ¬ PnP3ColSuperlinearB2`
   - `¬ PnP3ColU2_6n → ¬ PnP3ColU2_7n` and `¬ PnP3ColU2_7n → ¬ PnP3ColSuperlinearB2`

All five propositions match their on-chain catalog statements verbatim.
-/

/-- Number of undirected edges `C(v, 2) = v(v - 1)/2` on `v` labeled vertices. -/
def edgeCount (v : ℕ) : ℕ :=
  v * (v - 1) / 2

/-- Co-lexicographic index of undirected edge `{i, j}` (`i < j`): `j(j - 1)/2 + i`. -/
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

/-- Super-linear `B₂` parent (`open-pnp-3col-superlinear-b2.lean`). -/
def PnP3ColSuperlinearB2 : Prop :=
  ∀ (c : ℕ), ∃ (V₀ : ℕ), ∀ (v : ℕ), V₀ ≤ v →
    ∀ (s : ℕ), s < c * edgeCount v →
      ∀ (gates : ℕ → Gate),
        ∃ (x : Fin (edgeCount v) → Bool),
          ¬ ((evalCircuitFin (edgeCount v) s gates x = true) ↔ Is3Colorable v x)

/-- Intermediate `≥ 5n` full-basis `B₂` child (`open-pnp-3col-b2-5n.lean`). -/
def PnP3ColB2_5n : Prop :=
  ∃ (V₀ : ℕ), ∀ (v : ℕ), V₀ ≤ v →
    ∀ (s : ℕ), s < 5 * edgeCount v →
      ∀ (gates : ℕ → Gate),
        ∃ (x : Fin (edgeCount v) → Bool),
          ¬ ((evalCircuitFin (edgeCount v) s gates x = true) ↔ Is3Colorable v x)

/-- Leaf `≥ 4n` full-basis `B₂` child (`open-pnp-3col-b2-4n.lean`). -/
def PnP3ColB2_4n : Prop :=
  ∃ (V₀ : ℕ), ∀ (v : ℕ), V₀ ≤ v →
    ∀ (s : ℕ), s < 4 * edgeCount v →
      ∀ (gates : ℕ → Gate),
        ∃ (x : Fin (edgeCount v) → Bool),
          ¬ ((evalCircuitFin (edgeCount v) s gates x = true) ↔ Is3Colorable v x)

/-- Intermediate `≥ 7n` De Morgan `U₂` child (`open-pnp-3col-u2-7n.lean`). -/
def PnP3ColU2_7n : Prop :=
  ∃ (V₀ : ℕ), ∀ (v : ℕ), V₀ ≤ v →
    ∀ (s : ℕ), s < 7 * edgeCount v →
      ∀ (gates : ℕ → Gate),
        (∀ k : ℕ, k < s → isDeMorganOp (gates k).op) →
          ∃ (x : Fin (edgeCount v) → Bool),
            ¬ ((evalCircuitFin (edgeCount v) s gates x = true) ↔ Is3Colorable v x)

/-- Leaf `≥ 6n` De Morgan `U₂` child (`open-pnp-3col-u2-6n.lean`). -/
def PnP3ColU2_6n : Prop :=
  ∃ (V₀ : ℕ), ∀ (v : ℕ), V₀ ≤ v →
    ∀ (s : ℕ), s < 6 * edgeCount v →
      ∀ (gates : ℕ → Gate),
        (∀ k : ℕ, k < s → isDeMorganOp (gates k).op) →
          ∃ (x : Fin (edgeCount v) → Bool),
            ¬ ((evalCircuitFin (edgeCount v) s gates x = true) ↔ Is3Colorable v x)

/-- Master Reduction Theorem for the Millennium P vs NP Boolean Circuit Diamond DAG. -/
def statementProp : Prop :=
  (PnP3ColSuperlinearB2 → PnP3ColB2_5n) ∧
  (PnP3ColB2_5n → PnP3ColB2_4n) ∧
  (PnP3ColSuperlinearB2 → PnP3ColU2_7n) ∧
  (PnP3ColU2_7n → PnP3ColU2_6n) ∧
  (¬ PnP3ColB2_4n → ¬ PnP3ColB2_5n) ∧
  (¬ PnP3ColB2_5n → ¬ PnP3ColSuperlinearB2) ∧
  (¬ PnP3ColU2_6n → ¬ PnP3ColU2_7n) ∧
  (¬ PnP3ColU2_7n → ¬ PnP3ColSuperlinearB2)

lemma superlinear_implies_b2_5n_aux : PnP3ColSuperlinearB2 → PnP3ColB2_5n := by
  intro hSup
  exact hSup 5

private lemma b2_5n_implies_b2_4n_aux : PnP3ColB2_5n → PnP3ColB2_4n := by
  rintro ⟨V₀, h5⟩
  refine ⟨V₀, ?_⟩
  intro v hv s hs gates
  exact h5 v hv s (by omega) gates

private lemma superlinear_implies_u2_7n_aux : PnP3ColSuperlinearB2 → PnP3ColU2_7n := by
  intro hSup
  obtain ⟨V₀, h7⟩ := hSup 7
  refine ⟨V₀, ?_⟩
  intro v hv s hs gates _
  exact h7 v hv s hs gates

private lemma u2_7n_implies_u2_6n_aux : PnP3ColU2_7n → PnP3ColU2_6n := by
  rintro ⟨V₀, h7⟩
  refine ⟨V₀, ?_⟩
  intro v hv s hs gates hdm
  exact h7 v hv s (by omega) gates (fun k hk => hdm k (by omega))

theorem proof : statementProp :=
  ⟨superlinear_implies_b2_5n_aux,
   b2_5n_implies_b2_4n_aux,
   superlinear_implies_u2_7n_aux,
   u2_7n_implies_u2_6n_aux,
   fun hnot h5 => hnot (b2_5n_implies_b2_4n_aux h5),
   fun hnot hSup => hnot (superlinear_implies_b2_5n_aux hSup),
   fun hnot h7 => hnot (u2_7n_implies_u2_6n_aux h7),
   fun hnot hSup => hnot (superlinear_implies_u2_7n_aux hSup)⟩

theorem superlinear_implies_b2_5n : PnP3ColSuperlinearB2 → PnP3ColB2_5n := proof.1

theorem b2_5n_implies_b2_4n : PnP3ColB2_5n → PnP3ColB2_4n := proof.2.1

theorem superlinear_implies_u2_7n : PnP3ColSuperlinearB2 → PnP3ColU2_7n := proof.2.2.1

theorem u2_7n_implies_u2_6n : PnP3ColU2_7n → PnP3ColU2_6n := proof.2.2.2.1

theorem not_b2_4n_implies_not_b2_5n : ¬ PnP3ColB2_4n → ¬ PnP3ColB2_5n := proof.2.2.2.2.1

theorem not_b2_5n_implies_not_superlinear : ¬ PnP3ColB2_5n → ¬ PnP3ColSuperlinearB2 :=
  proof.2.2.2.2.2.1

theorem not_u2_6n_implies_not_u2_7n : ¬ PnP3ColU2_6n → ¬ PnP3ColU2_7n := proof.2.2.2.2.2.2.1

theorem not_u2_7n_implies_not_superlinear : ¬ PnP3ColU2_7n → ¬ PnP3ColSuperlinearB2 :=
  proof.2.2.2.2.2.2.2
