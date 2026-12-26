-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Accord v2 Child Sub-Lemma (Prove OR Disprove): Distributive Justice — `(3/4)`-EFX Existence for 4 Additive Agents

Accord v2 Child 0 of `bidir-phil-efx-four-agents`: relaxes exact `1`-EFX for `4` additive agents
to `(3/4)`-approximate EFX (`u_i(A_i) ≥ (3/4) · u_i(A_j \ {g})` for every `g ∈ A_j`), written
additively over `ℕ` as `3 * u_i(A_j) ≤ 4 * u_i(A_i) + 3 * v_i(g)` without `ℕ` subtraction
truncation.

For additive valuations over arbitrary finite numbers `m` of indivisible goods, Amanatidis,
Markakis, and Ntokos (2020) proved universal `0.618` (`(√5 - 1)/2`)-EFX existence for all `n`, and
for `n = 4` additive agents the best known universal complete approximate-EFX guarantee stands at
`2/3`-EFX (while exact `1`-EFX is known only for `m ≤ 9` or with charity). Whether every `4`-agent
strictly positive additive instance admits a complete `(3/4)`-EFX allocation remains open as of
December 2026. Exact `1`-EFX for 4 agents implies `(3/4)`-EFX immediately; conversely, any
counterexample without a complete `(3/4)`-EFX allocation immediately refutes exact `1`-EFX for 4
agents (`EFX4Parent`).

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (universal `(3/4)`-EFX existence for 4 strictly positive additive
agents) or by proving `theorem disproof : ¬ statementProp` (exhibiting a finite valuation matrix
admitting no complete `(3/4)`-EFX allocation).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Additive utility that agent `i` assigns to agent `j`'s allocated bundle. -/
def efxBundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) (i j : Fin 4) : ℕ :=
  Finset.sum (Finset.univ.filter (fun g : Fin m => alloc g = j)) (fun g => v i g)

/-- Complete allocation `alloc` is `(3/4)`-EFX for `4` additive agents:
    for every pair of agents `i, j` and every good `g` assigned to `j`,
    `3 * (u_i(A_j) - v_i(g)) ≤ 4 * u_i(A_i)`, expressed additively over `ℕ` without
    subtraction truncation. -/
def IsThreeQuartersEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      3 * efxBundleUtility v alloc i j ≤ 4 * efxBundleUtility v alloc i i + 3 * v i g

/-- Accord v2 Child Sub-Lemma [Child 0 → `bidir-phil-efx-four-agents`]:
    for every finite number `m` of indivisible goods and every strictly positive additive
    valuation profile `v : Fin 4 → Fin m → ℕ`, there exists a complete `(3/4)`-EFX allocation.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Fin 4), IsThreeQuartersEFX4 v alloc
