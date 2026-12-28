-- @lean-policy: 4
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Millennium BSD Congruent Number Stepping Stone [Child 1 → `millennium-bsd-congruent-squarefree`]:
    Universal `ω(n) = 4` squarefree slice of the Birch and Swinnerton-Dyer congruent-number
    conjecture: every squarefree product of four distinct primes `p < q < r < s` satisfying
    `p * q * r * s ≡ 5, 6, or 7 (mod 8)` is a congruent number.
    Extends the `ω = 1` (Heegner 1952), `ω = 2` (Monsky 1990), and `ω = 3` slices to four
    distinct prime factors; while Tian–Yuan–Zhang and Smith established infinite families and
    positive density, the universal all-quadruples statement remains open.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (p q r s : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r → Nat.Prime s →
    p < q → q < r → r < s →
    ((p * q * r * s) % 8 = 5 ∨ (p * q * r * s) % 8 = 6 ∨ (p * q * r * s) % 8 = 7) →
      isCongruentNumber (p * q * r * s)
