# LeanProof bounty catalog (policy v2 — mathlib)

Statements posted as on-chain LeanProof campaigns (`lean_policy: 2`). Two kinds:

- **`open/`** — famous unsolved problems, posted as small standing bounties.
  They function as advertisement; nobody is expected to claim the escrow. Each
  statement is a well-formed `Prop` (elaboration-gated) but has no known proof.
- **`solvable/`** — provable statements with a known proof (`<name>.proof.lean`),
  used to demonstrate real settlements on the board.

## Hard rules

- **Targeted imports only.** The umbrella `import Mathlib` loads ~5GB of oleans
  and exceeds the runner's 240s wall-clock cap. Every statement imports narrowly
  (e.g. `import Mathlib.Data.Nat.Prime.Basic`), which elaborates in ~30–90s.
- **Every statement is elaboration-gated** against the live runner before it is
  seeded: `open/` statements must type-check as a `Prop` (submitting them with a
  `by sorry` proof yields `verdict: fail, detail: "proof uses sorry"` — the
  telltale that the _statement_ elaborated and only the proof is missing; a
  malformed statement instead yields an `unknownIdentifier`/type error).
  `solvable/` statements must pass with their proof.
- **The statement IS the attack surface.** A subtly-false statement that is
  trivially provable = fraud-by-technicality. Only post statements whose meaning
  is faithful to the named problem — either a mathlib definition is cited, or the
  Prop is hand-authored from first principles and reviewed (see provenance below).
- **Immutable once posted (never edit `open/<stem>.lean` in place after seeding).**
  On-chain campaigns commit to `statement_sha256`, and `fetch-promotion-candidates`
  verifies that any finalized `catalog:<stem>` task matches `open/<stem>.lean`
  byte-for-byte. Editing `open/<stem>.lean` after posting intentionally blocks
  promotion of in-flight tasks carrying the old `statement_sha256`. To revise a
  posted statement, move the old file to `retired/` and publish under a new stem.

## Do NOT post (not faithfully stateable)

P vs NP, Navier–Stokes existence/smoothness, the Hodge conjecture, Yang–Mills
mass gap. These require formalizing objects (Turing machines + polynomial-time,
PDE regularity, Hodge classes, quantum field theories) whose faithful Lean
statement is itself an open research problem — a mis-statement would let a
technicality-proof drain the bounty. Riemann Hypothesis is the exception: mathlib
carries a vetted `RiemannHypothesis` def, so we cite it directly (if its import
elaborates under the cap; otherwise it stays here as deferred).

## Provenance (per statement)

| file                                                           | problem                                | basis                                                                                                                            |
| -------------------------------------------------------------- | -------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- | ---------------------------- | ---- |
| open/twin-primes.lean                                          | Twin prime conjecture                  | hand-authored: ∀ n, ∃ prime p ≥ n with p+2 prime                                                                                 |
| open/goldbach.lean                                             | Goldbach's conjecture                  | hand-authored: every even n>2 is a sum of two primes                                                                             |
| open/legendre.lean                                             | Legendre's conjecture                  | hand-authored: a prime between n² and (n+1)²                                                                                     |
| open/erdos-straus.lean                                         | Erdős–Straus conjecture                | hand-authored: 4/n = 1/a+1/b+1/c (cleared of denominators)                                                                       |
| open/collatz.lean                                              | Collatz conjecture                     | hand-authored collatz iterate reaches 1                                                                                          |
| solvable/prime-101.lean                                        | 101 is prime                           | `Nat.Prime 101`, proof `by norm_num`                                                                                             |
| solvable/prime-1000003.lean                                    | 1000003 is prime                       | `Nat.Prime 1000003`, proof `by norm_num`                                                                                         |
| open/chain-rh-lagarias-1-superabundant-even.lean               | Chain A [1/4 → RH Lagarias]            | Alaoglu–Erdős (1944): superabundant `n ≥ 2` is even + `lagariasBound 1`                                                          |
| open/chain-rh-lagarias-2-normalized-monotonicity.lean          | Chain A [2/4 → RH Lagarias]            | Normalized Lagarias RHS `(H_k + exp(H_k)log(H_k))/k` monotonicity                                                                |
| open/chain-rh-lagarias-3-odd-and-squarefree.lean               | Chain A [3/4 → RH Lagarias]            | Choie–Lichiardopol–Moree–Solé (2007): Lagarias holds for all odd & squarefree `n`                                                |
| open/chain-rh-lagarias-4-even-superabundant-core.lean          | Chain A [4/4 → RH Lagarias]            | Open core: even non-squarefree superabundant `n > 5040` (`rh_lagarias_chain.lean`)                                               |
| open/chain-bsd-1-weierstrass-bijection.lean                    | Chain B [1/4 → BSD Congruent]          | Koblitz Prop. I.2: `isCongruentNumber n ↔ ∃ x y : ℚ, y ≠ 0 ∧ y² = x³ - n²x`                                                      |
| open/chain-bsd-2-fermat-noncongruent-1.lean                    | Chain B [2/4 → BSD Congruent]          | Fermat right-triangle theorem `¬ isCongruentNumber 1` (rank-0 BSD on `E_1`)                                                      |
| open/chain-bsd-3-heegner-monsky-primes.lean                    | Chain B [3/4 → BSD Congruent]          | Heegner (1952) & Monsky (1990): primes `p ≡ 5, 7 (mod 8)` are congruent (`ω=1`)                                                  |
| open/chain-bsd-4-congruent-semiprimes-567.lean                 | Chain B [4/4 → BSD Congruent]          | Open semiprime slice `pq ≡ 5, 6, 7 (mod 8)` (`ω=2`, `bsd_congruent_chain.lean`)                                                  |
| open/chain-rh-analytic-1-mertens-first-prime-log-bound.lean    | Chain C [1/4 → RH Analytic]            | Mertens' First Theorem (1874): `∃ C ≥ 0, ∀ N ≥ 2,                                                                                | ∑\_{p ≤ N} (log p)/p - log N | ≤ C` |
| open/chain-rh-analytic-2-mobius-harmonic-bound.lean            | Chain C [2/4 → RH Analytic]            | Möbius harmonic cancellation `(∑_{n ≤ N} μ(n)/n)^2 ≤ 1`                                                                          |
| open/chain-rh-analytic-3-pnt-mertens-little-o.lean             | Chain C [3/4 → RH Analytic]            | Landau (1899) PNT equivalent `M(N) = o(N)`                                                                                       |
| open/chain-rh-analytic-4-zero-free-strip-99-100.lean           | Chain C [4/4 → RH Analytic]            | Open zero-free strip `Re(s) > 0.99`: `M(N)^100 ≤ C · N^99` (`rh_analytic_chain.lean`)                                            |
| open/chain-pnp-circuit-1-de-morgan-parity-lower-bound.lean     | Track D [1/2 → Circuit Lower Bounds]   | Provable classical theorem (Schnorr 1974): De Morgan parity circuit size `s ≥ 2n - 1`                                            |
| open/chain-pnp-circuit-2-shannon-counting-bound.lean           | Track D [2/2 → Circuit Lower Bounds]   | Provable classical theorem (Shannon 1949): `∃ f`, `B_2` circuit size `s > 2^n / (4n)`                                            |
| open/chain-rh-meta-1-lagarias-pi1-rational-envelope.lean       | Track E [1/4 → Π₁⁰ RH Metamathematics] | Constructive rational Taylor/artanh envelope `lagariasBound n ↔ ∀ K ≥ 1, σ_ℚ(n) ≤ U_Lag(n, K)`                                   |
| open/chain-rh-meta-2-nonstandard-ultrapower-pi1.lean           | Track E [2/4 → Π₁⁰ RH Metamathematics] | Full `Δ₀` Łoś ultrapower theorem (`BoundedArithFormula`) & Robinson `Δ₀` overspill                                               |
| open/chain-rh-meta-3-godel-kleene-pi1-unprovability.lean       | Track E [3/4 → Π₁⁰ RH Metamathematics] | `Nat.Partrec.Code` Π₁⁰ compiler + Gödel–Turing RE unprovability + non-conservativity barrier                                     |
| open/chain-rh-meta-4-zfc-inaccessible-universe-reflection.lean | Track E [4/4 → Π₁⁰ RH Metamathematics] | Zermelo (1930): `Cardinal.IsInaccessible κ ↔ V_{κ.ord}` is an ω-standard ZFC Replacement universe                                |
| open/bidir-phil-efx-four-agents.lean                           | Philosophy [Distributive Justice]      | Bidirectional: complete EFX allocation existence for 4 strictly positive additive agents                                         |
| open/bidir-phil-efx-sub-three-quarters.lean                    | Philosophy [Child 0 → EFX 4 Agents]    | Bidirectional Accord v2 child: complete `(3/4)`-EFX existence for 4 strictly positive additive agents                            |
| open/bidir-phil-condorcet-winning-set-4.lean                   | Philosophy [Democratic Theory]         | Bidirectional: Condorcet dimension `4` vs `5` — winning set size `≤ 4` (post-Nov 2026 frontier)                                  |
| open/bidir-phil-condorcet-sub-four-alpha-51.lean               | Philosophy [Child 0 → Condorcet Dim 4] | Bidirectional Accord v2 child: `0.51`-approximate Condorcet winning set of size `≤ 4`                                            |
| open/bidir-phil-kuznetsov-topological-completeness.lean        | Philosophy [Philosophy of Logic]       | Bidirectional: Kuznetsov's Problem (1975) topological completeness of intermediate logics over IPC                               |
| open/bidir-phys-zauner-sic-povm.lean                           | Physics [Quantum Foundations / QBism]  | Bidirectional: Zauner's Conjecture (1999) universal SIC-POVM existence in `ℂ^d` for all `d ≥ 2`                                  |
| open/bidir-phys-zauner-sub-infinitely-many.lean                | Physics [Child 0 → Zauner SIC-POVM]    | Bidirectional Accord v2 child: Weak Zauner Conjecture — SIC-POVMs in infinitely many dimensions `d ≥ 2`                          |
| open/bidir-phys-kochen-specker-3d-lt31.lean                    | Physics [Quantum Contextuality]        | Bidirectional: minimum 3D Kochen–Specker system `≤ 30` rays (Conway–Kochen 31 optimality)                                        |
| open/bidir-phys-kochen-specker-3d-sub-le27.lean                | Physics [Child 0 → Kochen–Specker 3D]  | Bidirectional Accord v2 child: no 3D Kochen–Specker vector system with `≤ 27` rays                                               |
| open/bidir-phys-smale-6th-planar-6body.lean                    | Physics [Classical Mechanics]          | Bidirectional: Smale's 6th Problem finiteness of planar 6-body central configurations (`m_i > 0`)                                |
| open/bidir-phys-smale-6th-sub-five-equal-plus-one.lean         | Physics [Child 0 → Smale's 6th N=6]    | Bidirectional Accord v2 child: Smale's 6th finiteness on the `(1,1,1,1,1,μ)` positive-mass family                                |
| open/benchmark-rh-alpoge-v6.lean                               | Frontier Benchmark [Policy v6]         | Canonical Mathlib `RiemannHypothesis` (`lean4:v4.35.0`, `export-kernel` benchmark for Alpöge/Sernau proof; capped `<= 0.05 SOL`) |
