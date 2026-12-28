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

Continuous-spacetime PDE regularity for 3D Navier–Stokes (currently paused pending external blowup review) and the general Rational Hodge Conjecture for dimension `g ≥ 6` (which awaits canonical singular cohomology and algebraic cycle class maps in Mathlib — note that abelian fourfolds were resolved by Markman in 2025/2026) remain deferred so no technicality-proof can drain a bounty. By contrast, discrete/algebraic formulations that ARE faithfully stateable directly in Mathlib — including 4D `SU(2)` Wilson lattice Yang–Mills mass gap, explicit `B₂`/`U₂` Boolean circuit lower bounds for 3-Colorability, BSD congruent numbers (`ω = 3, 4`), Beyond-NLTS Quantum PCP circuit depth, and the Planar Jacobian Conjecture (`n = 2`, open after Alpöge's July 2026 disproof of `n ≥ 3`) — live in the canonical Open Coalition Sublemma DAG (`tests/fixtures/lean/catalog/sublemma-dag.json`) with machine-checked zero-`sorry` reduction proofs in `proofs/millennium-chains/`.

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
| open/bidir-phys-smale-6th-sub-four-equal-plus-two.lean         | Physics [L1 → Smale's 6th N=6]         | Bidirectional Accord v2 L1: Smale's 6th finiteness on `(1,1,1,1,μ₁,μ₂)` positive-mass family                                     |
| open/bidir-phil-efx-sub-seven-eighths.lean                     | Philosophy [L1 → EFX 4 Agents]         | Bidirectional Accord v2 L1: complete `(7/8)`-EFX existence for 4 additive agents                                                 |
| open/bidir-phil-condorcet-sub-four-alpha-505.lean              | Philosophy [L1 → Condorcet Dim 4]      | Bidirectional Accord v2 L1: `0.505`-approximate Condorcet winning set of size `≤ 4`                                              |
| open/bidir-phys-kochen-specker-3d-sub-le25.lean                | Physics [L2 → Kochen–Specker 3D]       | Bidirectional Accord v2 L2: no 3D Kochen–Specker vector system with `≤ 25` rays (above Nov 2026 `≥ 25` bound)                    |
| open/bidir-phys-zauner-sub-infinitely-many-primes.lean         | Physics [L1 → Zauner SIC-POVM]         | Bidirectional Accord v2 L1: SIC-POVMs in infinitely many prime dimensions `p`                                                    |
| open/open-bsd-congruent-four-primes-567.lean                   | Millennium BSD [L1 → ω=4]              | Universal 4-prime congruent-number slice `p·q·r·s ≡ 5, 6, 7 (mod 8)`                                                             |
| open/open-bsd-congruent-three-primes-mod8-5.lean               | Millennium BSD [Part 1/3 → ω=3]        | Exact conjunctive mod-8 residue-5 slice of `ω = 3` BSD congruent numbers                                                         |
| open/open-bsd-congruent-three-primes-mod8-6.lean               | Millennium BSD [Part 2/3 → ω=3]        | Exact conjunctive mod-8 residue-6 slice (`2·q·r ≡ 6 mod 8`) of `ω = 3` BSD congruent numbers                                     |
| open/open-bsd-congruent-three-primes-mod8-7.lean               | Millennium BSD [Part 3/3 → ω=3]        | Exact conjunctive mod-8 residue-7 slice of `ω = 3` BSD congruent numbers                                                         |
| open/open-pnp-3col-b2-5n.lean                                  | Millennium P vs NP [L1 → B₂ 5n]        | Intermediate `≥ 5n` `B₂` Boolean circuit lower bound for 3-Colorability                                                          |
| open/open-pnp-3col-u2-7n.lean                                  | Millennium P vs NP [L1 → U₂ 7n]        | Intermediate `≥ 7n` `U₂` De Morgan Boolean circuit lower bound for 3-Colorability                                                |
| open/open-ym-su2-uniform-mass-gap.lean                         | Millennium Yang–Mills [Parent]         | 4D `SU(2)` Wilson lattice uniform mass gap across all `β > 0` and `L ≥ 4` (exact Haar probability measure)                       |
| open/open-ym-sub-su2-weak-coupling-gap.lean                    | Millennium Yang–Mills [L1 → β ≥ 4]     | Weak-coupling (`β ≥ 4`) uniform mass gap on 4D `SU(2)` Wilson lattice                                                            |
| open/open-ym-sub-su2-beta10-uniform-gap.lean                   | Millennium Yang–Mills [L2 → β = 10]    | Fixed weak-coupling (`β = 10`) uniform mass gap on 4D `SU(2)` Wilson lattice                                                     |
| open/open-qpcp-sqrt-depth-nlts.lean                            | Quantum PCP [Parent → Ω(√n)]           | Polynomial `Ω(√n)` low-energy circuit depth for frustration-free `q`-local Hamiltonians                                          |
| open/open-qpcp-superlog-depth-nlts.lean                        | Quantum PCP [L1 → Ω(log² n)]           | Super-logarithmic `Ω((log n)²)` low-energy circuit depth breaking the `2^d` light-cone barrier                                   |
| open/open-alggeom-planar-jacobian.lean                         | Algebraic Geometry [Parent, n = 2]     | Bidirectional Planar Jacobian Conjecture (`n = 2`, Keller 1939; open post-Jul 2026 disproof of `n ≥ 3`)                          |
| open/open-alggeom-planar-jacobian-deg200.lean                  | Algebraic Geometry [L1 → deg ≤ 200]    | Bidirectional normalized unit-Jacobian planar polynomial maps of degree `≤ 200`                                                  |
| open/open-alggeom-planar-jacobian-deg150.lean                  | Algebraic Geometry [L2 → deg ≤ 150]    | Bidirectional normalized unit-Jacobian planar polynomial maps of degree `≤ 150`                                                  |
| open/open-collatz-sub-no-nontrivial-cycles.lean                | Number Theory [Half 1/2 → Collatz]     | Exact conjunctive half: every periodic positive Collatz orbit reaches `1`                                                        |
| open/open-collatz-sub-all-orbits-bounded.lean                  | Number Theory [Half 2/2 → Collatz]     | Exact conjunctive half: every positive Collatz orbit is bounded                                                                  |
| open/open-twin-primes-sub-gap-le-6.lean                        | Number Theory [L1 → Twin Primes]       | Unconditional infinitely many prime pairs with gap `≤ 6` (below Dec 2026 `H₁ ≤ 168` record)                                      |
| open/open-twin-primes-sub-gap-le-12.lean                       | Number Theory [L2 → Gap ≤ 6]           | Unconditional infinitely many prime pairs with gap `≤ 12` (below Dec 2026 `H₁ ≤ 168` record)                                     |
| open/open-goldbach-sub-asymptotic.lean                         | Number Theory [L1 → Goldbach]          | Asymptotic binary Goldbach conjecture (`∃ N₀, ∀ even n ≥ N₀`)                                                                    |
