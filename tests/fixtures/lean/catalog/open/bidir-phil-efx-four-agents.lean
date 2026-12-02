-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Distributive Justice — EFX Existence for 4 Additive Agents

Ronald Dworkin's envy test ("no person prefers someone else's bundle of resources to their own")
is a foundational principle of egalitarian distributive justice in moral and political philosophy.
For indivisible goods, exact envy-freeness is generally impossible (e.g., one indivisible good
shared among multiple people). **Envy-Freeness up to any Good (EFX)**, introduced by Caragiannis,
Kurokawa, Moulin, Procaccia, Shah, and Wang (2016), is the sharpest discrete relaxation: no agent
envies another agent's bundle once *any single* good is removed from that bundle.

Complete EFX allocations always exist for `n = 2` (Plaut–Roughgarden 2018) and `n = 3` additive
agents (Chaudhury–Garg–Mehlhorn 2020), and for `n = 4` additive agents with at most `m ≤ 9` goods
(Mehlhorn et al., August 2026) or when one good may be discarded (Berger et al. 2022). Whether a
complete EFX allocation always exists for `n = 4` agents with strictly positive additive valuations
over an arbitrary finite number `m` of indivisible goods remains a major open problem.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (universal EFX existence for 4 strictly positive additive agents)
or by proving `theorem disproof : ¬ statementProp` (exhibiting an explicit finite counterexample
valuation matrix admitting no complete EFX allocation).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Additive utility that agent `i` assigns to agent `j`'s allocated bundle. -/
def efxBundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) (i j : Fin 4) : ℕ :=
  Finset.sum (Finset.univ.filter (fun g : Fin m => alloc g = j)) (fun g => v i g)

/-- Complete allocation `alloc` is EFX (Envy-Free up to any Good) for additive valuations `v`:
    for every pair of agents `i, j` and every good `g` assigned to `j`, removing `g` from `j`'s
    bundle eliminates any envy of `i` toward `j` (expressed additively without `ℕ` subtraction
    truncation). -/
def IsEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      efxBundleUtility v alloc i j ≤ efxBundleUtility v alloc i i + v i g

/-- Open Problem in Formal Ethics & Distributive Justice (EFX for 4 Additive Agents):
    for every finite number `m` of indivisible goods and every strictly positive additive
    valuation profile `v : Fin 4 → Fin m → ℕ`, there exists a complete EFX allocation.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Fin 4), IsEFX4 v alloc
