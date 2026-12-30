/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fin.VecNotation
import Mathlib.Data.Fintype.Basic
import Mathlib.Order.Lattice.Nat
import Mathlib.Tactic.Linarith
import SwarmProofs.Chains.Circuits.Defs.V1

/-!
# Track 2 Definitions: Post-Dec-2026 Surviving KRW `P ⊄ NC¹` & Affine Dispersers (V1)

Canonical frozen definitions for the surviving weak Karchmer–Raz–Wigderson (KRW) program after
the Dec 24, 2026 disproof of strong near-additive KRW (`arXiv:2612.41222`):
1. De Morgan formulas (`DMFormula`, `evalDMFormula`, `dmDepth`, `dmDepthOf`) with mandatory
   `NonConst` guard preventing constant-function vacuous counterexamples.
2. Karchmer–Wigderson communication games (`KWProtocol`, `kwDepth`, `runKW`, `SolvesKW`).
3. Row-major block composition (`compFunc`) and strictly associative iterated self-composition
   (`iterSelfComp`), truth-table indexing (`bitsToNat`, `truthTableFunc`), universal iterated
   composition (`univIteratedComp`), and universal-outer KW game (`SolvesUnivCompKW`,
   `univCompKWDepth`).
4. Demenkov–Kulikov (2011) `𝔽₂` affine disperser vocabulary (`xorList`, `affinePoint`,
   `IsLinIndepF2`, `IsAffineDisperser`, `AffineDisperserB2LowerBound`).
5. Surviving weak KRW statements (`KRWAsymWeak`, `KRWSelfWeak`, `KRWExistInnerMux`,
   `KRWUniversalOuter`) and exact zero-log `SIZE(n²) ⊄ NC¹` (`SizeN2NotInNC1`).
-/

/-- De Morgan Boolean formula over `n` input variables with fan-in-2 `AND`/`OR` gates and
    literal/constant leaves. -/
inductive DMFormula (n : ℕ) where
  | const (b : Bool)
  | lit (i : Fin n) (neg : Bool)
  | and (l r : DMFormula n)
  | or (l r : DMFormula n)

/-- Evaluate a De Morgan formula `φ` on input `x : Fin n → Bool`. -/
def evalDMFormula {n : ℕ} : DMFormula n → (Fin n → Bool) → Bool
  | .const b, _ => b
  | .lit i neg, x => if neg then !(x i) else x i
  | .and l r, x => evalDMFormula l x && evalDMFormula r x
  | .or l r, x => evalDMFormula l x || evalDMFormula r x

/-- Gate depth of a De Morgan formula (leaves have depth `0`). -/
def dmDepth {n : ℕ} : DMFormula n → ℕ
  | .const _ => 0
  | .lit _ _ => 0
  | .and l r => 1 + max (dmDepth l) (dmDepth r)
  | .or l r => 1 + max (dmDepth l) (dmDepth r)

/-- Minimum De Morgan formula depth `D(f)` of a Boolean function `f : (Fin n → Bool) → Bool`. -/
noncomputable def dmDepthOf {n : ℕ} (f : (Fin n → Bool) → Bool) : ℕ :=
  sInf { d : ℕ | ∃ φ : DMFormula n, evalDMFormula φ = f ∧ dmDepth φ ≤ d }

/-- Mandatory non-constancy guard for KRW composition bounds (`f` takes both `true` and `false`). -/
def NonConst {n : ℕ} (f : (Fin n → Bool) → Bool) : Prop :=
  (∃ x : Fin n → Bool, f x = true) ∧ (∃ y : Fin n → Bool, f y = false)

/-- Deterministic Karchmer–Wigderson communication protocol on `n`-bit inputs. -/
inductive KWProtocol (n : ℕ) where
  | output (i : Fin n)
  | alice (msg : (Fin n → Bool) → Bool) (lo hi : KWProtocol n)
  | bob (msg : (Fin n → Bool) → Bool) (lo hi : KWProtocol n)

/-- Communication depth (worst-case number of bits exchanged) of a KW protocol. -/
def kwDepth {n : ℕ} : KWProtocol n → ℕ
  | .output _ => 0
  | .alice _ lo hi => 1 + max (kwDepth lo) (kwDepth hi)
  | .bob _ lo hi => 1 + max (kwDepth lo) (kwDepth hi)

/-- Execute a KW protocol on Alice's input `x` and Bob's input `y`. -/
def runKW {n : ℕ} : KWProtocol n → (Fin n → Bool) → (Fin n → Bool) → Fin n
  | .output i, _, _ => i
  | .alice msg lo hi, x, y => if msg x then runKW hi x y else runKW lo x y
  | .bob msg lo hi, x, y => if msg y then runKW hi x y else runKW lo x y

/-- A KW protocol `P` solves the Karchmer–Wigderson relation `KW(f)` iff for every `x ∈ f⁻¹(1)`
    and `y ∈ f⁻¹(0)`, `P` outputs a coordinate `i` where `x i ≠ y i`. -/
def SolvesKW {n : ℕ} (P : KWProtocol n) (f : (Fin n → Bool) → Bool) : Prop :=
  ∀ x y : Fin n → Bool, f x = true → f y = false → x (runKW P x y) ≠ y (runKW P x y)

/-- Row-major flat index `i · m + j : Fin (n * m)` for block `(i, j) : Fin n × Fin m`. -/
def blockIdx {n m : ℕ} (i : Fin n) (j : Fin m) : Fin (n * m) :=
  ⟨i.val * m + j.val, by
    have hi : i.val + 1 ≤ n := i.isLt
    have hj : j.val < m := j.isLt
    have hmul : (i.val + 1) * m ≤ n * m := Nat.mul_le_mul_right m hi
    nlinarith⟩

/-- Row-major block composition `(f ◇ g)(z) = f(g(z_{0,·}), ..., g(z_{n-1,·}))`. -/
def compFunc {n m : ℕ} (f : (Fin n → Bool) → Bool) (g : (Fin m → Bool) → Bool) :
    (Fin (n * m) → Bool) → Bool :=
  fun z => f (fun i : Fin n => g (fun j : Fin m => z (blockIdx i j)))

/-- Strictly associative `r`-fold self-composition `f^{◇ r} : (Fin (b^r) → Bool) → Bool`
    with `r = 0` equal to the 1-bit identity and `r + 1` equal to `compFunc (iterSelfComp b f r) f`
    (definitionally matching `b ^ (r + 1) = b ^ r * b`). -/
def iterSelfComp (b : ℕ) (f : (Fin b → Bool) → Bool) :
    (r : ℕ) → (Fin (b ^ r) → Bool) → Bool
  | 0 => fun x => x ⟨0, by simp⟩
  | r + 1 => compFunc (iterSelfComp b f r) f

/-- Little-endian binary decoding `Fin b → Bool` into `ℕ`. -/
def bitsToNat : {b : ℕ} → (Fin b → Bool) → ℕ
  | 0, _ => 0
  | b + 1, x =>
      (if x ⟨0, Nat.zero_lt_succ b⟩ then 1 else 0) +
        2 * bitsToNat (fun i : Fin b => x ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩)

/-- Upper bound `bitsToNat x < 2 ^ b`. -/
theorem bitsToNat_lt : {b : ℕ} → (x : Fin b → Bool) → bitsToNat x < 2 ^ b
  | 0, _ => by simp [bitsToNat]
  | b + 1, x => by
      have ih := bitsToNat_lt (fun i : Fin b => x ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩)
      simp only [bitsToNat]
      have hpow : 2 ^ (b + 1) = 2 * 2 ^ b := Nat.pow_succ'
      cases x ⟨0, Nat.zero_lt_succ b⟩ <;> simp <;> omega

/-- Boolean function on `b` bits specified by a `2^b`-bit truth table `tt`. -/
def truthTableFunc (b : ℕ) (tt : Fin (2 ^ b) → Bool) : (Fin b → Bool) → Bool :=
  fun x => tt ⟨bitsToNat x, bitsToNat_lt x⟩

/-- Universal `r`-fold iterated composition `U_{b, r}(tt, x) = (truthTableFunc b tt)^{◇ r}(x)`
    on `N = 2^b + b^r` input bits. -/
def univIteratedComp (b r : ℕ) : (Fin (2 ^ b + b ^ r) → Bool) → Bool :=
  fun z =>
    let tt : Fin (2 ^ b) → Bool :=
      fun i => z ⟨i.val, Nat.lt_of_lt_of_le i.isLt (Nat.le_add_right _ _)⟩
    let x : Fin (b ^ r) → Bool :=
      fun j => z ⟨2 ^ b + j.val, Nat.add_lt_add_left j.isLt (2 ^ b)⟩
    iterSelfComp b (truthTableFunc b tt) r x

/-- A KW protocol `P` solves the universal-outer composition relation `U_n ◇ g`:
    given `X, Y ∈ ({0,1}^m)^n` whose outer vectors `i ↦ g(X_i)` and `i ↦ g(Y_i)` differ in at
    least one block `i`, `P` outputs a flat index `idx : Fin (n * m)` with `X idx ≠ Y idx`. -/
def SolvesUnivCompKW {n m : ℕ} (P : KWProtocol (n * m)) (g : (Fin m → Bool) → Bool) : Prop :=
  ∀ x y : Fin (n * m) → Bool,
    (∃ i : Fin n,
      g (fun j : Fin m => x (blockIdx i j)) ≠ g (fun j : Fin m => y (blockIdx i j))) →
    x (runKW P x y) ≠ y (runKW P x y)

/-- Minimum communication depth of the universal-outer composition game `KW(U_n ◇ g)`. -/
noncomputable def univCompKWDepth {n m : ℕ} (g : (Fin m → Bool) → Bool) : ℕ :=
  sInf { d : ℕ | ∃ P : KWProtocol (n * m), SolvesUnivCompKW (n := n) P g ∧ kwDepth P ≤ d }

/-- XOR fold over a list of Booleans (`𝔽₂` sum). -/
def xorList (l : List Bool) : Bool :=
  l.foldl Bool.xor false

/-- Affine point `base ⊕ ∑_{j < k} c_j · basis_j` in `𝔽₂^n`. -/
def affinePoint {n k : ℕ} (base : Fin n → Bool) (basis : Fin k → Fin n → Bool)
    (c : Fin k → Bool) : Fin n → Bool :=
  fun i => Bool.xor (base i)
    (xorList ((List.finRange k).map (fun j => if c j then basis j i else false)))

/-- Linear independence of `k` vectors `basis : Fin k → Fin n → Bool` over `𝔽₂`. -/
def IsLinIndepF2 {n k : ℕ} (basis : Fin k → Fin n → Bool) : Prop :=
  ∀ c : Fin k → Bool,
    (∀ i : Fin n,
      xorList ((List.finRange k).map (fun j => if c j then basis j i else false)) = false) →
    ∀ j : Fin k, c j = false

/-- A Boolean function `f : 𝔽₂^n → Bool` is an affine disperser for dimension `d` iff it is
    non-constant on every `d`-dimensional affine subspace of `𝔽₂^n`. -/
def IsAffineDisperser (n d : ℕ) (f : (Fin n → Bool) → Bool) : Prop :=
  ∀ (base : Fin n → Bool) (basis : Fin d → Fin n → Bool),
    IsLinIndepF2 basis →
    ∃ c₁ c₂ : Fin d → Bool, f (affinePoint base basis c₁) ≠ f (affinePoint base basis c₂)

/-- Foundation KRW-1 (Karchmer–Wigderson 1990 Equivalence):
    For every non-constant Boolean function `f : (Fin n → Bool) → Bool` and depth `d : ℕ`,
    `f` has a De Morgan formula of depth `≤ d` iff `KW(f)` has a protocol of depth `≤ d`. -/
def KWEquivalence : Prop :=
  ∀ (n : ℕ) (f : (Fin n → Bool) → Bool), NonConst f →
    ∀ d : ℕ,
      (∃ φ : DMFormula n, evalDMFormula φ = f ∧ dmDepth φ ≤ d) ↔
      (∃ P : KWProtocol n, SolvesKW P f ∧ kwDepth P ≤ d)

/-- Foundation KRW-2 (Shannon 1949 Formula Depth Counting Bound):
    For every `b ≥ 6`, there exists a non-constant `b`-bit Boolean function `f` with
    De Morgan formula depth `dmDepthOf f ≥ b / 2` (written in `ℕ` as `b ≤ 2 * dmDepthOf f`). -/
def ShannonFormulaDepthLB : Prop :=
  ∀ b : ℕ, 6 ≤ b →
    ∃ f : (Fin b → Bool) → Bool, NonConst f ∧ b ≤ 2 * dmDepthOf f

/-- Foundation KRW-3 (Explicit `B₂` Circuit Upper Bound for Universal Iterated Composition):
    For all `b ≥ 2`, `r ≥ 1`, `univIteratedComp b r` on `2^b + b^r` bits is computed by a
    straight-line `B₂` circuit of size `≤ 6 * b ^ (r - 1) * 2 ^ b + 1`. -/
def UnivIterCompCircuitUpper : Prop :=
  ∀ (b r : ℕ), 2 ≤ b → 1 ≤ r →
    ∃ (s : ℕ) (gates : ℕ → Gate),
      s ≤ 6 * b ^ (r - 1) * 2 ^ b + 1 ∧
      ∀ z : Fin (2 ^ b + b ^ r) → Bool,
        evalCircuitFin (2 ^ b + b ^ r) s gates z = univIteratedComp b r z

/-- Foundation D3 (Demenkov–Kulikov 2011 Affine Disperser `3n` Circuit Lower Bound):
    Every `B₂` circuit computing an `(n, d)`-affine disperser has size `s ≥ 3n - 3d - 6`
    (written in `ℕ` without subtraction underflow as `3 * n ≤ s + 3 * d + 6`). -/
def AffineDisperserB2LowerBound : Prop :=
  ∀ (n d : ℕ) (f : (Fin n → Bool) → Bool),
    IsAffineDisperser n d f →
    ∀ (s : ℕ) (gates : ℕ → Gate),
      (∀ x : Fin n → Bool, evalCircuitFin n s gates x = f x) →
      3 * n ≤ s + 3 * d + 6

/-- Surviving Post-Dec-2026 Weak Asymmetric KRW Conjecture (`open-krw-asym-weak`):
    There exist universal integers `k ≥ 1` and `c : ℕ` such that for all non-constant Boolean
    functions `f` and `g`, `k · D(f) + D(g) ≤ k · D(f ◇ g) + c` (i.e. `D(f ◇ g) ≥ D(f) + D(g)/k - c/k`).
    Survives the Dec 24, 2026 disproof of strong near-additive KRW (`arXiv:2612.41222`). -/
def KRWAsymWeak : Prop :=
  ∃ (k c : ℕ), 1 ≤ k ∧
    ∀ (n m : ℕ) (f : (Fin n → Bool) → Bool) (g : (Fin m → Bool) → Bool),
      NonConst f → NonConst g →
      k * dmDepthOf f + dmDepthOf g ≤ k * dmDepthOf (compFunc f g) + c

/-- Surviving Post-Dec-2026 Weak Self-Composition KRW Conjecture (`open-krw-self-weak`):
    There exist universal integers `k ≥ 1` and `c : ℕ` such that for every non-constant Boolean
    function `f`, `(k + 1) · D(f) ≤ k · D(f ◇ f) + c`. Implied by `KRWAsymWeak` and already
    sufficient (with Shannon counting) to separate `SIZE(n²)` from `NC¹`! -/
def KRWSelfWeak : Prop :=
  ∃ (k c : ℕ), 1 ≤ k ∧
    ∀ (n : ℕ) (f : (Fin n → Bool) → Bool),
      NonConst f →
      (k + 1) * dmDepthOf f ≤ k * dmDepthOf (compFunc f f) + c

/-- Surviving Weak Existential-Inner Multiplexer KRW Stepping Stone (`open-krw-exist-inner-mux`):
    There exist universal integers `k ≥ 1`, `c`, `M₀` such that for every `m ≥ M₀`, there exists a
    non-constant `m`-bit inner function `g` satisfying `k · D(f) + m ≤ k · D(f ◇ g) + c` for EVERY
    non-constant outer function `f`. -/
def KRWExistInnerMux : Prop :=
  ∃ (k c M₀ : ℕ), 1 ≤ k ∧
    ∀ (m : ℕ), M₀ ≤ m →
      ∃ (g : (Fin m → Bool) → Bool), NonConst g ∧
        ∀ (n : ℕ) (f : (Fin n → Bool) → Bool), NonConst f →
          k * dmDepthOf f + m ≤ k * dmDepthOf (compFunc f g) + c

/-- Surviving Weak Universal-Outer KRW Conjecture (`open-krw-universal-outer`):
    There exist universal integers `k ≥ 1` and `c` such that for every `n ≥ 1` and non-constant
    inner function `g : (Fin m → Bool) → Bool`, `k · n + D(g) ≤ k · KW(U_n ◇ g) + c`. -/
def KRWUniversalOuter : Prop :=
  ∃ (k c : ℕ), 1 ≤ k ∧
    ∀ (n m : ℕ) (g : (Fin m → Bool) → Bool),
      1 ≤ n → NonConst g →
      k * n + dmDepthOf g ≤ k * univCompKWDepth (n := n) g + c

/-- Exact Zero-Log `SIZE(n²) ⊄ NC¹` Separation (`open-pnp-size-n2-not-nc1`):
    For every constant `C : ℕ`, there exists an input length `N ≥ 2` and a Boolean function
    `F : (Fin N → Bool) → Bool` computable by a `B₂` circuit of size `s ≤ N²` whose De Morgan
    formula depth strictly exceeds `C · L` for every `L` with `2^L ≤ N` (i.e. `D(F) > C ⌊log₂ N⌋`). -/
def SizeN2NotInNC1 : Prop :=
  ∀ C : ℕ, ∃ (N : ℕ) (F : (Fin N → Bool) → Bool),
    2 ≤ N ∧
    (∃ (s : ℕ) (gates : ℕ → Gate), s ≤ N * N ∧
      ∀ x : Fin N → Bool, evalCircuitFin N s gates x = F x) ∧
    (∀ L : ℕ, 2 ^ L ≤ N → C * L < dmDepthOf F)

#guard bitsToNat (b := 3) ![true, false, true] = 5
#guard dmDepth (DMFormula.and (DMFormula.lit (0 : Fin 2) false) (DMFormula.lit 1 true)) = 1
#guard xorList [true, false, true] = false
#guard xorList [true, true, true] = true
