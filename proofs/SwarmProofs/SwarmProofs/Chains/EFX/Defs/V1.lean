/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-- Additive utility that agent `i` assigns to agent `j`'s allocated bundle
    (definitionally identical to `efxBundleUtility` in `bidir-phil-efx-four-agents.lean`). -/
def bundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) (i j : Fin 4) : ℕ :=
  Finset.sum (Finset.univ.filter (fun g : Fin m => alloc g = j)) (fun g => v i g)

/-- Complete allocation `alloc` is EFX (Envy-Free up to any Good) for 4 additive agents
    (definitionally identical to `IsEFX4` in `bidir-phil-efx-four-agents.lean`). -/
def IsEFX {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      bundleUtility v alloc i j ≤ bundleUtility v alloc i i + v i g

/-- Additive utility that agent `i` assigns to agent `j`'s bundle in a partial allocation
    `alloc : Fin m → Option (Fin 4)`. -/
def partialBundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ)
    (alloc : Fin m → Option (Fin 4)) (i j : Fin 4) : ℕ :=
  Finset.sum (Finset.univ.filter (fun g : Fin m => alloc g = some j)) (fun g => v i g)

/-- Number of allocated goods in a partial allocation `alloc : Fin m → Option (Fin 4)`. -/
def allocatedCount {m : ℕ} (alloc : Fin m → Option (Fin 4)) : ℕ :=
  (Finset.univ.filter (fun g : Fin m => (alloc g).isSome)).card

/-- Partial allocation `alloc` is EFX (Envy-Free up to any Good) among allocated bundles. -/
def IsPartialEFX {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Option (Fin 4)) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = some j →
      partialBundleUtility v alloc i j ≤ partialBundleUtility v alloc i i + v i g

/-- Non-degenerate strictly positive additive valuation profile: every agent assigns strictly
    positive value to every good and distinct subsets of goods receive distinct total values
    from each agent. -/
def IsNonDegenerateVal {m : ℕ} (v : Fin 4 → Fin m → ℕ) : Prop :=
  (∀ (i : Fin 4) (g : Fin m), 0 < v i g) ∧
  (∀ (i : Fin 4) (S T : Finset (Fin m)), S ≠ T → Finset.sum S (v i) ≠ Finset.sum T (v i))

/-- Strict envy relation `i → j` in the envy graph of a partial allocation `alloc`. -/
def EnviesPartial {m : ℕ} (v : Fin 4 → Fin m → ℕ)
    (alloc : Fin m → Option (Fin 4)) (i j : Fin 4) : Prop :=
  partialBundleUtility v alloc i i < partialBundleUtility v alloc i j

/-- Acyclicity of the directed envy graph of `alloc`: no finite directed cycle of strict envy. -/
def IsEnvyCycleFree {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Option (Fin 4)) : Prop :=
  ∀ (k : ℕ) (c : Fin (k + 1) → Fin 4),
    (∀ t : Fin (k + 1),
      EnviesPartial v alloc (c t) (c ⟨(t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩)) →
    False

/-- Identical-Order (IDO) valuation profile: every agent ranks goods in non-increasing order
    `v i 0 ≥ v i 1 ≥ ... ≥ v i (m - 1)`. -/
def IsIdenticalOrder {m : ℕ} (v : Fin 4 → Fin m → ℕ) : Prop :=
  ∀ (i : Fin 4) (g₁ g₂ : Fin m), g₁.val ≤ g₂.val → v i g₂ ≤ v i g₁

/-- Live Mainnet parent statement (`bidir-phil-efx-four-agents.lean`): universal complete EFX
    existence for 4 strictly positive additive agents. -/
def EFX4Parent : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Fin 4), IsEFX v alloc

/-- Non-degenerate EFX-4 reduction: universal complete EFX existence restricted to
    non-degenerate (strictly positive, subset-sum-injective) valuation profiles. -/
def EFX4NonDegenerate : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    IsNonDegenerateVal v →
      ∃ (alloc : Fin m → Fin 4), IsEFX v alloc

/-- Single-good extension frontier for EFX-4: every envy-cycle-free incomplete partial EFX
    allocation on a non-degenerate 4-agent instance can be replaced by a partial EFX allocation
    allocating strictly more goods. -/
def EFX4ExtendOneGood : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Option (Fin 4)),
    IsNonDegenerateVal v →
    IsPartialEFX v alloc →
    IsEnvyCycleFree v alloc →
    allocatedCount alloc < m →
      ∃ (alloc' : Fin m → Option (Fin 4)),
        IsPartialEFX v alloc' ∧ allocatedCount alloc < allocatedCount alloc'

/-- Lipton–Markakis–Mossel–Saberi (2004) Envy-Cycle Elimination Lemma for partial EFX
    allocations: rotating bundles along directed envy cycles eliminates all cycles while
    preserving the unallocated set and the partial EFX invariant. -/
def EnvyCycleElimination : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Option (Fin 4)),
    IsPartialEFX v alloc →
      ∃ (alloc' : Fin m → Option (Fin 4)),
        (∀ g : Fin m, alloc' g = none ↔ alloc g = none) ∧
        IsPartialEFX v alloc' ∧
        IsEnvyCycleFree v alloc'

/-- Plaut–Roughgarden (2018) IDO-EFX + Berger–Cohen–Feldman–Fiat (2022) EFX with at most one
    charity good for 4 additive agents. -/
def EFXIdoAndCharity : Prop :=
  (∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) → IsIdenticalOrder v →
      ∃ (alloc : Fin m → Fin 4), IsEFX v alloc) ∧
  (∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Option (Fin 4)),
        IsPartialEFX v alloc ∧ m - 1 ≤ allocatedCount alloc)

-- Computable sanity checks on bundle utilities and partial allocation counts:
#guard bundleUtility (fun _ _ => 1) (fun g : Fin 4 => g) ⟨0, by decide⟩ ⟨0, by decide⟩ = 1
#guard allocatedCount (fun _ : Fin 4 => (none : Option (Fin 4))) = 0
#guard allocatedCount (fun g : Fin 4 => some g) = 4
