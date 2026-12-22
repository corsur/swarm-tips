"""company_analysis.py — per-company solution-structure contingency & outlier analysis.

Runs cleanly in TWO modes:
  1. Full local raw-scrape mode (`data/raw/{company}__all.json` present): draws a seeded SAMPLE_N
     sample per company and intersects with Lean certificate headers under `proofs/Lproofs/Problems/`.
  2. Public-mirror ToS-compliant mode (default in git): uses the committed aggregated/anonymized
     company x scheme contingency dataset (`data/company_clusters_anonymized.csv` /
     `data/company_scheme_contingency.csv`, unweighted weight = 1.0, zero scraped problem IDs/ranks)
     to compute the exact 7x5 company x scheme contingency table, raw V vs null-expected V, Bergsma
     bias-corrected V, problem-clustered 95% CIs, df*-scaled Cohen magnitudes, and BH-FDR adjusted
     per-company-vs-pooled-rest outlier tests.

Usage: python company_analysis.py [--window all] [--boot 1000]
"""
import argparse, csv, glob, json, os, random, re
import numpy as np
from statsmodels.stats.multitest import multipletests
from analyze import build_long, contingency, _find
from significance import (
    _stats,
    bootstrap_V_ci,
    cohen_thresholds,
    corrected_V,
    magnitude,
    null_expected_V,
    raw_V,
    regroup,
    rows_of,
    table_df_star,
)

HERE = os.path.dirname(os.path.abspath(__file__))
COMPANIES = ["amazon", "apple", "bloomberg", "facebook", "google", "microsoft", "uber"]
SCHEMES = ["fold", "dp", "relaxation", "bisection"]
SAMPLE_N = 50
TARGET = 48
SEED = 20260616


def cert_schemes():
    """num -> proven scheme, parsed from each cert file's `scheme:` header."""
    out = {}
    for root in (
        os.path.join(HERE, "lproofs", "Lproofs", "Problems"),
        os.path.join(HERE, "..", "proofs", "Lproofs", "Problems"),
    ):
        for f in glob.glob(os.path.join(root, "**", "P*.lean"), recursive=True):
            m = re.search(r"P0*(\d+)_", os.path.basename(f))
            if not m:
                continue
            txt = open(f, encoding="utf-8").read()
            s = re.search(r"scheme:(\w+)", txt)
            if s:
                out[m.group(1)] = s.group(1)
    return out


def company_lists():
    out = {}
    for c in COMPANIES:
        for base in (os.path.join(HERE, "data", "raw"), os.path.join(HERE, "..", "data", "raw")):
            p = os.path.join(base, f"{c}__all.json")
            if os.path.exists(p):
                out[c] = [str(n) for n in json.load(open(p, encoding="utf-8"))["order"]]
                break
    return out if len(out) == len(COMPANIES) else None


def company_samples(lists):
    rng = random.Random(SEED)
    return {c: set(rng.sample(probs, min(SAMPLE_N, len(probs)))) for c, probs in lists.items()}


def run_anonymized_contingency(window="all", n_boot=1000):
    certs = cert_schemes()
    df = regroup(build_long("count"), "scheme")
    sub = df[df.window == window]
    present_companies = [c for c in COMPANIES if c in set(sub.company)]
    sub = sub[sub.company.isin(present_companies)]
    tab_df = contingency(sub)
    cols = SCHEMES + ["tail"]
    tab_df = tab_df.reindex(index=present_companies, columns=cols, fill_value=0.0)
    tab = tab_df.values

    print(f"=== company x scheme contingency (anonymized public mirror, window={window}, lean_certs={len(certs)}) ===")
    print("           " + "  ".join(f"{s:>10}" for s in cols) + f"  {'total':>7}")
    for i, c in enumerate(present_companies):
        print("  " + f"{c:10}" + "  ".join(f"{int(tab[i, j]):10d}" for j in range(len(cols))) + f"  {int(tab[i].sum()):7d}")

    df_s = table_df_star(tab)
    sm, med, lg = cohen_thresholds(df_s)
    rv, nv, cv = raw_V(tab), null_expected_V(tab), corrected_V(tab)
    rows = rows_of(df, window, present_companies)
    rng = np.random.default_rng(SEED)
    lo_all, hi_all = bootstrap_V_ci(rows, n_boot, rng, corrected_V)
    print(
        f"\n  omnibus (df*={df_s}, Cohen s/m/l={sm:.3f}/{med:.3f}/{lg:.3f}): "
        f"rawV={rv:.3f} vs nullV={nv:.3f} | corrV={cv:.3f} [{lo_all:.3f},{hi_all:.3f}] ({magnitude(cv, df_s)})"
    )

    print("\n  per-company vs pooled-rest (df*=1, problem-clustered 95% CI, BH-FDR q):")
    per_co = []
    pvals = []
    for i, c in enumerate(present_companies):
        row = tab[i]
        rest = tab.sum(0) - row
        pair = np.vstack([row, rest])
        _, pval, _, _, _ = _stats(pair)
        pr_rows = [(pid, c if cc == c else "rest", m) for pid, cc, m in rows]
        lo, hi = bootstrap_V_ci(pr_rows, n_boot, rng, corrected_V)
        per_co.append((c, raw_V(pair), null_expected_V(pair), corrected_V(pair), lo, hi, pval))
        pvals.append(pval)
    _, qvals, _, _ = multipletests(pvals, method="fdr_bh")
    for (c, rv_p, nv_p, cv_p, lo, hi, pval), qval in zip(per_co, qvals):
        verdict = (
            f"OUTLIER ({magnitude(cv_p, 1)})"
            if (qval < 0.05 and cv_p > 0 and lo > 0)
            else ("bounded<medium" if hi < 0.30 else "wide")
        )
        print(
            f"    {c:10} rawV={rv_p:.3f} (null={nv_p:.3f}) corrV={cv_p:.3f} "
            f"CI=[{lo:.3f},{hi:.3f}] p={pval:.4f} q={qval:.4f}  [{verdict}]"
        )


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--window", default="all")
    ap.add_argument("--boot", type=int, default=1000)
    args = ap.parse_args()

    lists = company_lists()
    if lists is None:
        run_anonymized_contingency(window=args.window, n_boot=args.boot)
        return

    certs = cert_schemes()
    samples = company_samples(lists)
    print(f"=== per-company proof-classified (sample {SAMPLE_N}, target >={TARGET}) ===")
    counts = {}
    for c in COMPANIES:
        cls = {n for n in samples[c] if n in certs}
        counts[c] = len(cls)
        gap = max(0, TARGET - len(cls))
        print(f"  {c:10} classified {len(cls):2d}/{len(samples[c])}   need +{gap}")

    from collections import Counter
    need = Counter()
    for c in COMPANIES:
        for n in samples[c]:
            if n not in certs:
                need[n] += 1
    ranked = sorted(need.items(), key=lambda kv: (-kv[1], int(kv[0])))
    print(f"\n=== grind list: {len(ranked)} distinct uncertified-in-sample (overlap-ranked) ===")
    print("  num(overlap):", " ".join(f"{n}({v})" for n, v in ranked[:40]))

    if min(counts.values()) < TARGET:
        print(f"\n[not yet powered] min classified = {min(counts.values())} < {TARGET}; keep certifying.")
        return

    rows = []
    tab = np.zeros((len(COMPANIES), len(SCHEMES) + 1))
    for i, c in enumerate(COMPANIES):
        for n in samples[c]:
            if n in certs:
                s = certs[n]
                j = SCHEMES.index(s) if s in SCHEMES else len(SCHEMES)
                tab[i, j] += 1
                rows.append((n, c, s if s in SCHEMES else "tail"))
    print("\n=== company x proven-scheme ===")
    print("           " + "  ".join(f"{s:>10}" for s in SCHEMES + ["tail"]))
    for i, c in enumerate(COMPANIES):
        print(f"  {c:10}" + "  ".join(f"{int(tab[i, j]):10d}" for j in range(len(SCHEMES) + 1)))
    print(f"\n  overall rawV={raw_V(tab):.3f} (null={null_expected_V(tab):.3f}) corrV={corrected_V(tab):.3f}")
    rng = np.random.default_rng(SEED)
    print("  per-company vs pooled-rest (problem-clustered 95% CI, BH-FDR q):")
    per_co, pvals = [], []
    for i, c in enumerate(COMPANIES):
        row = tab[i]
        rest = tab.sum(0) - row
        pair = np.vstack([row, rest])
        _, pval, _, _, _ = _stats(pair)
        pr_rows = [(pid, c if cc == c else "rest", m) for pid, cc, m in rows]
        lo, hi = bootstrap_V_ci(pr_rows, args.boot, rng, corrected_V)
        per_co.append((c, corrected_V(pair), lo, hi, pval))
        pvals.append(pval)
    _, qvals, _, _ = multipletests(pvals, method="fdr_bh")
    for (c, v, lo, hi, pval), qval in zip(per_co, qvals):
        verdict = "OUTLIER" if (qval < 0.05 and v > 0 and lo > 0) else ("bounded<0.3" if hi < 0.3 else "wide")
        print(f"    {c:10} corrV={v:.3f}  CI=[{lo:.3f},{hi:.3f}] p={pval:.4f} q={qval:.4f}  {verdict}")


if __name__ == "__main__":
    main()
