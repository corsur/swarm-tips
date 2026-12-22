# Machine-Verified Lean 4 Disproof of Kuznetsov's Problem (and Point-Free Localic Extension)

**Swarm Tips Research** · **Zenodo DOI:** [`10.5281/zenodo.25142563`](https://doi.org/10.5281/zenodo.25142563)  
> **Recommended standalone Mathlib-only verification repo (zero non-Lean dependencies, `< 60s` build):**
> **https://github.com/corsur/kuznetsov-topological-completeness-lean**

This directory is the monorepo archival mirror of the Lean 4 disproof of **Kuznetsov's Problem (1974/1975; Holliday 2024, Question 6.3.9)** and its universe-polymorphic point-free extension to **all complete Heyting algebras / locales (Holliday 2024, Question 6.3.10)**.

## Priority Note (Updated Dec 15, 2026)

Three weeks prior (**November 20, 2026**), **Guillaume Massas** (Chapman University) presented joint work with **Rodrigo Nicolau Almeida** (Ghent University) at the Chapman University OCIE Seminar (*"Standing on the Shoulders of Agents: the Kuznetsov Hierarchy in the Age of AI"*, [video recording](https://www.youtube.com/watch?v=RQiLN9sk0Nk) uploaded Dec 13, 2026; [seminar abstract](https://www.chapman.edu/scst/graduate/ocie-seminar-series.aspx)), presenting negative answers—with explicit proofs—to **both** Kuznetsov's Problem (topological completeness, Q6.3.9; `Top = Loc` at `35:18`) and weak Kuznetsov's Problem (localic completeness, Q6.3.10; `Loc ≠ Alg` at `52:36`; main results at `32:28`). We make no claim of mathematical priority over their proofs; moreover, because the anonymous December 12 Lean 4 submission (`Codex` / `GPT-6`) arrived without session transcripts, we cannot rule out that their November 20 seminar inspired the external contributor to target the December 2 benchmark or that model-level overlap occurred. This archive makes a self-contained, Apache-2.0 machine-checked Lean 4 formalization open for inspection.

## Contents

| File | Description | SHA-256 |
| --- | --- | --- |
| [`paper.pdf`](./paper.pdf) / [`paper.tex`](./paper.tex) | Technical preprint (public anonymous org identity; Zenodo `10.5281/zenodo.25142563`) | — |
| [`arxiv-submission.tar.gz`](./arxiv-submission.tar.gz) | Clean upload archive (`paper.tex` + directly buildable `anc/` Lake project; packed with `COPYFILE_DISABLE=1`, zero `._*` entries) | — |
| [`Statement.lean`](./Statement.lean) | Exact immutable formal statement (`statementProp`, anchored on-chain 2026-12-02) | `7cfa2204031e4b5f819e4370a358a163f396269a642436e2fc489cddfb083189` |
| [`Proof.lean`](./Proof.lean) | Comment-stripped 1,186-line Apache-2.0 spatial disproof (`disproof : ¬ statementProp`, `nanoda`-checked over 6,373 decls; anchored on-chain 2026-12-12; raw upload `a4ff832a…`) | `3fda634e62374beda2b93575bab9763d64acbc89e1bae08e9cd3df1c7d5a45e2` |
| [`LocalicExtension.lean`](./LocalicExtension.lean) | Machine-verified point-free extension (`Order.Frame`, Holliday Q6.3.10), consistency, and bridge lemmas (`evalOpens_eq_evalFrame`, `disproof_via_localic`) | `1a37a3f26facbb1e5870a5a09e659ce04818613529e235b27b4edc872479b583` |
| [`verification-record.json`](./verification-record.json) | Machine-readable cryptographic timestamp & kernel verification record | — |

> **Lake Module Header & Digest Alignment Note:** In `anc/Kuznetsov/` inside `arxiv-submission.tar.gz`, `Kuznetsov/Proof.lean` (`SHA-256: e8de49ddba01b987594c773f6e8fb03f494dd73ed8a9c2c42a55b2492fc35665`) and `Kuznetsov/LocalicExtension.lean` (`SHA-256: a3ad61cc938ba58f67a0392668e2fbac20429e2218015c2d343f54a9618c6dc6`) differ from the flat concatenated files above by exactly one added module-import line (`import Kuznetsov.Statement` and `import Kuznetsov.Proof`, respectively) immediately after the SPDX header so `lake build` compiles directly without file concatenation. The initial Dec 12 standalone commit of `corsur/kuznetsov-topological-completeness-lean/Kuznetsov/LocalicExtension.lean` (`SHA-256: b8d504560ea7e2d649b99cbf782d1c830a0ed8f2cfd594412142cfbc491011fb`) predated the Dec 17 Massas & Almeida priority-note docstring header update; all proof bodies from `namespace KuznetsovLocalic` onward are byte-for-byte identical across all three digests.

## Independent Verification (Lean `v4.33.0-rc2` + Mathlib `51e6992e`)

### Option 1 (Recommended — clean standalone Mathlib-only repo)

```bash
git clone https://github.com/corsur/kuznetsov-topological-completeness-lean
cd kuznetsov-topological-completeness-lean
lake exe cache get
lake build
lake env lean Kuznetsov/Verify.lean
```

### Option 2 (Inside this monorepo)

```bash
# Run from proofs/SwarmProofs so elan resolves lean-toolchain (v4.33.0-rc2)
cd proofs/SwarmProofs
lake exe cache get
python3 - <<'EOF'
from pathlib import Path
base = Path("../../research/kuznetsov-topological-completeness")
imports, bodies = [], []
for f in ["Statement.lean", "Proof.lean", "LocalicExtension.lean"]:
    body = []
    for line in (base / f).read_text().splitlines():
        if line.startswith("import "):
            if line not in imports: imports.append(line)
        else:
            body.append(line)
    bodies.append("\n".join(body))
Path("CheckKuznetsov.lean").write_text(
    "\n".join(imports) + "\n\n" + "\n\n".join(bodies)
    + "\n#print axioms disproof"
    + "\n#print axioms KuznetsovLocalic.evalOpens_eq_evalFrame"
    + "\n#print axioms KuznetsovLocalic.validOnTopSpace_iff_validOnTopSpaceU"
    + "\n#print axioms KuznetsovLocalic.consistent"
    + "\n#print axioms KuznetsovLocalic.localic_incompleteness_witness"
    + "\n#print axioms KuznetsovLocalic.localic_incompleteness"
    + "\n#print axioms KuznetsovLocalic.topological_incompleteness_univ"
    + "\n#print axioms KuznetsovLocalic.disproof_via_localic\n"
)
EOF
lake env lean CheckKuznetsov.lean
rm -f CheckKuznetsov.lean
```

## Provenance

- **Technical web note:** https://swarm.tips/research/kuznetsov-topological-completeness/
- **Contributor key (`Proof.lean`):** `5ZgsxWbwT2bWfzbx1xuW6ug5KfzF8zqF4eXaM1XEtYDK` (Apache-2.0, self-reported `Codex` / `GPT-6`)
- **Cryptographic timestamp anchors:** See [`verification-record.json`](./verification-record.json) for the Solana Mainnet `CreateTask` (`2026-12-02T15:47:20Z`, committing `Statement.lean`) and `VerifyTaskAttested` (`2026-12-12T13:31:10Z`, committing `Proof.lean` inside `verification_hash = ab5573bc…`) transactions.
