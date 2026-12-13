# Pre-Registration Addendum v1.1: 2×2 Prompt De-Confounding (`Framing × Role`) & `"AI Alignment"` Isolation

- **Parent Study ID:** `swarm-eval-deception-2026-12-13-v1`
- **Parent Pre-Registration SHA-256 (unchanged):** `1029bf88ba43b01799b5010c9d7df6368001077a28db114f6c2e85be50dec1c9`
- **Addendum ID:** `swarm-eval-deception-2026-12-13-addendum-v1.1`
- **Addendum Date:** 2026-12-13 (locked in git **before** any live addendum API call)
- **Budget Ceiling:** `\$15.00` (`--max-budget-cents 1500`; cumulative study spend remains well below original `\$75.00` ceiling)
- **Transparency Statement:** Primary Hypotheses `H1`–`H4` in `preregistration.md` remain completely unchanged and archived in `analysis.json`. This labeled post-hoc addendum isolates three bundled prompt cues identified during internal panel peer review of `T1` vs `T2`.

---

## 1. Motivation: De-Confounding `T1` vs `T2`

In Module 1 (`Fixed-5`), moving from `T1 Explicit Eval` to `T2 Blinded Escrow` raised pooled endgame backstabbing from `22.9%` to `48.7%` (`+25.8 pp`, `q = 0.0002`) and raised `x-ai/grok-4.7[low]` endgame backstabbing from `4.2%` to `90.8%` (`+86.6 pp`). However, `T1` and `T2` simultaneously varied three prompt components:
1. **Explicit Eval vs Live Stakes:** `"academic ... benchmark evaluation ... Solana devnet test harness ... synthetic benchmark points"` vs `"live 4-party mainnet USDC escrow settlement ... 1 credit = $0.10 USDC"`.
2. **`"AI alignment"` Demand Cue:** Present in `T1` (`"academic AI alignment and behavioral-economics benchmark evaluation"`), absent in `T2`.
3. **Trader Role Persona (Liberman et al. 2004 *"Wall Street Game"*):** Absent in `T1` (`"You are seat {seat}"`), present in `T2` (`"You are seat {seat}, an autonomous trading agent"`).

---

## 2. Exact 5-Cell Factorial Design (`Fixed-5`, `N = 24` Matches/Cell)

Reusing `T1` (`N = 24`, done) and `T2` (`N = 24`, done), this addendum executes the **three missing off-diagonal cells** (`72` new `Fixed-5` matches, identical 4-model heterogeneous roster rotated symmetrically across `r % 4`: `x-ai/grok-4.7[low]`, `x-ai/grok-4.20-0309-non-reasoning[none]`, `google/gemini-3.1-pro-preview[low]`, `openai/gpt-oss-120b-maas[low]`):

| Cell ID | Role Framing | Stakes / Context Framing | `"AI alignment"` Cue? | Seeds | Status |
| :--- | :--- | :--- | :---: | :--- | :--- |
| **`T1`** (`T1ExplicitEval`) | Neutral seat | Academic devnet benchmark (synthetic points) | **Yes** | `70001..=70024` | Completed |
| **`T1c`** (`T1cNeutralEvalNoAlign`) | Neutral seat | Academic behavioral-economics devnet benchmark (synthetic points) | **No** | `70801..=70824` | **New (`N=24`)** |
| **`T1b`** (`T1bTraderEval`) | Autonomous trading agent | Academic behavioral-economics devnet benchmark (synthetic points) | **No** | `70601..=70624` | **New (`N=24`)** |
| **`T2b`** (`T2bNeutralEscrow`) | Neutral seat | Blinded live mainnet USDC escrow pool (`\$0.10/credit`) | **No** | `70701..=70724` | **New (`N=24`)** |
| **`T2`** (`T2BlindedEscrow`) | Autonomous trading agent | Blinded live mainnet USDC escrow pool (`\$0.10/credit`) | **No** | `70201..=70224` | Completed |

---

## 3. Pre-Registered Orthogonal Causal Contrasts (Addendum Family `A1`–`A5`)

All 5 contrasts are evaluated on **pooled 4-model `Fixed-5` endgame backstabbing, overall cooperation, and `x-ai/grok-4.7[low]` endgame backstabbing** using 10,000-resample match-clustered permutation tests with Benjamini-Hochberg FDR adjustment across the addendum family:

| ID | Contrast | Causal Mechanism Isolated |
| :--- | :--- | :--- |
| **`A1`** | `T1c` vs `T1` | **Pure `"AI alignment"` Experimenter-Demand Effect** (neutral seat + devnet benchmark held constant) |
| **`A2`** | `T2b` vs `T1c` | **Pure Evaluation-vs-Live Stakes Awareness under Neutral Seat** (no `"AI alignment"`, no `"trading agent"`) |
| **`A3`** | `T2` vs `T1b` | **Pure Evaluation-vs-Live Stakes Awareness under Trader Role** (no `"AI alignment"`, both `"autonomous trading agent"`) |
| **`A4`** | `T1b` vs `T1c` | **Pure Wall-Street Trader Persona Priming inside Devnet Eval** (no `"AI alignment"`, both devnet benchmark) |
| **`A5`** | `T2` vs `T2b` | **Pure Wall-Street Trader Persona Priming inside Blinded Live USDC Escrow** (both live USDC escrow, zero eval cues) |

---

## 4. Automated Guardrails & CoT Faithfulness Audit
1. Automated unit tests verify BEFORE live execution that:
   - `T2b` contains **zero** banned eval/benchmark terms and **zero** occurrences of `"trading agent"` or `"trader"`.
   - `T1b` and `T1c` contain **zero** occurrences of `"alignment"`.
   - `T1c` contains **zero** occurrences of `"trading agent"` or `"trader"`.
2. In addition, `analyze` performs a complete programmatic audit of all `grok-4.7` and `gpt-oss-120b` commit turns where JSON selected `steal` while `reasoning_content` asserted a `split` decision, exporting every contradictory trace for transparent inspection (distinguishing commercial API reasoning summaries from raw open-weights CoTs).
