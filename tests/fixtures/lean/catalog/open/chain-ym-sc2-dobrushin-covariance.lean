-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A1 Blueprint [SC2 — Dobrushin–Föllmer Weighted Covariance Inequality]:
    Whenever the single-link Dobrushin interdependence matrix has row sums `≤ α < 1`, connected
    two-point covariances of bounded lattice observables (`|f|, |g| ≤ 1`) are bounded by the
    Neumann-series weighted oscillation bilinear form `∑_{e, e'} δ_e(f) · D_{e, e'} · δ_{e'}(g)`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YM_SC2_DobrushinCovariance
