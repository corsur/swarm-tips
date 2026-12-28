-- @lean-policy: 4
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Millennium BSD Congruent Number Stepping Stone [Child 0.1 → `open-bsd-congruent-three-primes-567`]:
    Exact residue-5 slice of the `ω(n) = 3` Birch and Swinnerton-Dyer congruent-number
    conjecture: every squarefree product of three distinct primes `p < q < r` satisfying
    `p * q * r ≡ 5 (mod 8)` is a congruent number.
    Together with the `6 (mod 8)` and `7 (mod 8)` slices, this forms an exact 3-way
    conjunctive decomposition of `open-bsd-congruent-three-primes-567`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (p q r : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r →
    p < q → q < r → (p * q * r) % 8 = 5 →
      isCongruentNumber (p * q * r)
