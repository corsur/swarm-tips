-- @lean-policy: 4
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Millennium BSD Congruent Number Stepping Stone [Child 0 → `millennium-bsd-congruent-squarefree`]:
    Universal `ω(n) = 3` slice of the Birch and Swinnerton-Dyer congruent-number conjecture:
    every squarefree product of three distinct primes `p < q < r` satisfying
    `p * q * r ≡ 5, 6, or 7 (mod 8)` is a congruent number.
    Extends Heegner (1952, `ω = 1`) and Monsky (1990, `ω = 2`); while Tian–Yuan–Zhang
    (2014/2017) proved infinitely many triples under Legendre-symbol conditions and Smith
    proved positive density, the universal all-triples statement remains open.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (p q r : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r →
    p < q → q < r →
    ((p * q * r) % 8 = 5 ∨ (p * q * r) % 8 = 6 ∨ (p * q * r) % 8 = 7) →
      isCongruentNumber (p * q * r)
