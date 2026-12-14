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
                if round_up { 1 } else { 0 }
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

/// Verifies 1D Intermediate Value Theorem root certificate on `[a, b]`:
/// `a < b` and `p([a,a])` and `p([b,b])` have provably strict opposite signs.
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

/// Verifies 1D Krawczyk root existence/uniqueness certificate on `x_box`:
/// `y_pt in x_box`, `0 not in p'(x_box)`, and
/// `K(X, y) = y - p(y)/m + (1 - p'(X)/m)*(X - y) subseteq X`.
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
        assert_eq!(dyadic_cmp(dyadic_mul_lo(neg_div_lo, d(3, 0)).unwrap(), d(-5, 0)), Some(-1));
        assert_eq!(dyadic_cmp(d(-5, 0), dyadic_mul_hi(neg_div_hi, d(3, 0)).unwrap()), Some(-1));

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
        assert_eq!(dyadic_cmp(dyadic_sub_lo(big, small).unwrap(), big), Some(-1));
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
        assert_eq!(check_krawczyk_root(&coeffs, 2, x_box, y_pt, precond_m), Some(true));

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
        assert_eq!(check_krawczyk_root(&coeffs, 3, x_box, y_pt, precond_m), Some(true));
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
        assert_eq!(check_krawczyk_root(&coeffs, 7, x_box, y_pt, precond_m), Some(true));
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
        assert_eq!(check_ivt_root(&coeffs, 2, no_root_a, no_root_b), Some(false));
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
        assert_eq!(check_ivt_root(&const_coeffs, 0, d(-1, 0), d(1, 0)), Some(false));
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
}

