"""
significance.py — rigorous effect-size & equivalence audit for every company claim.

The omnibus chi-square is SIGNIFICANT in several windows, so "companies are indistinguishable"
is the wrong claim. The defensible claim is about EFFECT SIZE, requiring four statistical fixes:

  1. PROPER df*-SCALED COHEN (1988) THRESHOLDS. For a contingency table with df* = min(r-1, k-1),
     Cohen's Cramér's V benchmarks scale by 1/sqrt(df*):
       small = 0.10 / sqrt(df*),  medium = 0.30 / sqrt(df*),  large = 0.50 / sqrt(df*).
     For the 7x5 company x scheme table (df* = 4): small = 0.05, medium = 0.15, large = 0.25.
     For a 2x5 pairwise table (df* = 1):          small = 0.10, medium = 0.30, large = 0.50.
  2. RAW V vs. NULL-EXPECTED V (NO DOUBLE SUBTRACTION). Uncorrected raw_V is compared against the
     pure-noise floor null_expected_V = sqrt(df / (N * df*)). Bergsma (2013) bias-corrected V
     (corrected_V) ALREADY subtracts the null expectation from phi^2, so its null baseline is 0.000
     — never compare corrected_V against the uncorrected null_expected_V!
  3. PROBLEM-CLUSTERED BOOTSTRAP RESAMPLING. Because the same problem appears on multiple firms'
     top-200 lists (n = 1,400 unweighted firm-problem entries over M = 548 distinct problem clusters
     in the 'all' window), naive i.i.d. row resampling ignores cross-firm dependence. We group rows
     by problem/cluster ID and resample whole problem clusters with replacement.
  4. BENJAMINI-HOCHBERG FDR ON PAIRWISE COMPARISONS. All C(m, 2) pairwise firm contrasts are
     adjusted with BH-FDR (q-values) alongside problem-clustered bootstrap 95% CIs on corrected_V.

Usage:
  python significance.py [--window all] [--boot 4000] [--seed 12345] [--level scheme|family]
  python significance.py --self-test
"""
import argparse, csv, math, os
from collections import defaultdict
from itertools import combinations
import numpy as np
from scipy.stats import chi2_contingency, ncx2, chi2 as chi2dist
from statsmodels.stats.multitest import multipletests
from analyze import build_long, contingency, WINDOWS, HERE, _find


def cohen_thresholds(df_star: int) -> tuple[float, float, float]:
    """Cohen (1988) Cramér's V cutoffs (small, medium, large) scaled by 1 / sqrt(df*).

    For df* = 4 (7x5 scheme table): (0.05, 0.15, 0.25).
    For df* = 1 (2x5 pairwise table): (0.10, 0.30, 0.50).
    """
    d = math.sqrt(max(int(df_star), 1))
    return (0.1 / d, 0.3 / d, 0.5 / d)


def load_scheme_map():
    """surface family -> recursion scheme (fold / dp / relaxation / bisection); absent -> tail."""
    return {r["surface_family"]: r["scheme"] for r in csv.DictReader(open(_find("family_scheme_rule.csv")))}


def regroup(df, level):
    """Group firms over the 4 recursion schemes + tail (default) or the 20 macro surface families."""
    if level == "family":
        return df
    if "scheme" in df.columns:
        return df.assign(macro=df["scheme"])
    rule = load_scheme_map()
    return df.assign(macro=df["family"].map(lambda f: rule.get(f, "tail")))


def _stats(tab):
    """Drop all-zero rows/cols (a bootstrap sample may miss a category), then compute chi2 on the
    reduced table with its reduced dimensions used consistently for normalization."""
    tab = np.asarray(tab, float)
    tab = tab[tab.sum(1) > 0][:, tab.sum(0) > 0]
    n = tab.sum()
    r, k = tab.shape
    if r < 2 or k < 2 or n <= 1:
        return 0.0, 1.0, n, r, k
    with np.errstate(all="ignore"):
        stat, pval, _, _ = chi2_contingency(tab, correction=False)
    return float(stat), float(pval), n, r, k


def table_df_star(tab) -> int:
    _, _, _, r, k = _stats(tab)
    return max(min(r - 1, k - 1), 1)


def raw_V(tab):
    stat, _, n, r, k = _stats(tab)
    if n == 0 or r < 2 or k < 2:
        return 0.0
    return float(np.sqrt((stat / n) / max(min(r - 1, k - 1), 1)))


def corrected_V(tab):
    """Bergsma (2013) bias-corrected Cramer's V; null baseline is 0.000 (not null_expected_V)."""
    stat, _, n, r, k = _stats(tab)
    if n <= 1 or r < 2 or k < 2:
        return 0.0
    phi2 = stat / n
    phi2c = max(0.0, phi2 - (r - 1) * (k - 1) / (n - 1))
    rc = r - (r - 1) ** 2 / (n - 1)
    kc = k - (k - 1) ** 2 / (n - 1)
    denom = max(min(rc - 1, kc - 1), 1e-12)
    return float(np.sqrt(phi2c / denom))


def null_expected_V(tab):
    """Pure-noise floor E[raw_V] under independence — compare strictly against raw_V (never corrected_V)."""
    _, _, n, r, k = _stats(tab)
    if n == 0 or r < 2 or k < 2:
        return 0.0
    df = (r - 1) * (k - 1)
    return float(np.sqrt(df / (n * max(min(r - 1, k - 1), 1))))


def power_V(tab, V=None, alpha=0.05):
    _, _, n, r, k = _stats(tab)
    if n <= 1 or r < 2 or k < 2:
        return 0.0
    df_star = max(min(r - 1, k - 1), 1)
    if V is None:
        V = cohen_thresholds(df_star)[0]  # power at df*-scaled Cohen small threshold
    df = (r - 1) * (k - 1)
    lam = n * V * V * df_star
    return float(1 - ncx2.cdf(chi2dist.ppf(1 - alpha, df), df, lam))


def bootstrap_V_ci(rows, n_boot, rng, statfn):
    """Problem-clustered bias-corrected bootstrap 95% CI on Cramér's V.

    `rows` accepts either:
      - 3-tuples `(problem_id, company, macro)` (preferred): groups overlapping firm appearances by
        `problem_id` and resamples whole problem clusters with replacement, respecting paired
        cross-firm dependence when the same problem appears on multiple companies' lists.
      - 2-tuples `(company, macro)` (legacy fallback): treats each row as a singleton cluster.

    Because `corrected_V` is floored at 0, naive percentile intervals are biased upward near the
    null; we recenter resamples around the full-sample estimate `theta` and clip at 0.
    """
    if not rows:
        return 0.0, 0.0
    if len(rows[0]) == 3:
        norm_rows = [(str(pid), c, m) for pid, c, m in rows]
    else:
        norm_rows = [(f"_row_{i}", c, m) for i, (c, m) in enumerate(rows)]

    comps = sorted({c for _, c, _ in norm_rows})
    macs = sorted({m for _, _, m in norm_rows})
    ci = {c: i for i, c in enumerate(comps)}
    mi = {m: i for i, m in enumerate(macs)}
    shape = (len(comps), len(macs))

    by_pid = defaultdict(list)
    full = np.zeros(shape, dtype=float)
    for pid, c, m in norm_rows:
        c_i, m_i = ci[c], mi[m]
        by_pid[pid].append((c_i, m_i))
        full[c_i, m_i] += 1.0

    # Pre-encode each problem cluster as its cell-contribution matrix (sparse list of (c, m) pairs)
    cluster_keys = sorted(by_pid.keys())
    clusters = [by_pid[k] for k in cluster_keys]
    m_clusters = len(clusters)

    # Vectorize via cluster-level (M, R*K) incidence matrix for fast exact multinomial cluster draws
    inc = np.zeros((m_clusters, shape[0] * shape[1]), dtype=float)
    for idx, pairs in enumerate(clusters):
        for c_i, m_i in pairs:
            inc[idx, c_i * shape[1] + m_i] += 1.0

    theta = statfn(full)
    vals = np.empty(n_boot, dtype=float)
    for b in range(n_boot):
        draw = rng.integers(0, m_clusters, m_clusters)
        weights = np.bincount(draw, minlength=m_clusters).astype(float)
        tab = (weights @ inc).reshape(shape)
        vals[b] = statfn(tab)

    adj = vals - (vals.mean() - theta)
    return float(max(0.0, np.percentile(adj, 2.5))), float(max(0.0, np.percentile(adj, 97.5)))


def equiv_verdict(upper, df_star=4):
    small, medium, large = cohen_thresholds(df_star)
    if upper < small:
        return (
            f"EQUIVALENCE established (df*={df_star}): upper 95% CI ({upper:.3f}) < "
            f"small ({small:.3f}) -> effect is NEGLIGIBLE"
        )
    if upper < medium:
        return (
            f"bounded SMALL (df*={df_star}): upper 95% CI ({upper:.3f}) < "
            f"medium ({medium:.3f}) (excludes a medium effect; small cutoff={small:.3f})"
        )
    if upper < large:
        return (
            f"bounded MEDIUM (df*={df_star}): upper 95% CI ({upper:.3f}) < "
            f"large ({large:.3f}) (does NOT exclude medium={medium:.3f})"
        )
    return f"NOT bounded medium (df*={df_star}): upper 95% CI ({upper:.3f}) >= large ({large:.3f})"


def magnitude(v, df_star=4):
    """df*-scaled Cohen (1988) magnitude bucket for a Cramér's V point estimate."""
    small, medium, large = cohen_thresholds(df_star)
    if v < small:
        return "negligible"
    if v < medium:
        return "small"
    if v < large:
        return "medium"
    return "large"


def pair_verdict(point, lo, q_val, df_star=1, alpha=0.05):
    """A pair DIFFERS only if BH-FDR q < alpha AND corrected_V > 0 AND cluster CI lower bound > 0."""
    if q_val < alpha and point > 0 and lo > 0:
        return f"DIFFER ({magnitude(point, df_star)}, q={q_val:.4f})"
    if q_val < alpha and point > 0:
        return f"marginal ({magnitude(point, df_star)}, q={q_val:.4f}, CI touches 0)"
    return f"indistinguishable (q={q_val:.4f})"


def rows_of(df, window, companies=None):
    sub = df[df.window == window]
    if companies is not None:
        sub = sub[sub.company.isin(companies)]
    id_col = "num" if "num" in sub.columns else "cluster_id"
    return list(zip(sub[id_col].astype(str), sub.company, sub.macro))


def viable(df, window, floor):
    sub = df[df.window == window]
    id_col = "num" if "num" in sub.columns else "cluster_id"
    sizes = sub.groupby("company")[id_col].nunique()
    return sizes[sizes >= floor].index.tolist(), dict(sizes[sizes < floor])


def bh_fdr_pairwise(df, window, keep, n_boot, rng):
    """Compute all pairwise firm contrasts with problem-clustered CIs, raw V vs null V, and BH-FDR q."""
    raw_res = []
    pvals = []
    for a, b in combinations(keep, 2):
        rows = rows_of(df, window, [a, b])
        tab = contingency(df[(df.window == window) & (df.company.isin([a, b]))]).values
        _, pval, _, _, _ = _stats(tab)
        df_s = table_df_star(tab)
        rv = raw_V(tab)
        nv = null_expected_V(tab)
        cv = corrected_V(tab)
        lo, hi = bootstrap_V_ci(rows, max(n_boot // 2, 1000), rng, corrected_V)
        raw_res.append(dict(a=a, b=b, raw_v=rv, null_v=nv, corr_v=cv, lo=lo, hi=hi, p=pval, df_star=df_s))
        pvals.append(pval)
    if pvals:
        _, qvals, _, _ = multipletests(pvals, method="fdr_bh")
        for r, q in zip(raw_res, qvals):
            r["q"] = float(q)
    return raw_res


def run_self_test():
    """Deterministic unit tests verifying statistical fixes and sample.csv consistency."""
    # 1. df*-scaled Cohen (1988) thresholds
    s4, m4, l4 = cohen_thresholds(4)
    assert math.isclose(s4, 0.05) and math.isclose(m4, 0.15) and math.isclose(l4, 0.25), (s4, m4, l4)
    s1, m1, l1 = cohen_thresholds(1)
    assert math.isclose(s1, 0.10) and math.isclose(m1, 0.30) and math.isclose(l1, 0.50), (s1, m1, l1)
    assert magnitude(0.091, df_star=4) == "small"
    assert magnitude(0.091, df_star=1) == "negligible"
    assert "bounded SMALL" in equiv_verdict(0.124, df_star=4)
    assert "bounded MEDIUM" in equiv_verdict(0.180, df_star=4)

    # 2. Raw V vs null_expected_V comparison (no double subtraction)
    df = regroup(build_long("count"), "scheme")
    keep, _ = viable(df, "all", 40)
    tab = contingency(df[(df.window == "all") & (df.company.isin(keep))]).values
    rv, cv, nv = raw_V(tab), corrected_V(tab), null_expected_V(tab)
    assert rv > nv, f"Expected rawV ({rv:.3f}) > nullV ({nv:.3f})"
    assert rv > cv, f"Expected rawV ({rv:.3f}) > Bergsma corrected_V ({cv:.3f})"
    assert abs(cv - 0.091) < 0.002, f"Expected all-window corrV ~ 0.091, got {cv:.4f}"

    # 3. Problem-clustered bootstrap respects paired problem overlap:
    #    When two firms share the EXACT same 100 problems (identical schemes), resampling whole
    #    problem clusters yields V == 0.0 in 100% of draws (CI = [0.0, 0.0]), whereas naive i.i.d.
    #    row resampling artificially breaks pairing and produces non-zero V draws!
    rng = np.random.default_rng(42)
    paired_rows = []
    schemes = ["fold", "dp", "relaxation", "bisection", "tail"]
    for i in range(100):
        sch = schemes[i % len(schemes)]
        paired_rows.append((f"P{i}", "firmA", sch))
        paired_rows.append((f"P{i}", "firmB", sch))
    lo_c, hi_c = bootstrap_V_ci(paired_rows, 500, rng, corrected_V)
    assert lo_c == 0.0 and hi_c == 0.0, f"Problem-clustered CI on identical shared sets must be [0,0], got [{lo_c},{hi_c}]"

    # 4. Pairwise BH-FDR adjustment monotonicity and exact Uber vs non-Uber separation on all window
    pw = bh_fdr_pairwise(df, "all", keep, 400, np.random.default_rng(12345))
    assert len(pw) == 21
    for r in pw:
        assert r["q"] >= r["p"] - 1e-12
    uber_sig = [r for r in pw if ("uber" in (r["a"], r["b"])) and r["q"] < 0.05]
    non_uber_sig = [r for r in pw if ("uber" not in (r["a"], r["b"])) and r["q"] < 0.05]
    assert len(uber_sig) == 6, f"Expected 6/6 Uber pairs BH-FDR sig, got {len(uber_sig)}"
    assert len(non_uber_sig) == 0, f"Expected 0/15 non-Uber pairs BH-FDR sig, got {len(non_uber_sig)}"

    # 5. sample.csv editorial reconciliation check (LC 270 -> bisection, LC 736 -> dp)
    from collections import Counter
    srows = list(csv.DictReader(open(_find("sample.csv"))))
    by_num = {r["num"]: r["scheme"] for r in srows}
    assert by_num["270"] == "bisection", f"LC 270 drift: {by_num['270']}"
    assert by_num["736"] == "dp", f"LC 736 drift: {by_num['736']}"
    assert Counter(r["scheme"] for r in srows) == {"fold": 27, "dp": 25, "relaxation": 11, "bisection": 8, "tail": 29}

    # 6. Hardened proofs/gate.csv counts check (45 conforming, 11 bare-rfl, 13 non-rfl helper = 69)
    gate_path = os.path.join(HERE, "..", "proofs", "gate.csv")
    if os.path.exists(gate_path):
        grows = list(csv.DictReader(open(gate_path)))
        assert len(grows) == 69, f"Expected 69 gate rows, got {len(grows)}"
        n_pass = sum(1 for r in grows if r["pass"] == "True")
        n_rfl = sum(1 for r in grows if "bare definitional rfl" in r["reasons"])
        n_nopred = sum(1 for r in grows if "explicit scheme predicate" in r["reasons"])
        assert n_pass == 45 and n_rfl == 11 and n_nopred == 24, (n_pass, n_rfl, n_nopred)

    print("PASS: all 6 significance.py statistical, sample.csv & hardened gate.csv regression tests passed!")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--window", default="all")
    ap.add_argument("--boot", type=int, default=4000)
    ap.add_argument("--floor", type=int, default=40)
    ap.add_argument("--seed", type=int, default=12345)
    ap.add_argument("--level", choices=["scheme", "family"], default="scheme",
                    help="group firms over the four recursion schemes +tail (default, the headline) "
                         "or the twenty surface families (finer, more conservative)")
    ap.add_argument("--self-test", action="store_true",
                    help="run deterministic regression checks for df*-scaled Cohen cutoffs, rawV vs nullV, BH-FDR, and problem-clustered bootstrap")
    args = ap.parse_args()
    if args.self_test:
        run_self_test()
        return

    rng = np.random.default_rng(args.seed)
    df = regroup(build_long("count"), args.level)

    print("=" * 94)
    print(f"OMNIBUS effect size per window  (grouping: {args.level}; problem-clustered bootstrap CIs)")
    print("  NOTE: Compare rawV directly against nullV (pure-noise floor). Bergsma corrV ALREADY")
    print("  subtracts null bias (its null baseline is 0.000 — never compare corrV against nullV).")
    print("  Cohen (1988) thresholds scale by 1/sqrt(df*): for df*=4, small=0.05 / med=0.15 / large=0.25.")
    print("=" * 94)
    hdr = (
        f"{'window':>20} {'N':>5} {'M_cl':>4} {'df*':>3} "
        f"{'rawV':>6} {'nullV':>6} {'raw>n?':>6} {'corrV':>6} {'cluster 95% CI':>16} {'pow(sm)':>7}"
    )
    print(hdr)
    for w in WINDOWS:
        keep, _ = viable(df, w, args.floor)
        if len(keep) < 2:
            continue
        rows = rows_of(df, w, keep)
        n_clusters = len({pid for pid, _, _ in rows})
        tab = contingency(df[(df.window == w) & (df.company.isin(keep))]).values
        df_s = table_df_star(tab)
        rv, cv, nv = raw_V(tab), corrected_V(tab), null_expected_V(tab)
        lo, hi = bootstrap_V_ci(rows, args.boot, rng, corrected_V)
        above = "YES" if rv > nv else "no"
        print(
            f"{w:>20} {int(tab.sum()):>5} {n_clusters:>4} {df_s:>3} "
            f"{rv:>6.3f} {nv:>6.3f} {above:>6} {cv:>6.3f} [{lo:.3f},{hi:.3f}]  {power_V(tab):>6.2f}"
        )

    keep, dropped = viable(df, args.window, args.floor)
    rows = rows_of(df, args.window, keep)
    tab_f = contingency(df[(df.window == args.window) & (df.company.isin(keep))]).values
    df_sf = table_df_star(tab_f)
    sm, med, lg = cohen_thresholds(df_sf)
    lo, hi = bootstrap_V_ci(rows, args.boot, rng, corrected_V)
    print("\n" + "=" * 94)
    print(f"EQUIVALENCE VERDICT  (window={args.window}, companies={keep}, df*={df_sf}, Cohen s/m/l={sm:.3f}/{med:.3f}/{lg:.3f})")
    print("=" * 94)
    print(f"  raw V = {raw_V(tab_f):.3f} vs null-expected V = {null_expected_V(tab_f):.3f}  (Bergsma bias-corrected V = {corrected_V(tab_f):.3f}, null baseline = 0.000)")
    print(f"  problem-clustered 95% CI on corrected V = [{lo:.3f}, {hi:.3f}]  ({magnitude(corrected_V(tab_f), df_sf)})")
    print(f"  {equiv_verdict(hi, df_sf)}")
    if dropped:
        print(f"  excluded (< {args.floor} problems, underpowered): {dropped}")

    print("\n" + "=" * 94)
    print(f"PAIRWISE effect sizes  (window={args.window}; df*=1 Cohen s/m/l=0.10/0.30/0.50; BH-FDR q-values)")
    print("=" * 94)
    res = bh_fdr_pairwise(df, args.window, keep, args.boot, rng)
    for r in sorted(res, key=lambda x: (x["q"], -x["corr_v"])):
        verdict = pair_verdict(r["corr_v"], r["lo"], r["q"], df_star=r["df_star"])
        print(
            f"  {r['a']:>10} vs {r['b']:<10} rawV={r['raw_v']:.3f} (null={r['null_v']:.3f}) "
            f"corrV={r['corr_v']:.3f} CI=[{r['lo']:.3f},{r['hi']:.3f}] p={r['p']:.4f} q={r['q']:.4f}  [{verdict}]"
        )


if __name__ == "__main__":
    main()
