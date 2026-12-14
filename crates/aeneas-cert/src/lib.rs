#![no_std]
#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]
// Explicit `x < lo || x > hi` avoids pulling `RangeInclusive::contains` into Charon+Aeneas MIR.
#![allow(clippy::manual_range_contains)]

//! Pure `#![no_std]`, zero-dependency, Aeneas-clean dyadic-rational interval
//! arithmetic and 1D IVT + Krawczyk root-enclosure certificate checker.
//!
//! Every exported function operates exclusively on primitive integers, booleans,
//! fixed-size arrays, and `Dyadic`/`Interval` structs with explicit exponent bounds
//! (`MIN_EXP..=MAX_EXP`), outward rounding in `i128`, and checked arithmetic,
//! enabling deterministic `charon + aeneas` extraction to `proofs/SoftwareFV/Aeneas/AeneasCert.lean`.

/// Minimum representable dyadic exponent (`-60`).
pub const MIN_EXP: i32 = -60;
/// Maximum representable dyadic exponent (`60`).
pub const MAX_EXP: i32 = 60;
/// Maximum supported polynomial degree (`< 8`, matching `[Dyadic; 8]`).
pub const MAX_POLY_DEGREE: usize = 7;

/// Dyadic rational `m * 2^e` with `e` bounded to `[MIN_EXP, MAX_EXP]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dyadic {
    pub m: i64,
    pub e: i32,
}

/// Closed real interval `[lo, hi]` with dyadic rational endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval {
    pub lo: Dyadic,
    pub hi: Dyadic,
}

fn valid_exp(e: i32) -> bool {
    e >= MIN_EXP && e <= MAX_EXP
}

fn cmp_i128(a: i128, b: i128) -> i8 {
    if a < b {
        -1
    } else if a > b {
        1
    } else {
        0
    }
}

fn pow2_i128(shift: u32) -> Option<i128> {
    if shift > 126 {
        return None;
    }
    Some(1i128.wrapping_shl(shift))
}

fn div_pos_outward(num: i128, denom: i128, round_up: bool) -> Option<i128> {
    if denom <= 0 {
        return None;
    }
    let q = num.checked_div(denom)?;
    let r = num.checked_rem(denom)?;
    if round_up {
        if r > 0 {
            q.checked_add(1)
        } else {
            Some(q)
        }
    } else if r < 0 {
        q.checked_sub(1)
    } else {
        Some(q)
    }
}

fn div_pow2_outward(val: i128, shift: u32, round_up: bool) -> Option<i128> {
    if shift == 0 {
        return Some(val);
    }
    if val == 0 {
        return Some(0);
    }
    if shift == 127 && val == i128::MIN {
        return Some(-1);
    }
    if shift >= 127 {
        if val > 0 {
            return Some(if round_up { 1 } else { 0 });
        }
        return Some(if round_up { 0 } else { -1 });
    }
    let denom = pow2_i128(shift)?;
    div_pos_outward(val, denom, round_up)
}

fn pack_i128(val: i128, exp: i32, round_up: bool) -> Option<Dyadic> {
    if val == 0 {
        return Some(Dyadic { m: 0, e: 0 });
    }
    let mut v = val;
    let mut e = exp;
    if e < MIN_EXP {
        let drop = MIN_EXP.checked_sub(e)?;
        if drop > 127 {
            v = if v > 0 {
                if round_up {
                    1
                } else {
                    0
                }
            } else if round_up {
                0
            } else {
                -1
            };
        } else {
            v = div_pow2_outward(v, drop as u32, round_up)?;
        }
        e = MIN_EXP;
    } else if e > MAX_EXP {
        let lift = e.checked_sub(MAX_EXP)?;
        if lift > 63 {
            return None;
        }
        let factor = pow2_i128(lift as u32)?;
        v = v.checked_mul(factor)?;
        e = MAX_EXP;
    }
    shrink_to_i64(v, e, round_up)
}

fn shrink_to_i64(val: i128, exp: i32, round_up: bool) -> Option<Dyadic> {
    let min_i64 = i64::MIN as i128;
    let max_i64 = i64::MAX as i128;
    let mut v = val;
    let mut e = exp;
    let mut steps: u32 = 0;
    let mut ok = true;
    while ok && (v < min_i64 || v > max_i64) && steps < 66 {
        if e >= MAX_EXP {
            ok = false;
        } else {
            match div_pos_outward(v, 2, round_up) {
                Some(next_v) => {
                    v = next_v;
                    match e.checked_add(1) {
                        Some(next_e) => e = next_e,
                        None => ok = false,
                    }
                }
                None => ok = false,
            }
        }
        match steps.checked_add(1) {
            Some(next_s) => steps = next_s,
            None => ok = false,
        }
    }
    if !ok || v < min_i64 || v > max_i64 || !valid_exp(e) {
        return None;
    }
    if v == 0 {
        return Some(Dyadic { m: 0, e: 0 });
    }
    Some(Dyadic { m: v as i64, e })
}

/// Compares two dyadic rationals `a` and `b`, returning `Some(-1 | 0 | 1)`
/// or `None` on out-of-range exponent / overflow.
pub fn dyadic_cmp(a: Dyadic, b: Dyadic) -> Option<i8> {
    if !valid_exp(a.e) || !valid_exp(b.e) {
        return None;
    }
    if a.m == 0 && b.m == 0 {
        return Some(0);
    }
    if a.m >= 0 && b.m <= 0 {
        return Some(1);
    }
    if a.m <= 0 && b.m >= 0 {
        return Some(-1);
    }
    if a.e >= b.e {
        let diff = a.e.checked_sub(b.e)?;
        if diff >= 64 {
            return Some(if a.m > 0 { 1 } else { -1 });
        }
        let scale = pow2_i128(diff as u32)?;
        let lhs = (a.m as i128).checked_mul(scale)?;
        return Some(cmp_i128(lhs, b.m as i128));
    }
    let diff = b.e.checked_sub(a.e)?;
    if diff >= 64 {
        return Some(if b.m > 0 { -1 } else { 1 });
    }
    let scale = pow2_i128(diff as u32)?;
    let rhs = (b.m as i128).checked_mul(scale)?;
    Some(cmp_i128(a.m as i128, rhs))
}

fn dyadic_add_signed(a: Dyadic, b: Dyadic, neg_b: bool, round_up: bool) -> Option<Dyadic> {
    if !valid_exp(a.e) || !valid_exp(b.e) {
        return None;
    }
    let am = a.m as i128;
    let bm = if neg_b {
        0i128.checked_sub(b.m as i128)?
    } else {
        b.m as i128
    };
    if am == 0 && bm == 0 {
        return Some(Dyadic { m: 0, e: 0 });
    }
    if am == 0 {
        return pack_i128(bm, b.e, round_up);
    }
    if bm == 0 {
        return pack_i128(am, a.e, round_up);
    }
    let (hi_m, hi_e, lo_m, lo_e) = if a.e >= b.e {
        (am, a.e, bm, b.e)
    } else {
        (bm, b.e, am, a.e)
    };
    let diff = hi_e.checked_sub(lo_e)?;
    if diff <= 62 {
        let scale = pow2_i128(diff as u32)?;
        let sum = hi_m.checked_mul(scale)?.checked_add(lo_m)?;
        return pack_i128(sum, lo_e, round_up);
    }
    let target_e = hi_e.checked_sub(62)?;
    let drop = diff.checked_sub(62)?;
    let hi_scaled = hi_m.checked_mul(pow2_i128(62)?)?;
    let lo_rounded = div_pow2_outward(lo_m, drop as u32, round_up)?;
    let sum = hi_scaled.checked_add(lo_rounded)?;
    pack_i128(sum, target_e, round_up)
}

/// Outward-rounded lower bound of `a + b` (`res <= a + b`).
pub fn dyadic_add_lo(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_add_signed(a, b, false, false)
}

/// Outward-rounded upper bound of `a + b` (`res >= a + b`).
pub fn dyadic_add_hi(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_add_signed(a, b, false, true)
}

/// Outward-rounded lower bound of `a - b` (`res <= a - b`).
pub fn dyadic_sub_lo(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_add_signed(a, b, true, false)
}

/// Outward-rounded upper bound of `a - b` (`res >= a - b`).
pub fn dyadic_sub_hi(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_add_signed(a, b, true, true)
}

/// Exact negation `-a`, returning `None` on `i64::MIN` or invalid exponent.
pub fn dyadic_neg(a: Dyadic) -> Option<Dyadic> {
    if !valid_exp(a.e) {
        return None;
    }
    let m = 0i64.checked_sub(a.m)?;
    Some(Dyadic { m, e: a.e })
}

fn dyadic_mul_outward(a: Dyadic, b: Dyadic, round_up: bool) -> Option<Dyadic> {
    if !valid_exp(a.e) || !valid_exp(b.e) {
        return None;
    }
    let prod = (a.m as i128).checked_mul(b.m as i128)?;
    let exp = a.e.checked_add(b.e)?;
    pack_i128(prod, exp, round_up)
}

/// Outward-rounded lower bound of `a * b` (`res <= a * b`).
pub fn dyadic_mul_lo(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_mul_outward(a, b, false)
}

/// Outward-rounded upper bound of `a * b` (`res >= a * b`).
pub fn dyadic_mul_hi(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_mul_outward(a, b, true)
}

fn scale_div_numerator(mut num: i128) -> Option<(i128, i32)> {
    let limit = pow2_i128(124)?;
    let neg_limit = 0i128.checked_sub(limit)?;
    let mut shift: i32 = 0;
    let mut ok = true;
    while ok && num >= neg_limit && num <= limit && shift < 125 {
        match num.checked_mul(2) {
            Some(n2) => num = n2,
            None => ok = false,
        }
        match shift.checked_add(1) {
            Some(s2) => shift = s2,
            None => ok = false,
        }
    }
    if !ok {
        return None;
    }
    Some((num, shift))
}

fn dyadic_div_outward(a: Dyadic, b: Dyadic, round_up: bool) -> Option<Dyadic> {
    if !valid_exp(a.e) || !valid_exp(b.e) || b.m == 0 {
        return None;
    }
    if a.m == 0 {
        return Some(Dyadic { m: 0, e: 0 });
    }
    let raw_num = a.m as i128;
    let raw_denom = b.m as i128;
    let (norm_num, pos_denom) = if raw_denom < 0 {
        (0i128.checked_sub(raw_num)?, 0i128.checked_sub(raw_denom)?)
    } else {
        (raw_num, raw_denom)
    };
    let (scaled_num, shift) = scale_div_numerator(norm_num)?;
    let q = div_pos_outward(scaled_num, pos_denom, round_up)?;
    let res_exp = a.e.checked_sub(b.e)?.checked_sub(shift)?;
    pack_i128(q, res_exp, round_up)
}

/// Outward-rounded lower bound of `a / b` (`res <= a / b`), returning `None` if `b == 0`.
pub fn dyadic_div_lo(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_div_outward(a, b, false)
}

/// Outward-rounded upper bound of `a / b` (`res >= a / b`), returning `None` if `b == 0`.
pub fn dyadic_div_hi(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    dyadic_div_outward(a, b, true)
}

fn dyadic_min(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    if dyadic_cmp(a, b)? <= 0 {
        Some(a)
    } else {
        Some(b)
    }
}

fn dyadic_max(a: Dyadic, b: Dyadic) -> Option<Dyadic> {
    if dyadic_cmp(a, b)? >= 0 {
        Some(a)
    } else {
        Some(b)
    }
}

fn min4(a: Dyadic, b: Dyadic, c: Dyadic, d: Dyadic) -> Option<Dyadic> {
    let m1 = dyadic_min(a, b)?;
    let m2 = dyadic_min(c, d)?;
    dyadic_min(m1, m2)
}

fn max4(a: Dyadic, b: Dyadic, c: Dyadic, d: Dyadic) -> Option<Dyadic> {
    let m1 = dyadic_max(a, b)?;
    let m2 = dyadic_max(c, d)?;
    dyadic_max(m1, m2)
}

fn point_iv(d: Dyadic) -> Option<Interval> {
    if !valid_exp(d.e) {
        return None;
    }
    Some(Interval { lo: d, hi: d })
}

/// Checks whether `x` is a well-formed interval (`lo <= hi`) with valid exponents.
pub fn iv_is_valid(x: Interval) -> Option<bool> {
    let c = dyadic_cmp(x.lo, x.hi)?;
    Some(c <= 0)
}

/// Checks whether `inner` is contained in `outer` (`outer.lo <= inner.lo && inner.hi <= outer.hi`).
pub fn iv_contains(outer: Interval, inner: Interval) -> Option<bool> {
    if !iv_is_valid(outer)? || !iv_is_valid(inner)? {
        return Some(false);
    }
    let left = dyadic_cmp(outer.lo, inner.lo)?;
    let right = dyadic_cmp(inner.hi, outer.hi)?;
    Some(left <= 0 && right <= 0)
}

/// Checks whether `inner` is strictly inside `outer` (`outer.lo < inner.lo && inner.hi < outer.hi`).
pub fn iv_contains_strict(outer: Interval, inner: Interval) -> Option<bool> {
    if !iv_is_valid(outer)? || !iv_is_valid(inner)? {
        return Some(false);
    }
    let left = dyadic_cmp(outer.lo, inner.lo)?;
    let right = dyadic_cmp(inner.hi, outer.hi)?;
    Some(left < 0 && right < 0)
}

fn iv_contains_zero(x: Interval) -> Option<bool> {
    if !iv_is_valid(x)? {
        return None;
    }
    let zero = Dyadic { m: 0, e: 0 };
    let lo_le = dyadic_cmp(x.lo, zero)? <= 0;
    let hi_ge = dyadic_cmp(zero, x.hi)? <= 0;
    Some(lo_le && hi_ge)
}

/// Interval addition `[a.lo + b.lo, a.hi + b.hi]` with outward rounding.
pub fn iv_add(a: Interval, b: Interval) -> Option<Interval> {
    if !iv_is_valid(a)? || !iv_is_valid(b)? {
        return None;
    }
    let lo = dyadic_add_lo(a.lo, b.lo)?;
    let hi = dyadic_add_hi(a.hi, b.hi)?;
    Some(Interval { lo, hi })
}

/// Interval subtraction `[a.lo - b.hi, a.hi - b.lo]` with outward rounding.
pub fn iv_sub(a: Interval, b: Interval) -> Option<Interval> {
    if !iv_is_valid(a)? || !iv_is_valid(b)? {
        return None;
    }
    let lo = dyadic_sub_lo(a.lo, b.hi)?;
    let hi = dyadic_sub_hi(a.hi, b.lo)?;
    Some(Interval { lo, hi })
}

/// Interval negation `[-a.hi, -a.lo]`.
pub fn iv_neg(a: Interval) -> Option<Interval> {
    if !iv_is_valid(a)? {
        return None;
    }
    let lo = dyadic_neg(a.hi)?;
    let hi = dyadic_neg(a.lo)?;
    Some(Interval { lo, hi })
}

/// Interval multiplication over all 4 endpoint corners with outward rounding.
pub fn iv_mul(a: Interval, b: Interval) -> Option<Interval> {
    if !iv_is_valid(a)? || !iv_is_valid(b)? {
        return None;
    }
    let lo00 = dyadic_mul_lo(a.lo, b.lo)?;
    let lo01 = dyadic_mul_lo(a.lo, b.hi)?;
    let lo10 = dyadic_mul_lo(a.hi, b.lo)?;
    let lo11 = dyadic_mul_lo(a.hi, b.hi)?;
    let hi00 = dyadic_mul_hi(a.lo, b.lo)?;
    let hi01 = dyadic_mul_hi(a.lo, b.hi)?;
    let hi10 = dyadic_mul_hi(a.hi, b.lo)?;
    let hi11 = dyadic_mul_hi(a.hi, b.hi)?;
    let lo = min4(lo00, lo01, lo10, lo11)?;
    let hi = max4(hi00, hi01, hi10, hi11)?;
    Some(Interval { lo, hi })
}

/// Interval division over all 4 endpoint corners with outward rounding;
/// returns `None` whenever divisor `b` contains `0`.
pub fn iv_div(a: Interval, b: Interval) -> Option<Interval> {
    if !iv_is_valid(a)? || iv_contains_zero(b)? {
        return None;
    }
    let lo00 = dyadic_div_lo(a.lo, b.lo)?;
    let lo01 = dyadic_div_lo(a.lo, b.hi)?;
    let lo10 = dyadic_div_lo(a.hi, b.lo)?;
    let lo11 = dyadic_div_lo(a.hi, b.hi)?;
    let hi00 = dyadic_div_hi(a.lo, b.lo)?;
    let hi01 = dyadic_div_hi(a.lo, b.hi)?;
    let hi10 = dyadic_div_hi(a.hi, b.lo)?;
    let hi11 = dyadic_div_hi(a.hi, b.hi)?;
    let lo = min4(lo00, lo01, lo10, lo11)?;
    let hi = max4(hi00, hi01, hi10, hi11)?;
    Some(Interval { lo, hi })
}

fn get_coeff(coeffs: &[Dyadic; 8], idx: usize) -> Option<Dyadic> {
    match idx {
        0 => Some(coeffs[0]),
        1 => Some(coeffs[1]),
        2 => Some(coeffs[2]),
        3 => Some(coeffs[3]),
        4 => Some(coeffs[4]),
        5 => Some(coeffs[5]),
        6 => Some(coeffs[6]),
        7 => Some(coeffs[7]),
        _ => None,
    }
}

fn scaled_deriv_coeff(c: Dyadic, k: usize) -> Option<Interval> {
    if !valid_exp(c.e) || k == 0 || k > MAX_POLY_DEGREE {
        return None;
    }
    let k_iv = point_iv(Dyadic { m: k as i64, e: 0 })?;
    let c_iv = point_iv(c)?;
    iv_mul(c_iv, k_iv)
}

fn horner_step(acc: Option<Interval>, c: Option<Dyadic>, x: Interval) -> Option<Interval> {
    let prev = acc?;
    let c_iv = point_iv(c?)?;
    let prod = iv_mul(prev, x)?;
    iv_add(prod, c_iv)
}

fn deriv_horner_step(
    acc: Option<Interval>,
    c: Option<Dyadic>,
    k: usize,
    x: Interval,
) -> Option<Interval> {
    let prev = acc?;
    let dc_iv = scaled_deriv_coeff(c?, k)?;
    let prod = iv_mul(prev, x)?;
    iv_add(prod, dc_iv)
}

fn step_horner(
    acc: Option<Interval>,
    coeffs: &[Dyadic; 8],
    degree: usize,
    k: usize,
    x: Interval,
) -> Option<Interval> {
    if degree > k {
        horner_step(acc, get_coeff(coeffs, k), x)
    } else {
        acc
    }
}

fn step_deriv_horner(
    acc: Option<Interval>,
    coeffs: &[Dyadic; 8],
    degree: usize,
    k: usize,
    x: Interval,
) -> Option<Interval> {
    if degree > k {
        deriv_horner_step(acc, get_coeff(coeffs, k), k, x)
    } else {
        acc
    }
}

/// Horner interval enclosure of `p(x) = sum_{k=0}^{degree} coeffs[k] * x^k`.
pub fn poly_eval_iv(coeffs: &[Dyadic; 8], degree: usize, x: Interval) -> Option<Interval> {
    if degree > MAX_POLY_DEGREE || !iv_is_valid(x)? {
        return None;
    }
    let mut acc = Some(point_iv(get_coeff(coeffs, degree)?)?);
    acc = step_horner(acc, coeffs, degree, 6, x);
    acc = step_horner(acc, coeffs, degree, 5, x);
    acc = step_horner(acc, coeffs, degree, 4, x);
    acc = step_horner(acc, coeffs, degree, 3, x);
    acc = step_horner(acc, coeffs, degree, 2, x);
    acc = step_horner(acc, coeffs, degree, 1, x);
    step_horner(acc, coeffs, degree, 0, x)
}

/// Horner interval enclosure of `p'(x) = sum_{k=1}^{degree} k * coeffs[k] * x^(k-1)`.
pub fn poly_deriv_eval_iv(coeffs: &[Dyadic; 8], degree: usize, x: Interval) -> Option<Interval> {
    if degree > MAX_POLY_DEGREE || !iv_is_valid(x)? {
        return None;
    }
    let _c0 = point_iv(get_coeff(coeffs, 0)?)?;
    if degree == 0 {
        return point_iv(Dyadic { m: 0, e: 0 });
    }
    let mut acc = Some(scaled_deriv_coeff(get_coeff(coeffs, degree)?, degree)?);
    acc = step_deriv_horner(acc, coeffs, degree, 6, x);
    acc = step_deriv_horner(acc, coeffs, degree, 5, x);
    acc = step_deriv_horner(acc, coeffs, degree, 4, x);
    acc = step_deriv_horner(acc, coeffs, degree, 3, x);
    acc = step_deriv_horner(acc, coeffs, degree, 2, x);
    step_deriv_horner(acc, coeffs, degree, 1, x)
}

/// Verifies a 1D Intermediate Value Theorem (IVT) root-existence certificate on `[a, b]`:
/// `a < b` and `p([a, a])` and `p([b, b])` have provably strict opposite signs.
///
/// # Formal Soundness Specification Contract (`BH-01`)
/// - **Partial correctness (`= Some(true)` / Lean `ok (some true) →`)**: downstream
///   soundness theorems conclude only when this function returns `Some(true)`. Returning
///   `Some(false)` or `None` makes no claim that no root exists (e.g., over-approximation,
///   boundary or even-multiplicity roots, or exponent/mantissa overflow).
/// - **Real-valued root quantification (`ℝ`, NOT `ℚ`)**: downstream formal theorems MUST
///   quantify roots over **`ℝ`** (not `ℚ`): irrational roots such as `√2` for
///   `p(x) = x² - 2` pass `check_ivt_root` on `[1, 2]` and
///   `[1_482_687 / 2^20, 1_483_735 / 2^20]`.
/// - **Polynomial domain (`0..=degree` / `Finset.range (deg + 1)`)**: `p(x)` is defined
///   strictly over `0..=degree` (`∑_{k ∈ Finset.range (deg + 1)} val(coeffs[k]) * x^k`).
///   Trailing slots `coeffs[degree + 1..8]` are never read or validated.
/// - **Postcondition**: `check_ivt_root(coeffs, degree, a, b) = Some(true)` implies
///   `val(a) < val(b)` and `∃ r : ℝ, val(a) < r ∧ r < val(b) ∧ p(r) = 0` (by 1D IVT;
///   neither uniqueness nor simplicity `p'(r) ≠ 0` is claimed).
pub fn check_ivt_root(coeffs: &[Dyadic; 8], degree: usize, a: Dyadic, b: Dyadic) -> Option<bool> {
    if degree > MAX_POLY_DEGREE {
        return None;
    }
    let a_iv = point_iv(a)?;
    let b_iv = point_iv(b)?;
    if dyadic_cmp(a, b)? >= 0 {
        return Some(false);
    }
    let pa = poly_eval_iv(coeffs, degree, a_iv)?;
    let pb = poly_eval_iv(coeffs, degree, b_iv)?;
    let zero = Dyadic { m: 0, e: 0 };
    let a_pos = dyadic_cmp(pa.lo, zero)? > 0;
    let a_neg = dyadic_cmp(pa.hi, zero)? < 0;
    let b_pos = dyadic_cmp(pb.lo, zero)? > 0;
    let b_neg = dyadic_cmp(pb.hi, zero)? < 0;
    Some((a_neg && b_pos) || (a_pos && b_neg))
}

/// Verifies a 1D Krawczyk unique-simple-root certificate on `x_box`:
/// `y_pt ∈ x_box`, `0 ∉ p'(x_box)`, and
/// `K(X, y) = y - p(y)/m + (1 - p'(X)/m)*(X - y) ⊆ X`.
///
/// # Formal Soundness Specification Contract (`BH-01`)
/// - **Partial correctness (`= Some(true)` / Lean `ok (some true) →`)**: downstream
///   soundness theorems conclude only when this function returns `Some(true)`. Returning
///   `Some(false)` or `None` makes no claim that no root exists.
/// - **Real-valued root quantification (`ℝ`, NOT `ℚ`)**: downstream formal theorems MUST
///   quantify roots over **`ℝ`** (not `ℚ`): irrational roots such as `√2` for
///   `p(x) = x² - 2` pass `check_krawczyk_root` on `[1, 2]` and
///   `[1_482_687 / 2^20, 1_483_735 / 2^20]`.
/// - **Closed-interval unique simple root (1D IVT + Rolle, NOT open-interior/contraction)**:
///   this checker intentionally uses non-strict `iv_contains(x_box, krawczyk)` and does not
///   require contraction `|1 - p'(X)/m| < 1`. Boundary roots (`p(x) = x - 1` on `[1, 2]`),
///   point boxes (`[1, 1]`), and non-contractive preconditioners (`p(x) = 2x` on `[-1, 1]`
///   with `m = 1`) legitimately return `Some(true)`. Downstream soundness theorems MUST
///   therefore state a closed-interval unique simple root:
///   `∃! r : ℝ, r ∈ [val(x_box.lo), val(x_box.hi)] ∧ p(r) = 0 ∧ p'(r) ≠ 0`,
///   proved via 1D IVT on `g(x) = x - p(x)/m` (giving `p(lo)/m ≤ 0 ≤ p(hi)/m`) plus
///   Rolle's theorem from `∀ x ∈ [lo, hi], p'(x) ≠ 0`.
/// - **Polynomial domain (`0..=degree` / `Finset.range (deg + 1)`)**: `p(x)` and `p'(x)`
///   sum strictly over `0..=degree` (`Finset.range (deg + 1)`). Trailing slots
///   `coeffs[degree + 1..8]` are never read or validated (`coeffs[0]` is still validated
///   by `poly_deriv_eval_iv`).
pub fn check_krawczyk_root(
    coeffs: &[Dyadic; 8],
    degree: usize,
    x_box: Interval,
    y_pt: Dyadic,
    precond_m: Dyadic,
) -> Option<bool> {
    if degree > MAX_POLY_DEGREE {
        return None;
    }
    if !iv_is_valid(x_box)? {
        return Some(false);
    }
    let y_iv = point_iv(y_pt)?;
    let m_iv = point_iv(precond_m)?;
    if precond_m.m == 0 {
        return None;
    }
    if !iv_contains(x_box, y_iv)? {
        return Some(false);
    }
    let df_x = poly_deriv_eval_iv(coeffs, degree, x_box)?;
    if iv_contains_zero(df_x)? {
        return Some(false);
    }
    let f_y = poly_eval_iv(coeffs, degree, y_iv)?;
    let fy_over_m = iv_div(f_y, m_iv)?;
    let newton_pt = iv_sub(y_iv, fy_over_m)?;
    let df_over_m = iv_div(df_x, m_iv)?;
    let one = point_iv(Dyadic { m: 1, e: 0 })?;
    let slope = iv_sub(one, df_over_m)?;
    let x_minus_y = iv_sub(x_box, y_iv)?;
    let corr = iv_mul(slope, x_minus_y)?;
    let krawczyk = iv_add(newton_pt, corr)?;
    iv_contains(x_box, krawczyk)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(m: i64, e: i32) -> Dyadic {
        Dyadic { m, e }
    }

    fn iv(lo: Dyadic, hi: Dyadic) -> Interval {
        Interval { lo, hi }
    }

    fn zero_coeffs() -> [Dyadic; 8] {
        [d(0, 0); 8]
    }

    #[test]
    fn outward_rounding_preserves_monotonicity_and_encloses_exact_rationals() {
        // 1 / 3 * 3 must enclose 1 from below and above.
        let one = d(1, 0);
        let three = d(3, 0);
        let third_lo = dyadic_div_lo(one, three).unwrap();
        let third_hi = dyadic_div_hi(one, three).unwrap();
        assert_eq!(dyadic_cmp(third_lo, third_hi), Some(-1));

        let prod_lo = dyadic_mul_lo(third_lo, three).unwrap();
        let prod_hi = dyadic_mul_hi(third_hi, three).unwrap();
        assert_eq!(dyadic_cmp(prod_lo, one), Some(-1));
        assert_eq!(dyadic_cmp(one, prod_hi), Some(-1));

        // Negative divisor rounding must remain outward (floor <= -2.5 <= ceil -> [-3, -2], e.g. -5/2).
        let neg_five_half_lo = dyadic_div_lo(d(5, 0), d(-2, 0)).unwrap();
        let neg_five_half_hi = dyadic_div_hi(d(5, 0), d(-2, 0)).unwrap();
        assert_eq!(dyadic_cmp(neg_five_half_lo, d(-5, -1)), Some(0));
        assert_eq!(dyadic_cmp(neg_five_half_hi, d(-5, -1)), Some(0));

        // -5 / 3 must strictly bracket -5/3: -2 < lo < -5/3 < hi < -1.
        let neg_div_lo = dyadic_div_lo(d(5, 0), d(-3, 0)).unwrap();
        let neg_div_hi = dyadic_div_hi(d(5, 0), d(-3, 0)).unwrap();
        assert_eq!(dyadic_cmp(neg_div_lo, neg_div_hi), Some(-1));
        assert_eq!(
            dyadic_cmp(dyadic_mul_lo(neg_div_lo, d(3, 0)).unwrap(), d(-5, 0)),
            Some(-1)
        );
        assert_eq!(
            dyadic_cmp(d(-5, 0), dyadic_mul_hi(neg_div_hi, d(3, 0)).unwrap()),
            Some(-1)
        );

        // Sub-MIN_EXP underflow rounds outward to [0, 2^-60] or [-2^-60, 0].
        let tiny_pos = d(1, -50);
        let under_lo = dyadic_mul_lo(tiny_pos, tiny_pos).unwrap();
        let under_hi = dyadic_mul_hi(tiny_pos, tiny_pos).unwrap();
        assert_eq!(dyadic_cmp(under_lo, d(0, 0)), Some(0));
        assert_eq!(dyadic_cmp(under_hi, d(1, MIN_EXP)), Some(0));

        let tiny_neg = d(-1, -50);
        let neg_under_lo = dyadic_mul_lo(tiny_pos, tiny_neg).unwrap();
        let neg_under_hi = dyadic_mul_hi(tiny_pos, tiny_neg).unwrap();
        assert_eq!(dyadic_cmp(neg_under_lo, d(-1, MIN_EXP)), Some(0));
        assert_eq!(dyadic_cmp(neg_under_hi, d(0, 0)), Some(0));

        // Extreme exponent difference (diff = 120) addition rounds outward cleanly.
        let big = d(1, MAX_EXP);
        let small = d(1, MIN_EXP);
        assert_eq!(dyadic_cmp(dyadic_add_lo(big, small).unwrap(), big), Some(0));
        assert_eq!(dyadic_cmp(dyadic_add_hi(big, small).unwrap(), big), Some(1));
        assert_eq!(
            dyadic_cmp(dyadic_sub_lo(big, small).unwrap(), big),
            Some(-1)
        );
        assert_eq!(dyadic_cmp(dyadic_sub_hi(big, small).unwrap(), big), Some(0));

        // Interval inclusion monotonicity: inner subseteq outer => op(inner) subseteq op(outer).
        let outer = iv(d(1, 0), d(3, 0));
        let inner = iv(d(3, -1), d(5, -1));
        assert_eq!(iv_contains(outer, inner), Some(true));
        assert_eq!(iv_contains_strict(outer, inner), Some(true));
        let b_iv = iv(d(2, 0), d(4, 0));
        assert_eq!(
            iv_contains(iv_add(outer, b_iv).unwrap(), iv_add(inner, b_iv).unwrap()),
            Some(true)
        );
        assert_eq!(
            iv_contains(iv_sub(outer, b_iv).unwrap(), iv_sub(inner, b_iv).unwrap()),
            Some(true)
        );
        assert_eq!(
            iv_contains(iv_mul(outer, b_iv).unwrap(), iv_mul(inner, b_iv).unwrap()),
            Some(true)
        );
        assert_eq!(
            iv_contains(iv_div(outer, b_iv).unwrap(), iv_div(inner, b_iv).unwrap()),
            Some(true)
        );
        assert_eq!(
            iv_contains(iv_neg(outer).unwrap(), iv_neg(inner).unwrap()),
            Some(true)
        );
    }

    #[test]
    fn sqrt2_polynomial_passes_both_ivt_and_krawczyk_inside_1_414_to_1_415() {
        // p(x) = x^2 - 2
        let mut coeffs = zero_coeffs();
        coeffs[0] = d(-2, 0);
        coeffs[2] = d(1, 0);

        // Dyadic bracket strictly inside [1.414, 1.415]:
        // 1_482_687 / 2^20 = 1.414000511... > 1.414
        // 1_483_735 / 2^20 = 1.414999961... < 1.415
        let a = d(1_482_687, -20);
        let b = d(1_483_735, -20);
        assert!(1_482_687u64.checked_mul(1000).unwrap() > 1414u64.checked_mul(1 << 20).unwrap());
        assert!(1_483_735u64.checked_mul(1000).unwrap() < 1415u64.checked_mul(1 << 20).unwrap());

        let x_box = iv(a, b);
        let y_pt = d(1_483_211, -20); // midpoint ~ 1.4145002
        let precond_m = d(2_966_422, -20); // p'(y) = 2*y ~ 2.829

        assert_eq!(check_ivt_root(&coeffs, 2, a, b), Some(true));
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, x_box, y_pt, precond_m),
            Some(true)
        );

        // Derivative enclosure on x_box must exclude 0 and bracket 2*x.
        let df = poly_deriv_eval_iv(&coeffs, 2, x_box).unwrap();
        assert_eq!(dyadic_cmp(df.lo, d(2, 0)), Some(1));
    }

    #[test]
    fn cubic_polynomial_passes_both_ivt_and_krawczyk_near_2_09455() {
        // p(x) = x^3 - 2x - 5, root near 2.0945514815
        let mut coeffs = zero_coeffs();
        coeffs[0] = d(-5, 0);
        coeffs[1] = d(-2, 0);
        coeffs[3] = d(1, 0);

        // Dyadic bracket strictly inside [2.094, 2.095]:
        // 2_195_719 / 2^20 = 2.094000816...
        // 2_196_766 / 2^20 = 2.094999313...
        let a = d(2_195_719, -20);
        let b = d(2_196_766, -20);
        let x_box = iv(a, b);
        let y_pt = d(2_196_295, -20); // ~ 2.0945501
        let precond_m = d(11_702_900, -20); // p'(y) ~ 11.16075

        assert_eq!(check_ivt_root(&coeffs, 3, a, b), Some(true));
        assert_eq!(
            check_krawczyk_root(&coeffs, 3, x_box, y_pt, precond_m),
            Some(true)
        );
    }

    #[test]
    fn degree_7_polynomial_horner_evaluates_and_certifies_root() {
        // p(x) = x^7 - 2, root at 2^(1/7) ~ 1.1040895
        let mut coeffs = zero_coeffs();
        coeffs[0] = d(-2, 0);
        coeffs[7] = d(1, 0);

        // [1.103, 1.105] in 2^-20 units
        let a = d(1_156_580, -20); // ~ 1.1030006
        let b = d(1_158_676, -20); // ~ 1.1049995
        let x_box = iv(a, b);
        let y_pt = d(1_157_722, -20); // ~ 1.1040897
                                      // p'(y) = 7 * y^6 ~ 12.68
        let precond_m = d(13_296_000, -20); // ~ 12.680

        assert_eq!(check_ivt_root(&coeffs, 7, a, b), Some(true));
        assert_eq!(
            check_krawczyk_root(&coeffs, 7, x_box, y_pt, precond_m),
            Some(true)
        );
    }

    #[test]
    fn negative_cases_fail_closed_for_no_root_zero_deriv_and_bad_brackets() {
        let mut coeffs = zero_coeffs();
        coeffs[0] = d(-2, 0);
        coeffs[2] = d(1, 0);

        // 1. Box containing no root [1.5, 1.75] -> both checks reject with Some(false).
        let no_root_a = d(3, -1); // 1.5
        let no_root_b = d(7, -2); // 1.75
        let no_root_box = iv(no_root_a, no_root_b);
        assert_eq!(
            check_ivt_root(&coeffs, 2, no_root_a, no_root_b),
            Some(false)
        );
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, no_root_box, d(13, -3), d(3, 0)),
            Some(false)
        );

        // 2. Reversed bracket (a > b or a == b) fails IVT and Krawczyk.
        assert_eq!(check_ivt_root(&coeffs, 2, d(2, 0), d(1, 0)), Some(false));
        assert_eq!(check_ivt_root(&coeffs, 2, d(1, 0), d(1, 0)), Some(false));
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, iv(d(2, 0), d(1, 0)), d(3, -1), d(2, 0)),
            Some(false)
        );

        // 3. Box where 0 in p'(X) fails Krawczyk even if root is inside X ([-0.5, 2.0]).
        let wide_box = iv(d(-1, -1), d(2, 0));
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, wide_box, d(1, 0), d(2, 0)),
            Some(false)
        );

        // 4. Double root / stationary root p(x) = x^2 on [-0.25, 0.25] has 0 in p'(X) -> Krawczyk rejects!
        let mut sq_coeffs = zero_coeffs();
        sq_coeffs[2] = d(1, 0);
        assert_eq!(
            check_krawczyk_root(&sq_coeffs, 2, iv(d(-1, -2), d(1, -2)), d(0, 0), d(1, 0)),
            Some(false)
        );

        // 5. y_pt outside x_box fails Krawczyk.
        let valid_box = iv(d(1_482_687, -20), d(1_483_735, -20));
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, valid_box, d(1, 0), d(2_966_422, -20)),
            Some(false)
        );

        // 6. Wrong-sign preconditioner makes K(X, y) expand outside x_box -> rejects.
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, valid_box, d(1_483_211, -20), d(-2, 0)),
            Some(false)
        );

        // 7. Constant polynomial has derivative 0 -> both reject.
        let mut const_coeffs = zero_coeffs();
        const_coeffs[0] = d(0, 0);
        assert_eq!(
            check_ivt_root(&const_coeffs, 0, d(-1, 0), d(1, 0)),
            Some(false)
        );
        assert_eq!(
            check_krawczyk_root(&const_coeffs, 0, iv(d(-1, 0), d(1, 0)), d(0, 0), d(1, 0)),
            Some(false)
        );
    }

    #[test]
    fn division_by_zero_i64_min_extreme_exponents_and_overflow_return_none() {
        // Divisor containing zero fails closed with None.
        assert_eq!(dyadic_div_lo(d(1, 0), d(0, 0)), None);
        assert_eq!(dyadic_div_hi(d(1, 0), d(0, -10)), None);
        let one_two = iv(d(1, 0), d(2, 0));
        assert_eq!(iv_div(one_two, iv(d(-1, 0), d(1, 0))), None);
        assert_eq!(iv_div(one_two, iv(d(0, 0), d(1, 0))), None);
        assert_eq!(iv_div(one_two, iv(d(-1, 0), d(0, 0))), None);
        assert_eq!(iv_div(one_two, iv(d(0, 0), d(0, 0))), None);

        // Preconditioner m == 0 returns None.
        let mut coeffs = zero_coeffs();
        coeffs[0] = d(-2, 0);
        coeffs[2] = d(1, 0);
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, iv(d(1, 0), d(2, 0)), d(3, -1), d(0, 0)),
            None
        );

        // i64::MIN boundary handling without panic or UB.
        let min_d = d(i64::MIN, 0);
        let min_max_e = d(i64::MIN, MAX_EXP);
        assert_eq!(dyadic_neg(min_d), None);
        assert_eq!(dyadic_neg(min_max_e), None);
        assert_eq!(iv_neg(iv(min_d, d(0, 0))), None);
        assert_eq!(dyadic_cmp(min_d, d(i64::MAX, 0)), Some(-1));
        assert_eq!(dyadic_cmp(min_max_e, d(i64::MAX, MIN_EXP)), Some(-1));
        assert_eq!(dyadic_add_lo(min_max_e, d(-1, MAX_EXP)), None);
        assert_eq!(dyadic_mul_hi(min_max_e, d(-1, 0)), None);
        assert_eq!(dyadic_mul_hi(min_max_e, d(2, 0)), None);
        assert_eq!(dyadic_div_hi(min_max_e, d(1, -1)), None);

        // Extreme exponents outside [MIN_EXP, MAX_EXP] fail closed with None.
        for bad_e in [MIN_EXP - 1, MAX_EXP + 1, i32::MIN, i32::MAX] {
            let bad = d(1, bad_e);
            assert_eq!(dyadic_cmp(bad, d(0, 0)), None);
            assert_eq!(dyadic_add_lo(bad, d(1, 0)), None);
            assert_eq!(dyadic_add_hi(d(1, 0), bad), None);
            assert_eq!(dyadic_neg(bad), None);
            assert_eq!(dyadic_mul_lo(bad, d(1, 0)), None);
            assert_eq!(dyadic_div_lo(bad, d(1, 0)), None);
            assert_eq!(iv_is_valid(iv(bad, d(1, 0))), None);
            assert_eq!(poly_eval_iv(&coeffs, 2, iv(bad, d(2, 0))), None);
            assert_eq!(check_ivt_root(&coeffs, 2, bad, d(2, 0)), None);
            assert_eq!(
                check_krawczyk_root(&coeffs, 2, iv(d(1, 0), d(2, 0)), bad, d(2, 0)),
                None
            );
        }

        // Degree >= 8 fails closed with None.
        assert_eq!(poly_eval_iv(&coeffs, 8, one_two), None);
        assert_eq!(poly_deriv_eval_iv(&coeffs, 8, one_two), None);
        assert_eq!(check_ivt_root(&coeffs, 8, d(1, 0), d(2, 0)), None);
        assert_eq!(
            check_krawczyk_root(&coeffs, 8, one_two, d(3, -1), d(2, 0)),
            None
        );

        // Inverted intervals fail iv_is_valid / iv_contains / arithmetic ops.
        let inverted = iv(d(2, 0), d(1, 0));
        assert_eq!(iv_is_valid(inverted), Some(false));
        assert_eq!(iv_contains(one_two, inverted), Some(false));
        assert_eq!(iv_contains(inverted, one_two), Some(false));
        assert_eq!(iv_contains_strict(one_two, inverted), Some(false));
        assert_eq!(iv_add(inverted, one_two), None);
        assert_eq!(iv_sub(one_two, inverted), None);
        assert_eq!(iv_neg(inverted), None);
        assert_eq!(iv_mul(inverted, one_two), None);
        assert_eq!(iv_div(inverted, one_two), None);
    }

    #[test]
    fn unrolled_horner_matches_exact_polynomial_and_derivative_for_all_degrees_0_to_7() {
        let coeffs = [
            d(1, 0),
            d(2, 0),
            d(3, 0),
            d(4, 0),
            d(5, 0),
            d(6, 0),
            d(7, 0),
            d(8, 0),
        ];
        let x2 = iv(d(2, 0), d(2, 0));
        let expected_p: [i64; 8] = [1, 5, 17, 49, 129, 321, 769, 1793];
        let expected_dp: [i64; 8] = [0, 2, 14, 62, 222, 702, 2046, 5630];
        for deg in 0..=MAX_POLY_DEGREE {
            let p_res = poly_eval_iv(&coeffs, deg, x2).unwrap();
            assert_eq!(dyadic_cmp(p_res.lo, d(expected_p[deg], 0)), Some(0));
            assert_eq!(dyadic_cmp(p_res.hi, d(expected_p[deg], 0)), Some(0));

            let dp_res = poly_deriv_eval_iv(&coeffs, deg, x2).unwrap();
            assert_eq!(dyadic_cmp(dp_res.lo, d(expected_dp[deg], 0)), Some(0));
            assert_eq!(dyadic_cmp(dp_res.hi, d(expected_dp[deg], 0)), Some(0));
        }

        // Invalid exponent at an intermediate coefficient fails closed with None,
        // while higher unused coefficients above `degree` are ignored.
        let mut bad_high = coeffs;
        bad_high[5] = d(1, MAX_EXP + 1);
        assert!(poly_eval_iv(&bad_high, 4, x2).is_some());
        assert!(poly_deriv_eval_iv(&bad_high, 4, x2).is_some());
        assert_eq!(poly_eval_iv(&bad_high, 5, x2), None);
        assert_eq!(poly_eval_iv(&bad_high, 7, x2), None);
        assert_eq!(poly_deriv_eval_iv(&bad_high, 5, x2), None);
        assert_eq!(poly_deriv_eval_iv(&bad_high, 7, x2), None);
    }

    // -------------------------------------------------------------------------
    // Exact arbitrary-width binary-rational test oracle (`#![no_std]`, zero deps)
    // -------------------------------------------------------------------------

    /// 24 * 64 = 1536 bits: holds exact values for all dyadic arithmetic (<= 368 bits)
    /// and all degree-<=7 polynomials evaluated at corners/midpoints/quarter-points
    /// across the full exponent range [-60, 60] (<= 1482 bits).
    const EXACT_LIMBS: usize = 24;
    const EXACT_BITS: u32 = 1536;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct BigU {
        limbs: [u64; EXACT_LIMBS],
    }

    impl BigU {
        const ZERO: Self = Self {
            limbs: [0u64; EXACT_LIMBS],
        };

        fn from_u128(v: u128) -> Self {
            let mut limbs = [0u64; EXACT_LIMBS];
            limbs[0] = v as u64;
            limbs[1] = v.wrapping_shr(64) as u64;
            Self { limbs }
        }

        fn active_limbs(&self) -> usize {
            let mut idx = EXACT_LIMBS;
            while idx > 0 {
                let prev = idx.saturating_sub(1);
                if self.limbs[prev] != 0 {
                    return idx;
                }
                idx = prev;
            }
            0
        }

        fn is_zero(&self) -> bool {
            self.active_limbs() == 0
        }

        fn bit_len(&self) -> u32 {
            let active = self.active_limbs();
            if active == 0 {
                return 0;
            }
            let top = active.saturating_sub(1);
            let hi_bits = 64u32.saturating_sub(self.limbs[top].leading_zeros());
            (top as u32).saturating_mul(64).saturating_add(hi_bits)
        }

        fn trailing_zeros(&self) -> u32 {
            for (i, &limb) in self.limbs.iter().enumerate() {
                if limb != 0 {
                    return (i as u32)
                        .saturating_mul(64)
                        .saturating_add(limb.trailing_zeros());
                }
            }
            EXACT_BITS
        }

        fn cmp_u(&self, other: &Self) -> core::cmp::Ordering {
            let mut idx = EXACT_LIMBS;
            while idx > 0 {
                idx = idx.saturating_sub(1);
                match self.limbs[idx].cmp(&other.limbs[idx]) {
                    core::cmp::Ordering::Equal => {}
                    ord => return ord,
                }
            }
            core::cmp::Ordering::Equal
        }

        fn shl(&self, bits: u32) -> Option<Self> {
            if self.is_zero() || bits == 0 {
                return Some(*self);
            }
            if self.bit_len().checked_add(bits)? > EXACT_BITS {
                return None;
            }
            let word_shift = bits.checked_div(64)? as usize;
            let bit_shift = bits.checked_rem(64)?;
            let mut out = [0u64; EXACT_LIMBS];
            let active = self.active_limbs();
            for i in 0..active {
                let val = self.limbs[i];
                let dst = i.checked_add(word_shift)?;
                if dst >= EXACT_LIMBS {
                    return None;
                }
                out[dst] |= val.wrapping_shl(bit_shift);
                if bit_shift > 0 {
                    let hi = val.wrapping_shr(64u32.saturating_sub(bit_shift));
                    if hi != 0 {
                        let dst_hi = dst.checked_add(1)?;
                        if dst_hi >= EXACT_LIMBS {
                            return None;
                        }
                        out[dst_hi] |= hi;
                    }
                }
            }
            Some(Self { limbs: out })
        }

        fn shr(&self, bits: u32) -> Self {
            if self.is_zero() || bits == 0 {
                return *self;
            }
            if bits >= EXACT_BITS {
                return Self::ZERO;
            }
            let word_shift = bits.wrapping_div(64) as usize;
            let bit_shift = bits.wrapping_rem(64);
            let mut out = [0u64; EXACT_LIMBS];
            let active = self.active_limbs();
            for i in word_shift..active {
                let dst = i.saturating_sub(word_shift);
                let lo = self.limbs[i].wrapping_shr(bit_shift);
                let hi = if bit_shift > 0 {
                    let next = i.saturating_add(1);
                    if next < active {
                        self.limbs[next].wrapping_shl(64u32.saturating_sub(bit_shift))
                    } else {
                        0
                    }
                } else {
                    0
                };
                out[dst] = lo | hi;
            }
            Self { limbs: out }
        }

        fn add_u(&self, other: &Self) -> Option<Self> {
            let mut out = [0u64; EXACT_LIMBS];
            let mut carry: u64 = 0;
            for (i, slot) in out.iter_mut().enumerate() {
                let (s1, c1) = self.limbs[i].overflowing_add(other.limbs[i]);
                let (s2, c2) = s1.overflowing_add(carry);
                *slot = s2;
                carry = u64::from(c1 || c2);
            }
            if carry != 0 {
                return None;
            }
            Some(Self { limbs: out })
        }

        fn sub_u(&self, other: &Self) -> Option<Self> {
            let mut out = [0u64; EXACT_LIMBS];
            let mut borrow: u64 = 0;
            for (i, slot) in out.iter_mut().enumerate() {
                let (d1, b1) = self.limbs[i].overflowing_sub(other.limbs[i]);
                let (d2, b2) = d1.overflowing_sub(borrow);
                *slot = d2;
                borrow = u64::from(b1 || b2);
            }
            if borrow != 0 {
                return None;
            }
            Some(Self { limbs: out })
        }

        fn mul_u(&self, other: &Self) -> Option<Self> {
            let a_len = self.active_limbs();
            let b_len = other.active_limbs();
            if a_len == 0 || b_len == 0 {
                return Some(Self::ZERO);
            }
            let mut out = [0u64; EXACT_LIMBS];
            for i in 0..a_len {
                let mut carry: u128 = 0;
                let ai = self.limbs[i] as u128;
                for j in 0..b_len {
                    let dst = i.checked_add(j)?;
                    if dst >= EXACT_LIMBS {
                        return None;
                    }
                    let prod = ai.checked_mul(other.limbs[j] as u128)?;
                    let sum = prod.checked_add(out[dst] as u128)?.checked_add(carry)?;
                    out[dst] = sum as u64;
                    carry = sum.wrapping_shr(64);
                }
                let mut pos = i.checked_add(b_len)?;
                while carry != 0 {
                    if pos >= EXACT_LIMBS {
                        return None;
                    }
                    let sum = (out[pos] as u128).checked_add(carry)?;
                    out[pos] = sum as u64;
                    carry = sum.wrapping_shr(64);
                    pos = pos.checked_add(1)?;
                }
            }
            Some(Self { limbs: out })
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ExactDyadic {
        neg: bool,
        mag: BigU,
        exp: i32,
    }

    impl ExactDyadic {
        const ZERO: Self = Self {
            neg: false,
            mag: BigU::ZERO,
            exp: 0,
        };

        fn normalize(self) -> Self {
            if self.mag.is_zero() {
                return Self::ZERO;
            }
            let tz = self.mag.trailing_zeros();
            if tz > 0 {
                if let Some(next_e) = self.exp.checked_add(tz as i32) {
                    return Self {
                        neg: self.neg,
                        mag: self.mag.shr(tz),
                        exp: next_e,
                    };
                }
            }
            self
        }

        fn from_dyadic(x: Dyadic) -> Self {
            Self {
                neg: x.m < 0,
                mag: BigU::from_u128(x.m.unsigned_abs() as u128),
                exp: x.e,
            }
            .normalize()
        }

        fn from_i128(v: i128, exp: i32) -> Self {
            Self {
                neg: v < 0,
                mag: BigU::from_u128(v.unsigned_abs()),
                exp,
            }
            .normalize()
        }

        fn is_zero(&self) -> bool {
            self.mag.is_zero()
        }

        fn neg(&self) -> Self {
            if self.is_zero() {
                Self::ZERO
            } else {
                Self {
                    neg: !self.neg,
                    mag: self.mag,
                    exp: self.exp,
                }
            }
        }

        fn cmp_exact(&self, other: &Self) -> core::cmp::Ordering {
            use core::cmp::Ordering;
            let a_zero = self.is_zero();
            let b_zero = other.is_zero();
            if a_zero && b_zero {
                return Ordering::Equal;
            }
            if a_zero {
                return if other.neg {
                    Ordering::Greater
                } else {
                    Ordering::Less
                };
            }
            if b_zero {
                return if self.neg {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            if self.neg != other.neg {
                return if self.neg {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            let a_msb = (self.mag.bit_len() as i64)
                .saturating_sub(1)
                .saturating_add(self.exp as i64);
            let b_msb = (other.mag.bit_len() as i64)
                .saturating_sub(1)
                .saturating_add(other.exp as i64);
            let mag_ord = match a_msb.cmp(&b_msb) {
                Ordering::Equal => {
                    if self.exp >= other.exp {
                        let shift = (self.exp as i64).saturating_sub(other.exp as i64) as u32;
                        let a_scaled = self
                            .mag
                            .shl(shift)
                            .expect("same-msb shift fits in EXACT_BITS");
                        a_scaled.cmp_u(&other.mag)
                    } else {
                        let shift = (other.exp as i64).saturating_sub(self.exp as i64) as u32;
                        let b_scaled = other
                            .mag
                            .shl(shift)
                            .expect("same-msb shift fits in EXACT_BITS");
                        self.mag.cmp_u(&b_scaled)
                    }
                }
                ord => ord,
            };
            if self.neg {
                mag_ord.reverse()
            } else {
                mag_ord
            }
        }

        fn cmp_i8(&self, other: &Self) -> i8 {
            match self.cmp_exact(other) {
                core::cmp::Ordering::Less => -1,
                core::cmp::Ordering::Equal => 0,
                core::cmp::Ordering::Greater => 1,
            }
        }

        fn add(&self, other: &Self) -> Option<Self> {
            if self.is_zero() {
                return Some(*other);
            }
            if other.is_zero() {
                return Some(*self);
            }
            let (a_mag, b_mag, base_exp) = if self.exp >= other.exp {
                let shift = (self.exp as i64).checked_sub(other.exp as i64)?;
                let a_scaled = self.mag.shl(u32::try_from(shift).ok()?)?;
                (a_scaled, other.mag, other.exp)
            } else {
                let shift = (other.exp as i64).checked_sub(self.exp as i64)?;
                let b_scaled = other.mag.shl(u32::try_from(shift).ok()?)?;
                (self.mag, b_scaled, self.exp)
            };
            if self.neg == other.neg {
                return Some(
                    Self {
                        neg: self.neg,
                        mag: a_mag.add_u(&b_mag)?,
                        exp: base_exp,
                    }
                    .normalize(),
                );
            }
            match a_mag.cmp_u(&b_mag) {
                core::cmp::Ordering::Equal => Some(Self::ZERO),
                core::cmp::Ordering::Greater => Some(
                    Self {
                        neg: self.neg,
                        mag: a_mag.sub_u(&b_mag)?,
                        exp: base_exp,
                    }
                    .normalize(),
                ),
                core::cmp::Ordering::Less => Some(
                    Self {
                        neg: other.neg,
                        mag: b_mag.sub_u(&a_mag)?,
                        exp: base_exp,
                    }
                    .normalize(),
                ),
            }
        }

        fn sub(&self, other: &Self) -> Option<Self> {
            self.add(&other.neg())
        }

        fn mul(&self, other: &Self) -> Option<Self> {
            if self.is_zero() || other.is_zero() {
                return Some(Self::ZERO);
            }
            Some(
                Self {
                    neg: self.neg ^ other.neg,
                    mag: self.mag.mul_u(&other.mag)?,
                    exp: self.exp.checked_add(other.exp)?,
                }
                .normalize(),
            )
        }

        fn div_pow2(&self, k: i32) -> Option<Self> {
            if self.is_zero() {
                return Some(Self::ZERO);
            }
            Some(
                Self {
                    neg: self.neg,
                    mag: self.mag,
                    exp: self.exp.checked_sub(k)?,
                }
                .normalize(),
            )
        }

        fn midpoint(a: &Self, b: &Self) -> Option<Self> {
            a.add(b)?.div_pow2(1)
        }

        fn eval_poly_horner(coeffs: &[Dyadic; 8], degree: usize, x: &Self) -> Option<Self> {
            let mut acc = Self::from_dyadic(coeffs[degree]);
            let mut k = degree;
            while k > 0 {
                k = k.saturating_sub(1);
                acc = acc.mul(x)?.add(&Self::from_dyadic(coeffs[k]))?;
            }
            Some(acc)
        }

        fn eval_poly_power_sum(coeffs: &[Dyadic; 8], degree: usize, x: &Self) -> Option<Self> {
            let mut acc = Self::ZERO;
            let mut x_pow = Self::from_i128(1, 0);
            for c in coeffs.iter().take(degree.saturating_add(1)) {
                let term = Self::from_dyadic(*c).mul(&x_pow)?;
                acc = acc.add(&term)?;
                x_pow = x_pow.mul(x)?;
            }
            Some(acc)
        }

        fn eval_poly_deriv(coeffs: &[Dyadic; 8], degree: usize, x: &Self) -> Option<Self> {
            if degree == 0 {
                return Some(Self::ZERO);
            }
            let mut acc = Self::ZERO;
            let mut x_pow = Self::from_i128(1, 0);
            for (idx, c) in coeffs
                .iter()
                .enumerate()
                .take(degree.saturating_add(1))
                .skip(1)
            {
                let k_exact = Self::from_i128(idx as i128, 0);
                let term = k_exact.mul(&Self::from_dyadic(*c))?.mul(&x_pow)?;
                acc = acc.add(&term)?;
                x_pow = x_pow.mul(x)?;
            }
            Some(acc)
        }
    }

    struct XorShift64(u64);

    impl XorShift64 {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x.wrapping_shl(13);
            x ^= x.wrapping_shr(7);
            x ^= x.wrapping_shl(17);
            self.0 = x;
            x
        }

        fn next_exp(&mut self, lo: i32, hi: i32) -> i32 {
            let span = (hi as i64)
                .checked_sub(lo as i64)
                .and_then(|s| s.checked_add(1))
                .expect("valid exp range") as u64;
            let off = self.next_u64().checked_rem(span).expect("non-zero span") as i64;
            (lo as i64).checked_add(off).expect("exp in bounds") as i32
        }

        fn next_dyadic(&mut self, lo_e: i32, hi_e: i32) -> Dyadic {
            let tag = self.next_u64() & 15;
            let m = match tag {
                0 => 0,
                1 => 1,
                2 => -1,
                3 => i64::MIN,
                4 => i64::MAX,
                5 => (self.next_u64() as i64).checked_rem(17).unwrap_or(0),
                _ => self.next_u64() as i64,
            };
            Dyadic {
                m,
                e: self.next_exp(lo_e, hi_e),
            }
        }

        fn next_bounded_dyadic(&mut self, max_abs_m: i64, lo_e: i32, hi_e: i32) -> Dyadic {
            let span = (max_abs_m as u64)
                .checked_mul(2)
                .and_then(|v| v.checked_add(1))
                .expect("valid mantissa span");
            let raw = self.next_u64().checked_rem(span).expect("non-zero span") as i64;
            let m = raw.checked_sub(max_abs_m).expect("mantissa in range");
            Dyadic {
                m,
                e: self.next_exp(lo_e, hi_e),
            }
        }

        fn next_interval(&mut self, lo_e: i32, hi_e: i32) -> Interval {
            let a = self.next_dyadic(lo_e, hi_e);
            let b = self.next_dyadic(lo_e, hi_e);
            if dyadic_cmp(a, b).expect("valid exponents") <= 0 {
                Interval { lo: a, hi: b }
            } else {
                Interval { lo: b, hi: a }
            }
        }
    }

    fn assert_outward_pair(exact: &ExactDyadic, lo: Option<Dyadic>, hi: Option<Dyadic>) {
        if let Some(r_lo) = lo {
            assert!(valid_exp(r_lo.e), "out-of-range lo exponent: {:?}", r_lo);
            assert_ne!(
                ExactDyadic::from_dyadic(r_lo).cmp_exact(exact),
                core::cmp::Ordering::Greater,
                "lo bound {:?} exceeded exact {:?}",
                r_lo,
                exact
            );
        }
        if let Some(r_hi) = hi {
            assert!(valid_exp(r_hi.e), "out-of-range hi exponent: {:?}", r_hi);
            assert_ne!(
                ExactDyadic::from_dyadic(r_hi).cmp_exact(exact),
                core::cmp::Ordering::Less,
                "hi bound {:?} fell below exact {:?}",
                r_hi,
                exact
            );
        }
        if let (Some(r_lo), Some(r_hi)) = (lo, hi) {
            assert!(
                dyadic_cmp(r_lo, r_hi).expect("valid results") <= 0,
                "lo {:?} > hi {:?}",
                r_lo,
                r_hi
            );
        }
    }

    fn assert_div_outward(
        a: &ExactDyadic,
        b: &ExactDyadic,
        lo: Option<Dyadic>,
        hi: Option<Dyadic>,
    ) {
        if b.is_zero() {
            assert_eq!(lo, None);
            assert_eq!(hi, None);
            return;
        }
        if let Some(r_lo) = lo {
            assert!(valid_exp(r_lo.e), "out-of-range div lo exp: {:?}", r_lo);
            let lhs = ExactDyadic::from_dyadic(r_lo)
                .mul(b)
                .expect("exact div-lo cross product");
            let ord = lhs.cmp_exact(a);
            if b.neg {
                assert_ne!(ord, core::cmp::Ordering::Less, "div_lo > a/b for b < 0");
            } else {
                assert_ne!(ord, core::cmp::Ordering::Greater, "div_lo > a/b for b > 0");
            }
        }
        if let Some(r_hi) = hi {
            assert!(valid_exp(r_hi.e), "out-of-range div hi exp: {:?}", r_hi);
            let lhs = ExactDyadic::from_dyadic(r_hi)
                .mul(b)
                .expect("exact div-hi cross product");
            let ord = lhs.cmp_exact(a);
            if b.neg {
                assert_ne!(ord, core::cmp::Ordering::Greater, "div_hi < a/b for b < 0");
            } else {
                assert_ne!(ord, core::cmp::Ordering::Less, "div_hi < a/b for b > 0");
            }
        }
        if let (Some(r_lo), Some(r_hi)) = (lo, hi) {
            assert!(dyadic_cmp(r_lo, r_hi).expect("valid div results") <= 0);
        }
    }

    fn assert_iv_encloses_exact(out: Interval, exact: &ExactDyadic) {
        assert!(valid_exp(out.lo.e) && valid_exp(out.hi.e));
        assert_eq!(iv_is_valid(out), Some(true));
        assert_ne!(
            ExactDyadic::from_dyadic(out.lo).cmp_exact(exact),
            core::cmp::Ordering::Greater,
            "interval lo {:?} > exact {:?}",
            out.lo,
            exact
        );
        assert_ne!(
            exact.cmp_exact(&ExactDyadic::from_dyadic(out.hi)),
            core::cmp::Ordering::Greater,
            "exact {:?} > interval hi {:?}",
            exact,
            out.hi
        );
    }

    fn assert_iv_encloses_div(out: Interval, num: &ExactDyadic, den: &ExactDyadic) {
        assert!(valid_exp(out.lo.e) && valid_exp(out.hi.e));
        assert_eq!(iv_is_valid(out), Some(true));
        assert_div_outward(num, den, Some(out.lo), Some(out.hi));
    }

    fn verify_dyadic_pair(a: Dyadic, b: Dyadic) -> (bool, bool, bool, bool) {
        let ea = ExactDyadic::from_dyadic(a);
        let eb = ExactDyadic::from_dyadic(b);
        assert_eq!(dyadic_cmp(a, b), Some(ea.cmp_i8(&eb)));

        let add_lo = dyadic_add_lo(a, b);
        let add_hi = dyadic_add_hi(a, b);
        let sum_exact = ea.add(&eb).expect("exact sum");
        assert_outward_pair(&sum_exact, add_lo, add_hi);

        let sub_lo = dyadic_sub_lo(a, b);
        let sub_hi = dyadic_sub_hi(a, b);
        let diff_exact = ea.sub(&eb).expect("exact diff");
        assert_outward_pair(&diff_exact, sub_lo, sub_hi);

        let mul_lo = dyadic_mul_lo(a, b);
        let mul_hi = dyadic_mul_hi(a, b);
        let prod_exact = ea.mul(&eb).expect("exact prod");
        assert_outward_pair(&prod_exact, mul_lo, mul_hi);

        let div_lo = dyadic_div_lo(a, b);
        let div_hi = dyadic_div_hi(a, b);
        assert_div_outward(&ea, &eb, div_lo, div_hi);

        (
            add_lo.is_some() && add_hi.is_some(),
            sub_lo.is_some() && sub_hi.is_some(),
            mul_lo.is_some() && mul_hi.is_some(),
            div_lo.is_some() && div_hi.is_some(),
        )
    }

    fn verify_interval_pair(a: Interval, b: Interval) -> [usize; 5] {
        let ea_lo = ExactDyadic::from_dyadic(a.lo);
        let ea_hi = ExactDyadic::from_dyadic(a.hi);
        let ea_mid = ExactDyadic::midpoint(&ea_lo, &ea_hi).expect("exact mid a");
        let eb_lo = ExactDyadic::from_dyadic(b.lo);
        let eb_hi = ExactDyadic::from_dyadic(b.hi);
        let eb_mid = ExactDyadic::midpoint(&eb_lo, &eb_hi).expect("exact mid b");
        let xs = [ea_lo, ea_mid, ea_hi];
        let ys = [eb_lo, eb_mid, eb_hi];
        let mut hits = [0usize; 5];

        if let Some(out) = iv_neg(a) {
            hits[0] = 1;
            for x in &xs {
                assert_iv_encloses_exact(out, &x.neg());
            }
        }
        if let Some(out) = iv_add(a, b) {
            hits[1] = 1;
            for x in &xs {
                for y in &ys {
                    assert_iv_encloses_exact(out, &x.add(y).expect("exact add"));
                }
            }
        }
        if let Some(out) = iv_sub(a, b) {
            hits[2] = 1;
            for x in &xs {
                for y in &ys {
                    assert_iv_encloses_exact(out, &x.sub(y).expect("exact sub"));
                }
            }
        }
        if let Some(out) = iv_mul(a, b) {
            hits[3] = 1;
            for x in &xs {
                for y in &ys {
                    assert_iv_encloses_exact(out, &x.mul(y).expect("exact mul"));
                }
            }
        }
        if iv_contains_zero(b) == Some(true) {
            assert_eq!(iv_div(a, b), None);
        } else if let Some(out) = iv_div(a, b) {
            hits[4] = 1;
            for x in &xs {
                for y in &ys {
                    assert_iv_encloses_div(out, x, y);
                }
            }
        }
        hits
    }

    fn interval_five_samples(x_iv: Interval) -> [ExactDyadic; 5] {
        let lo = ExactDyadic::from_dyadic(x_iv.lo);
        let hi = ExactDyadic::from_dyadic(x_iv.hi);
        let mid = ExactDyadic::midpoint(&lo, &hi).expect("exact mid");
        let q1 = ExactDyadic::midpoint(&lo, &mid).expect("exact q1");
        let q3 = ExactDyadic::midpoint(&mid, &hi).expect("exact q3");
        [lo, q1, mid, q3, hi]
    }

    #[test]
    fn exact_dyadic_oracle_self_check() {
        // Multi-limb BigU carry/borrow/shift/mul consistency across 64-bit boundaries.
        let a = BigU::from_u128(u128::MAX);
        let b = BigU::from_u128(1);
        let sum = a.add_u(&b).expect("u128::MAX + 1 fits");
        assert_eq!(sum.bit_len(), 129);
        assert_eq!(sum.trailing_zeros(), 128);
        assert_eq!(sum.sub_u(&b), Some(a));
        assert_eq!(a.sub_u(&sum), None);

        let shifted = BigU::from_u128(3).shl(300).expect("3 << 300 fits");
        assert_eq!(shifted.bit_len(), 302);
        assert_eq!(shifted.shr(300), BigU::from_u128(3));

        let sq = a.mul_u(&a).expect("u128::MAX^2 fits");
        assert_eq!(sq.bit_len(), 256);

        // Extreme-exponent comparison without shifting overflow.
        let huge = ExactDyadic::from_i128(1, 1000);
        let tiny = ExactDyadic::from_i128(1, -1000);
        assert_eq!(huge.cmp_i8(&tiny), 1);
        assert_eq!(tiny.neg().cmp_i8(&huge.neg()), 1);

        // Horner and power-sum evaluators must agree identically across all degrees 0..=7.
        let coeffs = [
            d(-7, -3),
            d(5, -2),
            d(-11, -1),
            d(3, 0),
            d(-13, -4),
            d(17, -5),
            d(-19, -2),
            d(23, -6),
        ];
        let x = ExactDyadic::from_dyadic(d(-13, -3));
        for deg in 0..=MAX_POLY_DEGREE {
            let h = ExactDyadic::eval_poly_horner(&coeffs, deg, &x).expect("horner");
            let p = ExactDyadic::eval_poly_power_sum(&coeffs, deg, &x).expect("power sum");
            assert_eq!(h.cmp_i8(&p), 0);
        }
    }

    #[test]
    fn exhaustive_boundary_dyadic_pairs_match_exact_rational_oracle() {
        let mantissas: [i64; 9] = [
            i64::MIN,
            i64::MIN.saturating_add(1),
            -3,
            -1,
            0,
            1,
            3,
            i64::MAX.saturating_sub(1),
            i64::MAX,
        ];
        let exps: [i32; 7] = [MIN_EXP, MIN_EXP + 1, -1, 0, 1, MAX_EXP - 1, MAX_EXP];
        let mut vals = [d(0, 0); 63];
        let mut idx: usize = 0;
        for &m in &mantissas {
            for &e in &exps {
                vals[idx] = d(m, e);
                idx = idx.saturating_add(1);
            }
        }
        assert_eq!(idx, 63);

        // Unary negation check on all 63 boundary values.
        for &a in &vals {
            let ea = ExactDyadic::from_dyadic(a);
            if a.m == i64::MIN {
                assert_eq!(dyadic_neg(a), None);
            } else {
                let neg = dyadic_neg(a).expect("non-MIN neg succeeds");
                assert!(valid_exp(neg.e));
                assert_eq!(ExactDyadic::from_dyadic(neg).cmp_i8(&ea.neg()), 0);
            }
        }

        // All 63 * 63 = 3,969 ordered boundary pairs across cmp/add/sub/mul/div.
        let mut pair_count: usize = 0;
        let mut add_some: usize = 0;
        let mut sub_some: usize = 0;
        let mut mul_some: usize = 0;
        let mut div_some: usize = 0;
        for &a in &vals {
            for &b in &vals {
                let (a_ok, s_ok, m_ok, d_ok) = verify_dyadic_pair(a, b);
                pair_count = pair_count.saturating_add(1);
                add_some = add_some.saturating_add(usize::from(a_ok));
                sub_some = sub_some.saturating_add(usize::from(s_ok));
                mul_some = mul_some.saturating_add(usize::from(m_ok));
                div_some = div_some.saturating_add(usize::from(d_ok));
            }
        }
        assert_eq!(pair_count, 3_969);
        assert!(add_some > 3_500, "unexpectedly few add_some: {add_some}");
        assert!(sub_some > 3_500, "unexpectedly few sub_some: {sub_some}");
        assert!(mul_some > 2_500, "unexpectedly few mul_some: {mul_some}");
        assert!(div_some > 2_000, "unexpectedly few div_some: {div_some}");
    }

    #[test]
    fn prng_dyadic_and_interval_ops_satisfy_exact_enclosure_soundness() {
        let mut rng = XorShift64::new(0x5EED_A3EA_5C37_0001);
        let mut iv_hits = [0usize; 5];
        let total_pairs: usize = 3_000;

        for step in 0..total_pairs {
            let regime = step.checked_rem(3).unwrap_or(0);
            let (a_dy, b_dy, a_iv, b_iv) = match regime {
                0 => (
                    rng.next_dyadic(MIN_EXP, MAX_EXP),
                    rng.next_dyadic(MIN_EXP, MAX_EXP),
                    rng.next_interval(MIN_EXP, MAX_EXP),
                    rng.next_interval(MIN_EXP, MAX_EXP),
                ),
                1 => (
                    rng.next_dyadic(-24, 24),
                    rng.next_dyadic(-24, 24),
                    rng.next_interval(-24, 24),
                    rng.next_interval(-24, 24),
                ),
                _ => {
                    let a_d = rng.next_bounded_dyadic(1_000_000, -20, 20);
                    let b_d = rng.next_bounded_dyadic(1_000_000, -20, 20);
                    let a0 = rng.next_bounded_dyadic(1_000_000, -20, 20);
                    let a1 = rng.next_bounded_dyadic(1_000_000, -20, 20);
                    let b0 = rng.next_bounded_dyadic(1_000_000, -20, 20);
                    let b1 = rng.next_bounded_dyadic(1_000_000, -20, 20);
                    let a_i = if dyadic_cmp(a0, a1).expect("valid a") <= 0 {
                        iv(a0, a1)
                    } else {
                        iv(a1, a0)
                    };
                    let b_i = if dyadic_cmp(b0, b1).expect("valid b") <= 0 {
                        iv(b0, b1)
                    } else {
                        iv(b1, b0)
                    };
                    (a_d, b_d, a_i, b_i)
                }
            };
            let _ = verify_dyadic_pair(a_dy, b_dy);
            let h = verify_interval_pair(a_iv, b_iv);
            for (acc, &v) in iv_hits.iter_mut().zip(h.iter()) {
                *acc = acc.saturating_add(v);
            }
        }
        assert!(iv_hits[0] > 2_400, "low iv_neg hits: {}", iv_hits[0]);
        assert!(iv_hits[1] > 2_400, "low iv_add hits: {}", iv_hits[1]);
        assert!(iv_hits[2] > 2_400, "low iv_sub hits: {}", iv_hits[2]);
        assert!(iv_hits[3] > 1_600, "low iv_mul hits: {}", iv_hits[3]);
        assert!(iv_hits[4] > 700, "low iv_div hits: {}", iv_hits[4]);
    }

    #[test]
    fn prng_polynomial_and_derivative_enclosures_sound_across_degrees_0_to_7() {
        let mut rng = XorShift64::new(0x5EED_9017_DE67_0002);
        let mut mod_p_some: usize = 0;
        let mut mod_dp_some: usize = 0;

        // 256 moderate-scale trials x 8 degrees = 2,048 evaluations each for p and p'.
        for _ in 0..256usize {
            let mut coeffs = zero_coeffs();
            for slot in &mut coeffs {
                *slot = rng.next_bounded_dyadic(1_000_000, -12, 4);
            }
            let x0 = rng.next_bounded_dyadic(512, -8, 1);
            let x1 = rng.next_bounded_dyadic(512, -8, 1);
            let x_iv = if dyadic_cmp(x0, x1).expect("valid x") <= 0 {
                iv(x0, x1)
            } else {
                iv(x1, x0)
            };
            let samples = interval_five_samples(x_iv);
            for deg in 0..=MAX_POLY_DEGREE {
                if let Some(p_iv) = poly_eval_iv(&coeffs, deg, x_iv) {
                    mod_p_some = mod_p_some.saturating_add(1);
                    for s in &samples {
                        let exact_p = ExactDyadic::eval_poly_horner(&coeffs, deg, s)
                            .expect("exact poly eval");
                        assert_iv_encloses_exact(p_iv, &exact_p);
                    }
                }
                if let Some(dp_iv) = poly_deriv_eval_iv(&coeffs, deg, x_iv) {
                    mod_dp_some = mod_dp_some.saturating_add(1);
                    for s in &samples {
                        let exact_dp = ExactDyadic::eval_poly_deriv(&coeffs, deg, s)
                            .expect("exact poly deriv eval");
                        assert_iv_encloses_exact(dp_iv, &exact_dp);
                    }
                }
            }
        }
        assert!(
            mod_p_some > 1_900,
            "too few poly_eval_iv Some: {mod_p_some}"
        );
        assert!(
            mod_dp_some > 1_900,
            "too few poly_deriv_eval_iv Some: {mod_dp_some}"
        );

        // 64 extreme-exponent trials x 8 degrees = 512 evaluations over full [-60, 60].
        for _ in 0..64usize {
            let mut coeffs = zero_coeffs();
            for slot in &mut coeffs {
                *slot = rng.next_dyadic(MIN_EXP, MAX_EXP);
            }
            let x_iv = rng.next_interval(MIN_EXP, MAX_EXP);
            let samples = interval_five_samples(x_iv);
            for deg in 0..=MAX_POLY_DEGREE {
                if let Some(p_iv) = poly_eval_iv(&coeffs, deg, x_iv) {
                    for s in &samples {
                        let exact_p = ExactDyadic::eval_poly_horner(&coeffs, deg, s)
                            .expect("exact extreme poly eval");
                        assert_iv_encloses_exact(p_iv, &exact_p);
                    }
                }
                if let Some(dp_iv) = poly_deriv_eval_iv(&coeffs, deg, x_iv) {
                    for s in &samples {
                        let exact_dp = ExactDyadic::eval_poly_deriv(&coeffs, deg, s)
                            .expect("exact extreme poly deriv eval");
                        assert_iv_encloses_exact(dp_iv, &exact_dp);
                    }
                }
            }
        }
    }

    #[test]
    fn blind_audit_regression_irrational_root_and_outward_i128_extremes() {
        // BH-01: irrational root sqrt(2) of p(x) = x^2 - 2 passes both IVT and Krawczyk
        // on coarse [1, 2] and tight [1_482_687/2^20, 1_483_735/2^20], proving downstream
        // formal theorems MUST quantify roots over R (not Q).
        let mut coeffs = zero_coeffs();
        coeffs[0] = d(-2, 0);
        coeffs[2] = d(1, 0);
        assert_eq!(check_ivt_root(&coeffs, 2, d(1, 0), d(2, 0)), Some(true));
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, iv(d(1, 0), d(2, 0)), d(3, -1), d(3, 0)),
            Some(true)
        );
        let tight_a = d(1_482_687, -20);
        let tight_b = d(1_483_735, -20);
        assert_eq!(check_ivt_root(&coeffs, 2, tight_a, tight_b), Some(true));
        assert_eq!(
            check_krawczyk_root(
                &coeffs,
                2,
                iv(tight_a, tight_b),
                d(1_483_211, -20),
                d(2_966_422, -20)
            ),
            Some(true)
        );
        // Verify exact sign change at tight endpoints and no rational root n/k for 1 <= k <= 64.
        let p_a = ExactDyadic::eval_poly_horner(&coeffs, 2, &ExactDyadic::from_dyadic(tight_a))
            .expect("exact p(tight_a)");
        let p_b = ExactDyadic::eval_poly_horner(&coeffs, 2, &ExactDyadic::from_dyadic(tight_b))
            .expect("exact p(tight_b)");
        assert_eq!(p_a.cmp_i8(&ExactDyadic::ZERO), -1);
        assert_eq!(p_b.cmp_i8(&ExactDyadic::ZERO), 1);
        for den in 1u64..=64 {
            let two_den_sq = den
                .checked_mul(den)
                .and_then(|v| v.checked_mul(2))
                .expect("2*d^2");
            for num in den..=den.saturating_mul(2) {
                assert_ne!(num.checked_mul(num), Some(two_den_sq));
            }
        }

        // Exact i128::MIN outward shift boundaries:
        // i128::MIN / 2^127 = -1 exact; i128::MIN / 2^128 = -1/2 -> floor -1, ceil 0.
        assert_eq!(div_pow2_outward(i128::MIN, 126, false), Some(-2));
        assert_eq!(div_pow2_outward(i128::MIN, 126, true), Some(-2));
        assert_eq!(div_pow2_outward(i128::MIN, 127, false), Some(-1));
        assert_eq!(div_pow2_outward(i128::MIN, 127, true), Some(-1));
        assert_eq!(div_pow2_outward(i128::MIN, 128, false), Some(-1));
        assert_eq!(div_pow2_outward(i128::MIN, 128, true), Some(0));
        assert_eq!(
            div_pow2_outward(i128::MIN.saturating_add(1), 127, false),
            Some(-1)
        );
        assert_eq!(
            div_pow2_outward(i128::MIN.saturating_add(1), 127, true),
            Some(0)
        );
        assert_eq!(div_pow2_outward(i128::MAX, 127, false), Some(0));
        assert_eq!(div_pow2_outward(i128::MAX, 127, true), Some(1));

        // Exact pack_i128(i128::MIN, -188..=-187) underflow boundaries:
        // -2^127 * 2^-187 = -2^-60 exact; -2^127 * 2^-188 = -2^-61 -> [-2^-60, 0].
        for exp in -189..=-186 {
            let exact = ExactDyadic::from_i128(i128::MIN, exp);
            let lo = pack_i128(i128::MIN, exp, false);
            let hi = pack_i128(i128::MIN, exp, true);
            assert_outward_pair(&exact, lo, hi);
        }
        assert_eq!(pack_i128(i128::MIN, -187, false), Some(d(-1, MIN_EXP)));
        assert_eq!(pack_i128(i128::MIN, -187, true), Some(d(-1, MIN_EXP)));
        assert_eq!(pack_i128(i128::MIN, -188, false), Some(d(-1, MIN_EXP)));
        assert_eq!(pack_i128(i128::MIN, -188, true), Some(d(0, 0)));
        assert_eq!(
            pack_i128(i128::MIN.saturating_add(1), -187, false),
            Some(d(-1, MIN_EXP))
        );
        assert_eq!(
            pack_i128(i128::MIN.saturating_add(1), -187, true),
            Some(d(0, 0))
        );
    }

    #[test]
    fn blind_audit_regression_l2_closed_interval_noncontractive_and_point_roots() {
        // L-2a: Boundary root p(x) = x - 1 on [1, 2] (and [0, 1]) passes non-strict Krawczyk
        // (while strict IVT rejects because p(1) = 0 is not strictly signed).
        let mut lin = zero_coeffs();
        lin[0] = d(-1, 0);
        lin[1] = d(1, 0);
        assert_eq!(check_ivt_root(&lin, 1, d(1, 0), d(2, 0)), Some(false));
        assert_eq!(
            check_krawczyk_root(&lin, 1, iv(d(1, 0), d(2, 0)), d(1, 0), d(1, 0)),
            Some(true)
        );
        assert_eq!(
            check_krawczyk_root(&lin, 1, iv(d(1, 0), d(2, 0)), d(3, -1), d(2, 0)),
            Some(true)
        );
        assert_eq!(
            check_krawczyk_root(&lin, 1, iv(d(0, 0), d(1, 0)), d(1, 0), d(1, 0)),
            Some(true)
        );
        // Box excluding the boundary root [2, 3] must reject.
        assert_eq!(
            check_krawczyk_root(&lin, 1, iv(d(2, 0), d(3, 0)), d(5, -1), d(1, 0)),
            Some(false)
        );

        // L-2b: Non-contractive Krawczyk map: p(x) = 2x on [-1, 1] with m = 1 gives
        // slope = 1 - p'(X)/m = -1 (|slope| = 1, NOT < 1) and K = [-1, 1] subseteq [-1, 1].
        let mut two_x = zero_coeffs();
        two_x[1] = d(2, 0);
        assert_eq!(
            check_krawczyk_root(&two_x, 1, iv(d(-1, 0), d(1, 0)), d(0, 0), d(1, 0)),
            Some(true)
        );
        assert_eq!(
            check_krawczyk_root(&two_x, 1, iv(d(-1, 0), d(1, 0)), d(1, -1), d(1, 0)),
            Some(true)
        );
        // Shifted p(x) = 2x - 3 has root at 1.5 outside [-1, 1] -> must reject.
        two_x[0] = d(-3, 0);
        assert_eq!(
            check_krawczyk_root(&two_x, 1, iv(d(-1, 0), d(1, 0)), d(0, 0), d(1, 0)),
            Some(false)
        );

        // L-2c: Point root [1, 1] for p(x) = x - 1 passes Krawczyk and rejects IVT.
        assert_eq!(check_ivt_root(&lin, 1, d(1, 0), d(1, 0)), Some(false));
        assert_eq!(
            check_krawczyk_root(&lin, 1, iv(d(1, 0), d(1, 0)), d(1, 0), d(1, 0)),
            Some(true)
        );
        // Non-root point [2, 2] and double point root (x - 1)^2 on [1, 1] must reject.
        assert_eq!(
            check_krawczyk_root(&lin, 1, iv(d(2, 0), d(2, 0)), d(2, 0), d(1, 0)),
            Some(false)
        );
        let mut dbl = zero_coeffs();
        dbl[0] = d(1, 0);
        dbl[1] = d(-2, 0);
        dbl[2] = d(1, 0);
        assert_eq!(
            check_krawczyk_root(&dbl, 2, iv(d(1, 0), d(1, 0)), d(1, 0), d(1, 0)),
            Some(false)
        );
    }

    #[test]
    fn blind_audit_regression_l3_trailing_coeffs_and_non_normalized_zero() {
        // L-3: Polynomials sum strictly over 0..=degree (Finset.range (deg + 1)):
        // invalid exponents in trailing coeffs[deg + 1..] are ignored at degree=2,
        // but fail closed with None when degree includes them (or when coeffs[0] is invalid).
        let mut coeffs = zero_coeffs();
        coeffs[0] = d(-2, 0);
        coeffs[2] = d(1, 0);
        coeffs[3] = d(1, MAX_EXP + 1);
        coeffs[7] = d(-1, MIN_EXP - 1);
        let box_12 = iv(d(1, 0), d(2, 0));
        assert!(poly_eval_iv(&coeffs, 2, box_12).is_some());
        assert!(poly_deriv_eval_iv(&coeffs, 2, box_12).is_some());
        assert_eq!(check_ivt_root(&coeffs, 2, d(1, 0), d(2, 0)), Some(true));
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, box_12, d(3, -1), d(3, 0)),
            Some(true)
        );
        assert_eq!(poly_eval_iv(&coeffs, 3, box_12), None);
        assert_eq!(poly_deriv_eval_iv(&coeffs, 3, box_12), None);
        assert_eq!(check_ivt_root(&coeffs, 3, d(1, 0), d(2, 0)), None);
        assert_eq!(
            check_krawczyk_root(&coeffs, 3, box_12, d(3, -1), d(3, 0)),
            None
        );

        let mut bad_c0 = coeffs;
        bad_c0[0] = d(-2, MAX_EXP + 1);
        assert_eq!(poly_eval_iv(&bad_c0, 2, box_12), None);
        assert_eq!(poly_deriv_eval_iv(&bad_c0, 2, box_12), None);
        assert_eq!(check_ivt_root(&bad_c0, 2, d(1, 0), d(2, 0)), None);
        assert_eq!(
            check_krawczyk_root(&bad_c0, 2, box_12, d(3, -1), d(3, 0)),
            None
        );

        // Non-normalized zero d(0, 60) vs d(0, -60): equal in value, fail-closed as divisor,
        // and invalid-exponent zero still fails closed with None.
        let z_hi = d(0, MAX_EXP);
        let z_lo = d(0, MIN_EXP);
        let z_0 = d(0, 0);
        assert_eq!(dyadic_cmp(z_hi, z_lo), Some(0));
        assert_eq!(dyadic_cmp(z_lo, z_hi), Some(0));
        assert_eq!(dyadic_cmp(z_hi, z_0), Some(0));
        assert_eq!(dyadic_cmp(z_hi, d(1, MIN_EXP)), Some(-1));
        assert_eq!(dyadic_cmp(z_lo, d(-1, MAX_EXP)), Some(1));
        assert_eq!(dyadic_add_lo(z_hi, z_lo), Some(z_0));
        assert_eq!(dyadic_sub_hi(z_hi, z_lo), Some(z_0));
        assert_eq!(dyadic_mul_lo(z_hi, d(i64::MAX, MAX_EXP)), Some(z_0));
        assert_eq!(dyadic_div_lo(z_hi, d(3, MIN_EXP)), Some(z_0));
        assert_eq!(dyadic_div_lo(d(1, 0), z_hi), None);
        assert_eq!(dyadic_div_hi(d(1, 0), z_lo), None);
        assert_eq!(iv_is_valid(iv(z_hi, z_lo)), Some(true));
        assert_eq!(iv_is_valid(iv(z_lo, z_hi)), Some(true));
        assert_eq!(iv_contains(iv(z_hi, z_lo), iv(z_0, z_0)), Some(true));
        assert_eq!(iv_contains_zero(iv(z_hi, z_lo)), Some(true));
        assert_eq!(iv_div(box_12, iv(z_hi, d(1, 0))), None);
        assert_eq!(iv_div(box_12, iv(d(-1, 0), z_lo)), None);
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, box_12, d(3, -1), z_hi),
            None
        );
        assert_eq!(
            check_krawczyk_root(&coeffs, 2, box_12, d(3, -1), z_lo),
            None
        );

        let bad_z = d(0, MAX_EXP + 1);
        assert_eq!(dyadic_cmp(bad_z, z_0), None);
        assert_eq!(dyadic_add_lo(bad_z, z_0), None);
        assert_eq!(dyadic_neg(bad_z), None);
    }
}
