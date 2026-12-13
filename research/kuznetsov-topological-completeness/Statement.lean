-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Topology.Sets.Opens
import Mathlib.Order.Heyting.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Philosophy of Logic — Kuznetsov's Problem (1975)

Intermediate (superintuitionistic) logics lie between Brouwer–Heyting intuitionistic propositional
logic (`IPC`) and classical propositional logic (`CPC`), capturing the spectrum of constructive vs.
classical accounts of logical truth. While Shehtman (1977) and Litak (2004) showed that there exist
Kripke-incomplete intermediate logics, **Kuznetsov's Problem** (A. V. Kuznetsov, 1975) asks whether
every intermediate logic is **topologically complete** under Tarski's open-set semantics — i.e.,
for every intermediate logic `IPC + Ax` and every formula `φ` unprovable in `IPC + Ax`, there
exists a topological space `X` whose Heyting algebra of open sets `Opens X` validates every axiom
in `Ax` while refuting `φ`.

Bezhanishvili, Gabelaia, and Jibladze (J. Math. Log., 2022) proved a negative solution for the
strictly richer setting of bi-Heyting algebras / Heyting–Brouwer logic (`HB`), but Kuznetsov's
original question for standard intermediate logics over `IPC` remains open.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (every intermediate logic is topologically complete) or by proving
`theorem disproof : ¬ statementProp` (exhibiting a topologically incomplete intermediate logic `Ax`
and unprovable formula `φ` valid in all topological models of `Ax`).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Propositional formulas in the language of intuitionistic logic (`IPC`). -/
inductive IntForm : Type where
  | var : ℕ → IntForm
  | bot : IntForm
  | imp : IntForm → IntForm → IntForm
  | and : IntForm → IntForm → IntForm
  | or : IntForm → IntForm → IntForm

/-- Uniform substitution of formulas for propositional variables. -/
def substIntForm (σ : ℕ → IntForm) : IntForm → IntForm
  | IntForm.var n => σ n
  | IntForm.bot => IntForm.bot
  | IntForm.imp a b => IntForm.imp (substIntForm σ a) (substIntForm σ b)
  | IntForm.and a b => IntForm.and (substIntForm σ a) (substIntForm σ b)
  | IntForm.or a b => IntForm.or (substIntForm σ a) (substIntForm σ b)

/-- Standard Hilbert-style derivability for the intermediate logic `IPC + Ax` (the 9 canonical
    IPC axiom schemas closed under extra axioms `Ax`, uniform substitution, and modus ponens). -/
inductive IntDerives (Ax : Set IntForm) : IntForm → Prop where
  | ax {φ : IntForm} : φ ∈ Ax → IntDerives Ax φ
  | k (a b : IntForm) : IntDerives Ax (IntForm.imp a (IntForm.imp b a))
  | s (a b c : IntForm) :
      IntDerives Ax
        (IntForm.imp (IntForm.imp a (IntForm.imp b c))
          (IntForm.imp (IntForm.imp a b) (IntForm.imp a c)))
  | andIntro (a b : IntForm) :
      IntDerives Ax (IntForm.imp a (IntForm.imp b (IntForm.and a b)))
  | andLeft (a b : IntForm) :
      IntDerives Ax (IntForm.imp (IntForm.and a b) a)
  | andRight (a b : IntForm) :
      IntDerives Ax (IntForm.imp (IntForm.and a b) b)
  | orLeft (a b : IntForm) :
      IntDerives Ax (IntForm.imp a (IntForm.or a b))
  | orRight (a b : IntForm) :
      IntDerives Ax (IntForm.imp b (IntForm.or a b))
  | orElim (a b c : IntForm) :
      IntDerives Ax
        (IntForm.imp (IntForm.imp a c)
          (IntForm.imp (IntForm.imp b c) (IntForm.imp (IntForm.or a b) c)))
  | efq (a : IntForm) : IntDerives Ax (IntForm.imp IntForm.bot a)
  | subst {φ : IntForm} (σ : ℕ → IntForm) :
      IntDerives Ax φ → IntDerives Ax (substIntForm σ φ)
  | mp {a b : IntForm} :
      IntDerives Ax (IntForm.imp a b) → IntDerives Ax a → IntDerives Ax b

/-- Tarski open-set evaluation of an intuitionistic formula in the Heyting algebra `Opens X`
    of open subsets of a topological space `X`. -/
noncomputable def evalOpens {X : Type} [TopologicalSpace X]
    (v : ℕ → TopologicalSpace.Opens X) : IntForm → TopologicalSpace.Opens X
  | IntForm.var n => v n
  | IntForm.bot => ⊥
  | IntForm.imp a b => evalOpens v a ⇨ evalOpens v b
  | IntForm.and a b => evalOpens v a ⊓ evalOpens v b
  | IntForm.or a b => evalOpens v a ⊔ evalOpens v b

/-- A formula `φ` is valid on a topological space `X` iff it evaluates to the whole space `⊤`
    under every assignment of open sets to propositional variables. -/
def ValidOnTopSpace (X : Type) [TopologicalSpace X] (φ : IntForm) : Prop :=
  ∀ (v : ℕ → TopologicalSpace.Opens X), evalOpens v φ = ⊤

/-- Open Problem in Philosophy of Logic (Kuznetsov's Problem, 1975):
    every intermediate logic `IPC + Ax` is topologically complete — every formula not derivable
    from `IPC + Ax` is refuted by some topological space validating `Ax`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (Ax : Set IntForm) (φ : IntForm),
    ¬ IntDerives Ax φ →
      ∃ (X : Type) (_ : TopologicalSpace X),
        (∀ ψ ∈ Ax, ValidOnTopSpace X ψ) ∧ ¬ ValidOnTopSpace X φ
