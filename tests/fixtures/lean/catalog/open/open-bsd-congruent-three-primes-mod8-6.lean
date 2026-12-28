-- @lean-policy: 4
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Millennium BSD Congruent Number Stepping Stone [Child 0.2 → `open-bsd-congruent-three-primes-567`]:
    Exact residue-6 slice of the `ω(n) = 3` Birch and Swinnerton-Dyer congruent-number
    conjecture: since any product of three distinct primes `p < q < r` with
    `p * q * r ≡ 6 (mod 8)` forces `p = 2`, every product `2 * q * r ≡ 6 (mod 8)` of `2`
    with two distinct odd primes `2 < q < r` is a congruent number.
    Together with the `5 (mod 8)` and `7 (mod 8)` slices, this forms an exact 3-way
    conjunctive decomposition of `open-bsd-congruent-three-primes-567`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (q r : ℕ), Nat.Prime q → Nat.Prime r →
    2 < q → q < r → (2 * q * r) % 8 = 6 →
      isCongruentNumber (2 * q * r)
