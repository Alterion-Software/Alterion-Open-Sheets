//! Statistical, mathematical, engineering and financial functions: the
//! distributions, PERCENTILE and QUARTILE, regression, SUBTOTAL and
//! AGGREGATE, base conversion, CONVERT, complex numbers, and depreciation.
//!
//! Each function checks its arguments the way Excel documents: an argument
//! out of range gives the error Excel gives for it.

use std::f64::consts::{PI, SQRT_2};
use std::rc::Rc;

use super::array::{array_arg, array_out};
use super::eval::{Array, Ctx, V, number_text, to_num, to_text};
use super::functions::{Entry, MANY, arg, nums};
use super::parser::Expr;
use crate::value::{CellError, Value, round15};

/// Define a worksheet function from a body returning `Result<T, CellError>`,
/// where T is f64, Value or V.
macro_rules! func {
    ($(#[$doc:meta])* $name:ident($cx:ident, $a:ident) -> $t:ty $body:block) => {
        $(#[$doc])*
        fn $name(
            $cx: &mut crate::formula::eval::Ctx,
            $a: &[crate::formula::parser::Expr],
        ) -> crate::formula::eval::V {
            fn inner(
                $cx: &mut crate::formula::eval::Ctx,
                $a: &[crate::formula::parser::Expr],
            ) -> Result<$t, crate::value::CellError> $body
            crate::formula::stats::wrap(inner($cx, $a))
        }
    };
}
pub(crate) use func;

/// A function's result of any kind as the evaluator's value.
pub(crate) trait IntoV {
    fn into_v(self) -> V;
}

impl IntoV for f64 {
    fn into_v(self) -> V {
        V::num(self)
    }
}

impl IntoV for Value {
    fn into_v(self) -> V {
        V::Val(self)
    }
}

impl IntoV for V {
    fn into_v(self) -> V {
        self
    }
}

pub(crate) fn wrap<T: IntoV>(r: Result<T, CellError>) -> V {
    match r {
        Ok(t) => t.into_v(),
        Err(e) => V::err(e),
    }
}

use CellError::{Div0, NA, Num, Value as Val};

/// A required numeric argument.
fn n(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<f64, CellError> {
    cx.num(&a[i])
}

/// An optional TRUE/FALSE argument.
pub(crate) fn flag(cx: &mut Ctx, a: &[Expr], i: usize, default: bool) -> Result<bool, CellError> {
    match arg(a, i) {
        None => Ok(default),
        Some(e) => cx.boolean(e),
    }
}

/// The numbers of one argument, the way SUM counts them.
fn nums_at(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<Vec<f64>, CellError> {
    nums(cx, &a[i..=i])
}

fn sorted(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

/// Sum of squared deviations from the mean.
fn devsq_of(v: &[f64]) -> f64 {
    let m = mean(v);
    v.iter().map(|x| (x - m) * (x - m)).sum()
}

fn var_of(v: &[f64], sample: bool) -> Result<f64, CellError> {
    let d = if sample { v.len() as f64 - 1.0 } else { v.len() as f64 };
    if v.is_empty() || d <= 0.0 {
        return Err(Div0);
    }
    Ok(devsq_of(v) / d)
}

/// Two ranges of the same size as pairs of numbers, dropping any position
/// where either side is not a number. Different sizes are #N/A.
fn pairs(cx: &mut Ctx, a: &Expr, b: &Expr) -> Result<(Vec<f64>, Vec<f64>), CellError> {
    let (x, y) = (array_arg(cx, a)?, array_arg(cx, b)?);
    if x.data.len() != y.data.len() {
        return Err(NA);
    }
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for (p, q) in x.data.iter().zip(&y.data) {
        match (p, q) {
            (Value::Error(e), _) | (_, Value::Error(e)) => return Err(*e),
            (Value::Number(p), Value::Number(q)) => {
                xs.push(*p);
                ys.push(*q);
            }
            _ => {}
        }
    }
    Ok((xs, ys))
}

/// Every value an A-function (AVERAGEA, MAXA) counts: in a range text is 0
/// and TRUE 1, typed directly text must read as a number.
fn values_a(cx: &mut Ctx, a: &[Expr]) -> Result<Vec<f64>, CellError> {
    let mut out = Vec::new();
    cx.each_value(a, &mut |v, direct| {
        match v {
            Value::Number(x) => out.push(*x),
            Value::Bool(b) => out.push(*b as u8 as f64),
            Value::Error(e) => return Err(*e),
            Value::Text(_) if direct => out.push(to_num(v)?),
            Value::Text(_) => out.push(0.0),
            Value::Empty if direct => out.push(0.0),
            Value::Empty => {}
        }
        Ok(())
    })?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Special functions

const LANCZOS: [f64; 9] = [
    0.999_999_999_999_809_9,
    676.520_368_121_885_1,
    -1_259.139_216_722_402_8,
    771.323_428_777_653_1,
    -176.615_029_162_140_6,
    12.507_343_278_686_905,
    -0.138_571_095_265_720_12,
    9.984_369_578_019_572e-6,
    1.505_632_735_149_311_6e-7,
];

/// ln|Γ(x)|.
fn ln_gamma(x: f64) -> f64 {
    if x < 0.5 {
        return (PI / (PI * x).sin().abs()).ln() - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let t = x + 7.5;
    let mut s = LANCZOS[0];
    for (i, c) in LANCZOS.iter().enumerate().skip(1) {
        s += c / (x + i as f64);
    }
    0.5 * (2.0 * PI).ln() + (x + 0.5) * t.ln() - t + s.ln()
}

/// Γ(x), exact for whole numbers up to 171.
fn gamma_fn(x: f64) -> f64 {
    if x == x.trunc() && (1.0..=171.0).contains(&x) {
        return (1..x as u64).map(|k| k as f64).product();
    }
    if x < 0.5 {
        return PI / ((PI * x).sin() * gamma_fn(1.0 - x));
    }
    ln_gamma(x).exp()
}

const TINY: f64 = 1e-300;

/// The regularized lower incomplete gamma function P(a, x).
fn gamma_p(a: f64, x: f64) -> f64 {
    if x <= 0.0 {
        0.0
    } else if x < a + 1.0 {
        gamma_series(a, x)
    } else {
        1.0 - gamma_cf(a, x)
    }
}

/// The regularized upper incomplete gamma function Q(a, x).
fn gamma_q(a: f64, x: f64) -> f64 {
    if x <= 0.0 {
        1.0
    } else if x < a + 1.0 {
        1.0 - gamma_series(a, x)
    } else {
        gamma_cf(a, x)
    }
}

fn gamma_series(a: f64, x: f64) -> f64 {
    let (mut ap, mut del) = (a, 1.0 / a);
    let mut sum = del;
    for _ in 0..10_000 {
        ap += 1.0;
        del *= x / ap;
        sum += del;
        if del.abs() < sum.abs() * 1e-17 {
            break;
        }
    }
    sum * (-x + a * x.ln() - ln_gamma(a)).exp()
}

fn gamma_cf(a: f64, x: f64) -> f64 {
    let mut b = x + 1.0 - a;
    let mut c = 1.0 / TINY;
    let mut d = 1.0 / b;
    let mut h = d;
    for i in 1..10_000 {
        let an = -(i as f64) * (i as f64 - a);
        b += 2.0;
        d = an * d + b;
        if d.abs() < TINY {
            d = TINY;
        }
        c = b + an / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 1e-17 {
            break;
        }
    }
    (-x + a * x.ln() - ln_gamma(a)).exp() * h
}

/// The regularized incomplete beta function I_x(a, b).
fn beta_i(x: f64, a: f64, b: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bt = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) { bt * beta_cf(x, a, b) / a } else { 1.0 - bt * beta_cf(1.0 - x, b, a) / b }
}

fn beta_cf(x: f64, a: f64, b: f64) -> f64 {
    let (qab, qap, qam) = (a + b, a + 1.0, a - 1.0);
    let clamp = |v: f64| if v.abs() < TINY { TINY } else { v };
    let mut c = 1.0;
    let mut d = 1.0 / clamp(1.0 - qab * x / qap);
    let mut h = d;
    for m in 1..10_000 {
        let m = m as f64;
        let m2 = 2.0 * m;
        let aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 / clamp(1.0 + aa * d);
        c = clamp(1.0 + aa / c);
        h *= d * c;
        let aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 / clamp(1.0 + aa * d);
        c = clamp(1.0 + aa / c);
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 1e-16 {
            break;
        }
    }
    h
}

fn erf(x: f64) -> f64 {
    if x < 0.0 { -gamma_p(0.5, x * x) } else { gamma_p(0.5, x * x) }
}

fn erfc(x: f64) -> f64 {
    if x < 0.0 { 1.0 + gamma_p(0.5, x * x) } else { gamma_q(0.5, x * x) }
}

fn norm_cdf(z: f64) -> f64 {
    0.5 * erfc(-z / SQRT_2)
}

fn norm_pdf(z: f64) -> f64 {
    (-0.5 * z * z).exp() / (2.0 * PI).sqrt()
}

/// The standard normal quantile: Acklam's approximation polished by Halley
/// steps to full precision.
fn norm_inv(p: f64) -> f64 {
    const A: [f64; 6] = [-3.969683028665376e1, 2.209460984245205e2, -2.759285104469687e2, 1.38357751867269e2, -3.066479806614716e1, 2.506628277459239];
    const B: [f64; 5] = [-5.447609879822406e1, 1.615858368580409e2, -1.556989798598866e2, 6.680131188771972e1, -1.328068155288572e1];
    const C: [f64; 6] = [-7.784894002430293e-3, -3.223964580411365e-1, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783];
    const D: [f64; 4] = [7.784695709041462e-3, 3.224671290700398e-1, 2.445134137142996, 3.754408661907416];
    let tail = |q: f64| (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5]) / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0);
    let mut x = if p < 0.02425 {
        tail((-2.0 * p.ln()).sqrt())
    } else if p > 1.0 - 0.02425 {
        -tail((-2.0 * (1.0 - p).ln()).sqrt())
    } else {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    };
    for _ in 0..2 {
        let e = norm_cdf(x) - p;
        let u = e * (2.0 * PI).sqrt() * (x * x / 2.0).exp();
        x -= u / (1.0 + x * u / 2.0);
    }
    x
}

/// The x where an increasing `cdf` reaches `p`, by bisection from [lo, hi],
/// widening hi while it is too small.
fn invert(cdf: impl Fn(f64) -> f64, p: f64, mut lo: f64, mut hi: f64) -> Result<f64, CellError> {
    let mut grow = 0;
    while cdf(hi) < p {
        lo = hi;
        hi *= 2.0;
        grow += 1;
        if grow > 1100 {
            return Err(NA);
        }
    }
    for _ in 0..400 {
        let mid = 0.5 * (lo + hi);
        if mid <= lo || mid >= hi {
            break;
        }
        if cdf(mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(0.5 * (lo + hi))
}

/// Student's t: P(T <= t) for `df` degrees of freedom.
fn t_cdf(t: f64, df: f64) -> f64 {
    1.0 - t_upper(t, df)
}

fn t_pdf(t: f64, df: f64) -> f64 {
    (ln_gamma((df + 1.0) / 2.0) - ln_gamma(df / 2.0)).exp() / (df * PI).sqrt() * (1.0 + t * t / df).powf(-(df + 1.0) / 2.0)
}

/// The upper tail P(T > t), accurate far out.
fn t_upper(t: f64, df: f64) -> f64 {
    if t >= 0.0 { 0.5 * beta_i(df / (df + t * t), df / 2.0, 0.5) } else { 1.0 - t_upper(-t, df) }
}

fn t_inv(p: f64, df: f64) -> Result<f64, CellError> {
    if p == 0.5 {
        return Ok(0.0);
    }
    if p < 0.5 {
        return t_inv(1.0 - p, df).map(|x| -x);
    }
    // Searched on the upper tail, for precision.
    invert(|x| -t_upper(x, df), -(1.0 - p), 0.0, 1.0)
}

fn chi_cdf(x: f64, df: f64) -> f64 {
    gamma_p(df / 2.0, x / 2.0)
}

fn chi_upper(x: f64, df: f64) -> f64 {
    gamma_q(df / 2.0, x / 2.0)
}

fn gamma_pdf(x: f64, alpha: f64, beta: f64) -> f64 {
    if x == 0.0 {
        return if alpha < 1.0 {
            f64::INFINITY
        } else if alpha == 1.0 {
            1.0 / beta
        } else {
            0.0
        };
    }
    ((alpha - 1.0) * x.ln() - x / beta - ln_gamma(alpha) - alpha * beta.ln()).exp()
}

fn f_cdf(x: f64, d1: f64, d2: f64) -> f64 {
    if x <= 0.0 { 0.0 } else { beta_i(d1 * x / (d1 * x + d2), d1 / 2.0, d2 / 2.0) }
}

fn f_upper(x: f64, d1: f64, d2: f64) -> f64 {
    if x <= 0.0 { 1.0 } else { beta_i(d2 / (d2 + d1 * x), d2 / 2.0, d1 / 2.0) }
}

fn f_pdf(x: f64, d1: f64, d2: f64) -> f64 {
    if x == 0.0 {
        return if d1 < 2.0 {
            f64::INFINITY
        } else if d1 == 2.0 {
            1.0
        } else {
            0.0
        };
    }
    let ln = 0.5 * (d1 * (d1 * x).ln() + d2 * d2.ln() - (d1 + d2) * (d1 * x + d2).ln()) - x.ln() - (ln_gamma(d1 / 2.0) + ln_gamma(d2 / 2.0) - ln_gamma((d1 + d2) / 2.0));
    ln.exp()
}

fn ln_choose(n: f64, k: f64) -> f64 {
    ln_gamma(n + 1.0) - ln_gamma(k + 1.0) - ln_gamma(n - k + 1.0)
}

/// n choose k for whole numbers, exact while it fits.
fn choose(n: f64, k: f64) -> f64 {
    let k = k.min(n - k);
    let mut r = 1.0;
    let mut i = 0.0;
    while i < k {
        r = r * (n - i) / (i + 1.0);
        i += 1.0;
    }
    r.round()
}

fn binom_pmf(k: f64, n: f64, p: f64) -> f64 {
    if p == 0.0 {
        return if k == 0.0 { 1.0 } else { 0.0 };
    }
    if p == 1.0 {
        return if k == n { 1.0 } else { 0.0 };
    }
    (ln_choose(n, k) + k * p.ln() + (n - k) * (1.0 - p).ln()).exp()
}

fn binom_sum(from: f64, to: f64, n: f64, p: f64) -> f64 {
    let mut s = 0.0;
    let mut i = from;
    while i <= to {
        s += binom_pmf(i, n, p);
        i += 1.0;
    }
    s.min(1.0)
}

// ---------------------------------------------------------------------------
// Normal family

func!(norm_dist(cx, a) -> f64 {
    let (x, m, sd, cum) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, cx.boolean(&a[3])?);
    if sd <= 0.0 {
        return Err(Num);
    }
    let z = (x - m) / sd;
    Ok(if cum { norm_cdf(z) } else { norm_pdf(z) / sd })
});

func!(norm_inv_fn(cx, a) -> f64 {
    let (p, m, sd) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    if p <= 0.0 || p >= 1.0 || sd <= 0.0 {
        return Err(Num);
    }
    Ok(m + sd * norm_inv(p))
});

func!(norm_s_dist(cx, a) -> f64 {
    let (z, cum) = (n(cx, a, 0)?, cx.boolean(&a[1])?);
    Ok(if cum { norm_cdf(z) } else { norm_pdf(z) })
});

func!(normsdist(cx, a) -> f64 { Ok(norm_cdf(n(cx, a, 0)?)) });

func!(norm_s_inv(cx, a) -> f64 {
    let p = n(cx, a, 0)?;
    if p <= 0.0 || p >= 1.0 {
        return Err(Num);
    }
    Ok(norm_inv(p))
});

func!(lognorm_dist(cx, a) -> f64 {
    let (x, m, sd) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    let cum = flag(cx, a, 3, true)?;
    if x <= 0.0 || sd <= 0.0 {
        return Err(Num);
    }
    let z = (x.ln() - m) / sd;
    Ok(if cum { norm_cdf(z) } else { norm_pdf(z) / (x * sd) })
});

func!(lognorm_inv(cx, a) -> f64 {
    let (p, m, sd) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    if p <= 0.0 || p >= 1.0 || sd <= 0.0 {
        return Err(Num);
    }
    Ok((m + sd * norm_inv(p)).exp())
});

func!(standardize(cx, a) -> f64 {
    let (x, m, sd) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    if sd <= 0.0 {
        return Err(Num);
    }
    Ok((x - m) / sd)
});

func!(phi(cx, a) -> f64 { Ok(norm_pdf(n(cx, a, 0)?)) });

func!(gauss(cx, a) -> f64 { Ok(norm_cdf(n(cx, a, 0)?) - 0.5) });

func!(fisher(cx, a) -> f64 {
    let x = n(cx, a, 0)?;
    if x <= -1.0 || x >= 1.0 {
        return Err(Num);
    }
    Ok(0.5 * ((1.0 + x) / (1.0 - x)).ln())
});

func!(fisherinv(cx, a) -> f64 { Ok(n(cx, a, 0)?.tanh()) });

/// CONFIDENCE.NORM and CONFIDENCE.T's arguments: alpha, deviation, size.
fn confidence_args(cx: &mut Ctx, a: &[Expr]) -> Result<(f64, f64, f64), CellError> {
    let (alpha, sd, size) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?.trunc());
    if alpha <= 0.0 || alpha >= 1.0 || sd <= 0.0 || size < 1.0 {
        return Err(Num);
    }
    Ok((alpha, sd, size))
}

func!(confidence_norm(cx, a) -> f64 {
    let (alpha, sd, size) = confidence_args(cx, a)?;
    Ok(-norm_inv(alpha / 2.0) * sd / size.sqrt())
});

func!(confidence_t(cx, a) -> f64 {
    let (alpha, sd, size) = confidence_args(cx, a)?;
    if size == 1.0 {
        return Err(Div0);
    }
    Ok(t_inv(1.0 - alpha / 2.0, size - 1.0)? * sd / size.sqrt())
});

// ---------------------------------------------------------------------------
// t, chi-squared and F

/// Degrees of freedom, truncated as Excel does: 1 to 10^10.
fn dof(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<f64, CellError> {
    let d = n(cx, a, i)?.trunc();
    if !(1.0..=1e10).contains(&d) { Err(Num) } else { Ok(d) }
}

func!(t_dist(cx, a) -> f64 {
    let (x, df, cum) = (n(cx, a, 0)?, dof(cx, a, 1)?, cx.boolean(&a[2])?);
    Ok(if cum { t_cdf(x, df) } else { t_pdf(x, df) })
});

func!(t_dist_rt(cx, a) -> f64 {
    let (x, df) = (n(cx, a, 0)?, dof(cx, a, 1)?);
    Ok(t_upper(x, df))
});

func!(t_dist_2t(cx, a) -> f64 {
    let (x, df) = (n(cx, a, 0)?, dof(cx, a, 1)?);
    if x < 0.0 {
        return Err(Num);
    }
    Ok((2.0 * t_upper(x, df)).min(1.0))
});

func!(tdist(cx, a) -> f64 {
    let (x, df, tails) = (n(cx, a, 0)?, dof(cx, a, 1)?, n(cx, a, 2)?.trunc());
    if x < 0.0 || (tails != 1.0 && tails != 2.0) {
        return Err(Num);
    }
    Ok((tails * t_upper(x, df)).min(1.0))
});

func!(t_inv_fn(cx, a) -> f64 {
    let (p, df) = (n(cx, a, 0)?, dof(cx, a, 1)?);
    if p <= 0.0 || p >= 1.0 {
        return Err(Num);
    }
    t_inv(p, df)
});

func!(t_inv_2t(cx, a) -> f64 {
    let (p, df) = (n(cx, a, 0)?, dof(cx, a, 1)?);
    if p <= 0.0 || p > 1.0 {
        return Err(Num);
    }
    t_inv(1.0 - p / 2.0, df)
});

/// T.TEST's statistic and degrees of freedom: paired (1), two samples with
/// equal variance (2) or unequal variance (3).
fn t_statistic(cx: &mut Ctx, a: &[Expr], kind: f64) -> Result<(f64, f64), CellError> {
    if kind == 1.0 {
        let (x, y) = pairs(cx, &a[0], &a[1])?;
        let d: Vec<f64> = x.iter().zip(&y).map(|(p, q)| p - q).collect();
        if d.len() < 2 {
            return Err(Div0);
        }
        let sd = var_of(&d, true)?.sqrt();
        if sd == 0.0 {
            return Err(Div0);
        }
        return Ok((mean(&d) / (sd / (d.len() as f64).sqrt()), d.len() as f64 - 1.0));
    }
    let (x, y) = (nums_at(cx, a, 0)?, nums_at(cx, a, 1)?);
    if x.len() < 2 || y.len() < 2 {
        return Err(Div0);
    }
    let (n1, n2) = (x.len() as f64, y.len() as f64);
    let (v1, v2) = (var_of(&x, true)?, var_of(&y, true)?);
    let diff = mean(&x) - mean(&y);
    if kind == 2.0 {
        let pooled = ((n1 - 1.0) * v1 + (n2 - 1.0) * v2) / (n1 + n2 - 2.0);
        let se = (pooled * (1.0 / n1 + 1.0 / n2)).sqrt();
        if se == 0.0 {
            return Err(Div0);
        }
        return Ok((diff / se, n1 + n2 - 2.0));
    }
    let (s1, s2) = (v1 / n1, v2 / n2);
    if s1 + s2 == 0.0 {
        return Err(Div0);
    }
    let df = (s1 + s2).powi(2) / (s1 * s1 / (n1 - 1.0) + s2 * s2 / (n2 - 1.0));
    Ok((diff / (s1 + s2).sqrt(), df))
}

func!(t_test(cx, a) -> f64 {
    let (tails, kind) = (n(cx, a, 2)?.trunc(), n(cx, a, 3)?.trunc());
    if (tails != 1.0 && tails != 2.0) || !(1.0..=3.0).contains(&kind) {
        return Err(Num);
    }
    let (t, df) = t_statistic(cx, a, kind)?;
    Ok((tails * t_upper(t.abs(), df)).min(1.0))
});

func!(chisq_dist(cx, a) -> f64 {
    let (x, df, cum) = (n(cx, a, 0)?, dof(cx, a, 1)?, cx.boolean(&a[2])?);
    if x < 0.0 {
        return Err(Num);
    }
    Ok(if cum { chi_cdf(x, df) } else { gamma_pdf(x, df / 2.0, 2.0) })
});

func!(chisq_dist_rt(cx, a) -> f64 {
    let (x, df) = (n(cx, a, 0)?, dof(cx, a, 1)?);
    if x < 0.0 {
        return Err(Num);
    }
    Ok(chi_upper(x, df))
});

func!(chisq_inv(cx, a) -> f64 {
    let (p, df) = (n(cx, a, 0)?, dof(cx, a, 1)?);
    if !(0.0..1.0).contains(&p) {
        return Err(Num);
    }
    if p == 0.0 {
        return Ok(0.0);
    }
    invert(|x| chi_cdf(x, df), p, 0.0, df)
});

func!(chisq_inv_rt(cx, a) -> f64 {
    let (p, df) = (n(cx, a, 0)?, dof(cx, a, 1)?);
    if p <= 0.0 || p > 1.0 {
        return Err(Num);
    }
    if p == 1.0 {
        return Ok(0.0);
    }
    invert(|x| -chi_upper(x, df), -p, 0.0, df)
});

func!(chisq_test(cx, a) -> f64 {
    let (obs, exp) = (array_arg(cx, &a[0])?, array_arg(cx, &a[1])?);
    if obs.rows != exp.rows || obs.cols != exp.cols {
        return Err(NA);
    }
    let mut chi = 0.0;
    for (o, e) in obs.data.iter().zip(&exp.data) {
        match (o, e) {
            (Value::Error(x), _) | (_, Value::Error(x)) => return Err(*x),
            (Value::Number(o), Value::Number(e)) => {
                if *e == 0.0 {
                    return Err(Div0);
                }
                chi += (o - e) * (o - e) / e;
            }
            _ => {}
        }
    }
    let df = if obs.rows > 1 && obs.cols > 1 { (obs.rows - 1) * (obs.cols - 1) } else { obs.rows * obs.cols - 1 };
    if df == 0 {
        return Err(NA);
    }
    Ok(chi_upper(chi, df as f64))
});

func!(f_dist(cx, a) -> f64 {
    let (x, d1, d2, cum) = (n(cx, a, 0)?, dof(cx, a, 1)?, dof(cx, a, 2)?, cx.boolean(&a[3])?);
    if x < 0.0 {
        return Err(Num);
    }
    Ok(if cum { f_cdf(x, d1, d2) } else { f_pdf(x, d1, d2) })
});

func!(f_dist_rt(cx, a) -> f64 {
    let (x, d1, d2) = (n(cx, a, 0)?, dof(cx, a, 1)?, dof(cx, a, 2)?);
    if x < 0.0 {
        return Err(Num);
    }
    Ok(f_upper(x, d1, d2))
});

func!(f_inv(cx, a) -> f64 {
    let (p, d1, d2) = (n(cx, a, 0)?, dof(cx, a, 1)?, dof(cx, a, 2)?);
    if !(0.0..1.0).contains(&p) {
        return Err(Num);
    }
    if p == 0.0 {
        return Ok(0.0);
    }
    invert(|x| f_cdf(x, d1, d2), p, 0.0, 1.0)
});

func!(f_inv_rt(cx, a) -> f64 {
    let (p, d1, d2) = (n(cx, a, 0)?, dof(cx, a, 1)?, dof(cx, a, 2)?);
    if p <= 0.0 || p > 1.0 {
        return Err(Num);
    }
    if p == 1.0 {
        return Ok(0.0);
    }
    invert(|x| -f_upper(x, d1, d2), -p, 0.0, 1.0)
});

func!(f_test(cx, a) -> f64 {
    let (x, y) = (nums_at(cx, a, 0)?, nums_at(cx, a, 1)?);
    if x.len() < 2 || y.len() < 2 {
        return Err(Div0);
    }
    let (v1, v2) = (var_of(&x, true)?, var_of(&y, true)?);
    if v1 == 0.0 || v2 == 0.0 {
        return Err(Div0);
    }
    let (d1, d2) = (x.len() as f64 - 1.0, y.len() as f64 - 1.0);
    let f = v1 / v2;
    Ok((2.0 * f_cdf(f, d1, d2).min(f_upper(f, d1, d2))).min(1.0))
});

func!(z_test(cx, a) -> f64 {
    let v = nums_at(cx, a, 0)?;
    let x = n(cx, a, 1)?;
    if v.is_empty() {
        return Err(NA);
    }
    let sigma = match arg(a, 2) {
        Some(e) => cx.num(e)?,
        None => var_of(&v, true)?.sqrt(),
    };
    if sigma == 0.0 {
        return Err(Div0);
    }
    Ok(1.0 - norm_cdf((mean(&v) - x) / (sigma / (v.len() as f64).sqrt())))
});

// ---------------------------------------------------------------------------
// Other continuous distributions

func!(expon_dist(cx, a) -> f64 {
    let (x, l, cum) = (n(cx, a, 0)?, n(cx, a, 1)?, cx.boolean(&a[2])?);
    if x < 0.0 || l <= 0.0 {
        return Err(Num);
    }
    Ok(if cum { 1.0 - (-l * x).exp() } else { l * (-l * x).exp() })
});

func!(gamma_dist(cx, a) -> f64 {
    let (x, al, be, cum) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, cx.boolean(&a[3])?);
    if x < 0.0 || al <= 0.0 || be <= 0.0 {
        return Err(Num);
    }
    Ok(if cum { gamma_p(al, x / be) } else { gamma_pdf(x, al, be) })
});

func!(gamma_inv(cx, a) -> f64 {
    let (p, al, be) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    if !(0.0..1.0).contains(&p) || al <= 0.0 || be <= 0.0 {
        return Err(Num);
    }
    if p == 0.0 {
        return Ok(0.0);
    }
    invert(|x| gamma_p(al, x / be), p, 0.0, al * be)
});

func!(gamma(cx, a) -> f64 {
    let x = n(cx, a, 0)?;
    if x == 0.0 || (x < 0.0 && x == x.trunc()) {
        return Err(Num);
    }
    Ok(gamma_fn(x))
});

func!(gammaln(cx, a) -> f64 {
    let x = n(cx, a, 0)?;
    if x <= 0.0 {
        return Err(Num);
    }
    Ok(ln_gamma(x))
});

/// The optional lower and upper bounds of BETA.DIST and BETA.INV.
fn beta_bounds(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<(f64, f64), CellError> {
    let lo = cx.num_or(a, i, 0.0)?;
    let hi = cx.num_or(a, i + 1, 1.0)?;
    if lo >= hi {
        return Err(Num);
    }
    Ok((lo, hi))
}

func!(beta_dist(cx, a) -> f64 {
    let (x, al, be, cum) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, cx.boolean(&a[3])?);
    let (lo, hi) = beta_bounds(cx, a, 4)?;
    if al <= 0.0 || be <= 0.0 || x < lo || x > hi {
        return Err(Num);
    }
    let y = (x - lo) / (hi - lo);
    if cum {
        return Ok(beta_i(y, al, be));
    }
    let ln = (al - 1.0) * y.ln() + (be - 1.0) * (1.0 - y).ln() - (ln_gamma(al) + ln_gamma(be) - ln_gamma(al + be));
    Ok(ln.exp() / (hi - lo))
});

func!(betadist(cx, a) -> f64 {
    let (x, al, be) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    let (lo, hi) = beta_bounds(cx, a, 3)?;
    if al <= 0.0 || be <= 0.0 || x < lo || x > hi {
        return Err(Num);
    }
    Ok(beta_i((x - lo) / (hi - lo), al, be))
});

func!(beta_inv(cx, a) -> f64 {
    let (p, al, be) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    let (lo, hi) = beta_bounds(cx, a, 3)?;
    if p <= 0.0 || p > 1.0 || al <= 0.0 || be <= 0.0 {
        return Err(Num);
    }
    let (mut l, mut h) = (0.0, 1.0);
    for _ in 0..200 {
        let m = 0.5 * (l + h);
        if beta_i(m, al, be) < p {
            l = m;
        } else {
            h = m;
        }
    }
    Ok(lo + 0.5 * (l + h) * (hi - lo))
});

func!(weibull_dist(cx, a) -> f64 {
    let (x, al, be, cum) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, cx.boolean(&a[3])?);
    if x < 0.0 || al <= 0.0 || be <= 0.0 {
        return Err(Num);
    }
    let r = (x / be).powf(al);
    Ok(if cum { 1.0 - (-r).exp() } else { al / be.powf(al) * x.powf(al - 1.0) * (-r).exp() })
});

// ---------------------------------------------------------------------------
// Discrete distributions

func!(binom_dist(cx, a) -> f64 {
    let (s, t, p, cum) = (n(cx, a, 0)?.trunc(), n(cx, a, 1)?.trunc(), n(cx, a, 2)?, cx.boolean(&a[3])?);
    if s < 0.0 || s > t || !(0.0..=1.0).contains(&p) {
        return Err(Num);
    }
    Ok(if cum { binom_sum(0.0, s, t, p) } else { binom_pmf(s, t, p) })
});

func!(binom_dist_range(cx, a) -> f64 {
    let (t, p, s) = (n(cx, a, 0)?.trunc(), n(cx, a, 1)?, n(cx, a, 2)?.trunc());
    let s2 = match arg(a, 3) {
        Some(e) => cx.num(e)?.trunc(),
        None => s,
    };
    if t < 0.0 || !(0.0..=1.0).contains(&p) || s < 0.0 || s > t || s2 < s || s2 > t {
        return Err(Num);
    }
    Ok(binom_sum(s, s2, t, p))
});

func!(binom_inv(cx, a) -> f64 {
    let (t, p, alpha) = (n(cx, a, 0)?.trunc(), n(cx, a, 1)?, n(cx, a, 2)?);
    if t < 0.0 || !(0.0..=1.0).contains(&p) || !(0.0..=1.0).contains(&alpha) {
        return Err(Num);
    }
    let mut sum = 0.0;
    let mut k = 0.0;
    while k <= t {
        sum += binom_pmf(k, t, p);
        if sum >= alpha * (1.0 - 1e-15) {
            return Ok(k);
        }
        k += 1.0;
    }
    Ok(t)
});

func!(negbinom_dist(cx, a) -> f64 {
    let (f, s, p) = (n(cx, a, 0)?.trunc(), n(cx, a, 1)?.trunc(), n(cx, a, 2)?);
    let cum = flag(cx, a, 3, false)?;
    if f < 0.0 || s < 1.0 || !(0.0..=1.0).contains(&p) {
        return Err(Num);
    }
    if cum {
        return Ok(beta_i(p, s, f + 1.0));
    }
    Ok((ln_choose(f + s - 1.0, s - 1.0) + s * p.ln() + f * (1.0 - p).ln()).exp())
});

func!(hypgeom_dist(cx, a) -> f64 {
    let (s, ns, m, np) = (n(cx, a, 0)?.trunc(), n(cx, a, 1)?.trunc(), n(cx, a, 2)?.trunc(), n(cx, a, 3)?.trunc());
    let cum = flag(cx, a, 4, false)?;
    if s < 0.0 || s > ns || s > m || ns <= 0.0 || ns > np || m <= 0.0 || m > np || s < ns - np + m {
        return Err(Num);
    }
    let pmf = |k: f64| (ln_choose(m, k) + ln_choose(np - m, ns - k) - ln_choose(np, ns)).exp();
    if !cum {
        return Ok(pmf(s));
    }
    let mut sum = 0.0;
    let mut k = (ns - np + m).max(0.0);
    while k <= s {
        sum += pmf(k);
        k += 1.0;
    }
    Ok(sum.min(1.0))
});

func!(poisson_dist(cx, a) -> f64 {
    let (x, m, cum) = (n(cx, a, 0)?.trunc(), n(cx, a, 1)?, cx.boolean(&a[2])?);
    if x < 0.0 || m < 0.0 {
        return Err(Num);
    }
    if cum {
        return Ok(gamma_q(x + 1.0, m));
    }
    if m == 0.0 {
        return Ok(if x == 0.0 { 1.0 } else { 0.0 });
    }
    Ok((x * m.ln() - m - ln_gamma(x + 1.0)).exp())
});

/// PERMUT, COMBIN and the rest take whole numbers, none negative, the
/// first at least the second.
fn count_args(cx: &mut Ctx, a: &[Expr], ordered: bool) -> Result<(f64, f64), CellError> {
    let (t, k) = (n(cx, a, 0)?.trunc(), n(cx, a, 1)?.trunc());
    if t < 0.0 || k < 0.0 || (ordered && t < k) {
        return Err(Num);
    }
    Ok((t, k))
}

func!(permut(cx, a) -> f64 {
    let (t, k) = count_args(cx, a, true)?;
    let mut r = 1.0;
    let mut i = 0.0;
    while i < k {
        r *= t - i;
        i += 1.0;
    }
    Ok(r)
});

func!(permutationa(cx, a) -> f64 {
    let (t, k) = count_args(cx, a, false)?;
    Ok(t.powf(k))
});

func!(combin(cx, a) -> f64 {
    let (t, k) = count_args(cx, a, true)?;
    Ok(choose(t, k))
});

func!(combina(cx, a) -> f64 {
    let (t, k) = count_args(cx, a, true)?;
    if t == 0.0 && k == 0.0 {
        return Ok(1.0);
    }
    Ok(choose(t + k - 1.0, k))
});

// ---------------------------------------------------------------------------
// Descriptive statistics

func!(avedev(cx, a) -> f64 {
    let v = nums(cx, a)?;
    if v.is_empty() {
        return Err(Num);
    }
    let m = mean(&v);
    Ok(v.iter().map(|x| (x - m).abs()).sum::<f64>() / v.len() as f64)
});

func!(devsq(cx, a) -> f64 {
    let v = nums(cx, a)?;
    if v.is_empty() {
        return Err(Num);
    }
    Ok(devsq_of(&v))
});

func!(geomean(cx, a) -> f64 {
    let v = nums(cx, a)?;
    if v.is_empty() || v.iter().any(|&x| x <= 0.0) {
        return Err(Num);
    }
    Ok((v.iter().map(|x| x.ln()).sum::<f64>() / v.len() as f64).exp())
});

func!(harmean(cx, a) -> f64 {
    let v = nums(cx, a)?;
    if v.is_empty() || v.iter().any(|&x| x <= 0.0) {
        return Err(Num);
    }
    Ok(v.len() as f64 / v.iter().map(|x| 1.0 / x).sum::<f64>())
});

func!(trimmean(cx, a) -> f64 {
    let v = sorted(nums_at(cx, a, 0)?);
    let pct = n(cx, a, 1)?;
    if !(0.0..1.0).contains(&pct) || v.is_empty() {
        return Err(Num);
    }
    let k = ((v.len() as f64 * pct) / 2.0).floor() as usize;
    Ok(mean(&v[k..v.len() - k]))
});

/// Mean and sample standard deviation, needing `min` values and some
/// spread, else #DIV/0!.
fn spread(v: &[f64], min: usize, sample: bool) -> Result<(f64, f64), CellError> {
    if v.len() < min {
        return Err(Div0);
    }
    let s = var_of(v, sample)?.sqrt();
    if s == 0.0 {
        return Err(Div0);
    }
    Ok((mean(v), s))
}

func!(kurt(cx, a) -> f64 {
    let v = nums(cx, a)?;
    let (m, s) = spread(&v, 4, true)?;
    let k = v.len() as f64;
    let sum: f64 = v.iter().map(|x| ((x - m) / s).powi(4)).sum();
    Ok(k * (k + 1.0) / ((k - 1.0) * (k - 2.0) * (k - 3.0)) * sum - 3.0 * (k - 1.0).powi(2) / ((k - 2.0) * (k - 3.0)))
});

func!(skew(cx, a) -> f64 {
    let v = nums(cx, a)?;
    let (m, s) = spread(&v, 3, true)?;
    let k = v.len() as f64;
    Ok(k / ((k - 1.0) * (k - 2.0)) * v.iter().map(|x| ((x - m) / s).powi(3)).sum::<f64>())
});

func!(skew_p(cx, a) -> f64 {
    let v = nums(cx, a)?;
    let (m, s) = spread(&v, 1, false)?;
    Ok(v.iter().map(|x| ((x - m) / s).powi(3)).sum::<f64>() / v.len() as f64)
});

/// The most frequent values in order of first appearance, or #N/A when no
/// value repeats.
fn modes(v: &[f64]) -> Result<Vec<f64>, CellError> {
    let mut counts: Vec<(f64, usize)> = Vec::new();
    for &x in v {
        match counts.iter_mut().find(|(y, _)| round15(*y) == round15(x)) {
            Some((_, c)) => *c += 1,
            None => counts.push((x, 1)),
        }
    }
    let best = counts.iter().map(|c| c.1).max().unwrap_or(0);
    if best < 2 {
        return Err(NA);
    }
    Ok(counts.into_iter().filter(|c| c.1 == best).map(|c| c.0).collect())
}

func!(mode_sngl(cx, a) -> f64 { Ok(modes(&nums(cx, a)?)?[0]) });

func!(mode_mult(cx, a) -> V {
    let m = modes(&nums(cx, a)?)?;
    Ok(array_out(m.len(), 1, m.into_iter().map(Value::Number).collect()))
});

func!(averagea(cx, a) -> f64 {
    let v = values_a(cx, a)?;
    if v.is_empty() {
        return Err(Div0);
    }
    Ok(mean(&v))
});

func!(maxa(cx, a) -> f64 { Ok(values_a(cx, a)?.into_iter().reduce(f64::max).unwrap_or(0.0)) });

func!(mina(cx, a) -> f64 { Ok(values_a(cx, a)?.into_iter().reduce(f64::min).unwrap_or(0.0)) });

func!(stdeva(cx, a) -> f64 { Ok(var_of(&values_a(cx, a)?, true)?.sqrt()) });

func!(stdevpa(cx, a) -> f64 { Ok(var_of(&values_a(cx, a)?, false)?.sqrt()) });

func!(vara(cx, a) -> f64 { var_of(&values_a(cx, a)?, true) });

func!(varpa(cx, a) -> f64 { var_of(&values_a(cx, a)?, false) });

// ---------------------------------------------------------------------------
// Percentiles and ranks

fn interpolate(v: &[f64], h: f64) -> f64 {
    let lo = h.floor() as usize;
    let f = h - lo as f64;
    if lo + 1 < v.len() { v[lo] + f * (v[lo + 1] - v[lo]) } else { v[lo] }
}

fn percentile_inc(v: &[f64], k: f64) -> Result<f64, CellError> {
    if v.is_empty() || !(0.0..=1.0).contains(&k) {
        return Err(Num);
    }
    Ok(interpolate(v, k * (v.len() - 1) as f64))
}

fn percentile_exc(v: &[f64], k: f64) -> Result<f64, CellError> {
    let h = k * (v.len() as f64 + 1.0);
    if v.is_empty() || k <= 0.0 || k >= 1.0 || h < 1.0 || h > v.len() as f64 {
        return Err(Num);
    }
    Ok(interpolate(v, h - 1.0))
}

fn quartile_inc(v: &[f64], q: f64) -> Result<f64, CellError> {
    let q = q.trunc();
    if !(0.0..=4.0).contains(&q) {
        return Err(Num);
    }
    percentile_inc(v, q / 4.0)
}

fn quartile_exc(v: &[f64], q: f64) -> Result<f64, CellError> {
    let q = q.trunc();
    if q <= 0.0 || q >= 4.0 {
        return Err(Num);
    }
    percentile_exc(v, q / 4.0)
}

/// The sorted numbers of the first argument and the second as a number.
fn data_and_k(cx: &mut Ctx, a: &[Expr]) -> Result<(Vec<f64>, f64), CellError> {
    let v = sorted(nums_at(cx, a, 0)?);
    Ok((v, n(cx, a, 1)?))
}

func!(percentile_inc_fn(cx, a) -> f64 {
    let (v, k) = data_and_k(cx, a)?;
    percentile_inc(&v, k)
});

func!(percentile_exc_fn(cx, a) -> f64 {
    let (v, k) = data_and_k(cx, a)?;
    percentile_exc(&v, k)
});

func!(quartile_inc_fn(cx, a) -> f64 {
    let (v, k) = data_and_k(cx, a)?;
    quartile_inc(&v, k)
});

func!(quartile_exc_fn(cx, a) -> f64 {
    let (v, k) = data_and_k(cx, a)?;
    quartile_exc(&v, k)
});

/// PERCENTRANK: the position of x in the sorted data, interpolated, as a
/// fraction, cut (not rounded) to `significance` digits.
fn percentrank(cx: &mut Ctx, a: &[Expr], exclusive: bool) -> Result<f64, CellError> {
    let (v, x) = data_and_k(cx, a)?;
    let sig = cx.num_or(a, 2, 3.0)?.trunc();
    if v.is_empty() || sig < 1.0 {
        return Err(Num);
    }
    let len = v.len();
    if x < v[0] || x > v[len - 1] {
        return Err(NA);
    }
    let below = v.iter().filter(|&&y| y < x).count();
    let pos = if v[below] == x {
        below as f64
    } else {
        let i = below - 1;
        i as f64 + (x - v[i]) / (v[i + 1] - v[i])
    };
    let r = if exclusive {
        (pos + 1.0) / (len as f64 + 1.0)
    } else if len == 1 {
        1.0
    } else {
        pos / (len as f64 - 1.0)
    };
    let p = 10f64.powf(sig);
    Ok(round15(r * p).floor() / p)
}

func!(percentrank_inc(cx, a) -> f64 { percentrank(cx, a, false) });

func!(percentrank_exc(cx, a) -> f64 { percentrank(cx, a, true) });

func!(rank_avg(cx, a) -> f64 {
    let x = n(cx, a, 0)?;
    let v = nums_at(cx, a, 1)?;
    let asc = cx.num_or(a, 2, 0.0)? != 0.0;
    let eq = v.iter().filter(|&&y| round15(y) == round15(x)).count();
    if eq == 0 {
        return Err(NA);
    }
    let better = v.iter().filter(|&&y| if asc { y < x } else { y > x }).count();
    Ok(better as f64 + (eq as f64 + 1.0) / 2.0)
});

func!(frequency(cx, a) -> V {
    let data = nums_at(cx, a, 0)?;
    let bins = nums_at(cx, a, 1)?;
    let mut order: Vec<usize> = (0..bins.len()).collect();
    order.sort_by(|&i, &j| bins[i].total_cmp(&bins[j]));
    let mut counts = vec![0.0; bins.len() + 1];
    for x in data {
        let slot = order.iter().find(|&&i| x <= bins[i]).copied().unwrap_or(bins.len());
        counts[slot] += 1.0;
    }
    Ok(array_out(counts.len(), 1, counts.into_iter().map(Value::Number).collect()))
});

// ---------------------------------------------------------------------------
// Correlation and regression

fn correlation(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let (x, y) = pairs(cx, &a[0], &a[1])?;
    if x.is_empty() {
        return Err(Div0);
    }
    let (mx, my) = (mean(&x), mean(&y));
    let sxy: f64 = x.iter().zip(&y).map(|(p, q)| (p - mx) * (q - my)).sum();
    let (sxx, syy) = (devsq_of(&x), devsq_of(&y));
    if sxx == 0.0 || syy == 0.0 {
        return Err(Div0);
    }
    Ok(sxy / (sxx * syy).sqrt())
}

func!(correl(cx, a) -> f64 { correlation(cx, a) });

func!(rsq(cx, a) -> f64 { Ok(correlation(cx, a)?.powi(2)) });

fn covariance(cx: &mut Ctx, a: &[Expr], sample: bool) -> Result<f64, CellError> {
    let (x, y) = pairs(cx, &a[0], &a[1])?;
    let d = if sample { x.len() as f64 - 1.0 } else { x.len() as f64 };
    if x.is_empty() || d <= 0.0 {
        return Err(Div0);
    }
    let (mx, my) = (mean(&x), mean(&y));
    Ok(x.iter().zip(&y).map(|(p, q)| (p - mx) * (q - my)).sum::<f64>() / d)
}

func!(covariance_p(cx, a) -> f64 { covariance(cx, a, false) });

func!(covariance_s(cx, a) -> f64 { covariance(cx, a, true) });

/// The straight line through known y and x (in that order, as Excel takes
/// them): slope, intercept, and the pairs.
struct Line {
    m: f64,
    b: f64,
    x: Vec<f64>,
    y: Vec<f64>,
}

fn line(cx: &mut Ctx, ys: &Expr, xs: &Expr) -> Result<Line, CellError> {
    let (y, x) = pairs(cx, ys, xs)?;
    if x.is_empty() {
        return Err(Div0);
    }
    let (mx, my) = (mean(&x), mean(&y));
    let sxx = devsq_of(&x);
    if sxx == 0.0 {
        return Err(Div0);
    }
    let m = x.iter().zip(&y).map(|(p, q)| (p - mx) * (q - my)).sum::<f64>() / sxx;
    Ok(Line { m, b: my - m * mx, x, y })
}

func!(slope(cx, a) -> f64 { Ok(line(cx, &a[0], &a[1])?.m) });

func!(intercept(cx, a) -> f64 { Ok(line(cx, &a[0], &a[1])?.b) });

func!(forecast(cx, a) -> f64 {
    let x = n(cx, a, 0)?;
    let l = line(cx, &a[1], &a[2])?;
    Ok(l.m * x + l.b)
});

func!(steyx(cx, a) -> f64 {
    let l = line(cx, &a[0], &a[1])?;
    if l.x.len() < 3 {
        return Err(Div0);
    }
    let ss: f64 = l.x.iter().zip(&l.y).map(|(p, q)| (q - (l.m * p + l.b)).powi(2)).sum();
    Ok((ss / (l.x.len() as f64 - 2.0)).sqrt())
});

/// Observations for LINEST and TREND: the y values, one row of x values for
/// each, and whether the variables run down rows (y given as a row).
struct Design {
    y: Vec<f64>,
    x: Vec<Vec<f64>>,
    across: bool,
}

fn numbers_of(arr: &Array) -> Result<Vec<f64>, CellError> {
    arr.data
        .iter()
        .map(|v| match v {
            Value::Number(n) => Ok(*n),
            Value::Error(e) => Err(*e),
            _ => Err(Val),
        })
        .collect()
}

fn design(y: &Array, x: Option<&Array>) -> Result<Design, CellError> {
    let yv = numbers_of(y)?;
    let count = yv.len();
    let Some(x) = x else {
        return Ok(Design { y: yv, x: (1..=count).map(|i| vec![i as f64]).collect(), across: false });
    };
    let xv = numbers_of(x)?;
    if x.rows == y.rows && x.cols == y.cols {
        return Ok(Design { y: yv, x: xv.into_iter().map(|v| vec![v]).collect(), across: false });
    }
    if y.cols == 1 && x.rows == y.rows {
        let rows = (0..count).map(|r| xv[r * x.cols..(r + 1) * x.cols].to_vec()).collect();
        return Ok(Design { y: yv, x: rows, across: false });
    }
    if y.rows == 1 && x.cols == y.cols {
        let rows = (0..count).map(|c| (0..x.rows).map(|r| xv[r * x.cols + c]).collect()).collect();
        return Ok(Design { y: yv, x: rows, across: true });
    }
    Err(CellError::Ref)
}

/// The inverse of a square matrix by Gauss-Jordan elimination with partial
/// pivoting, or None when it is singular.
pub(crate) fn invert_matrix(m: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let k = m.len();
    let mut a: Vec<Vec<f64>> = m.iter().enumerate().map(|(i, r)| r.iter().copied().chain((0..k).map(|j| (i == j) as u8 as f64)).collect()).collect();
    let scale = m.iter().flatten().fold(0.0f64, |s, x| s.max(x.abs())).max(1e-300);
    for col in 0..k {
        let p = (col..k).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[p][col].abs() <= scale * 1e-13 {
            return None;
        }
        a.swap(col, p);
        let d = a[col][col];
        a[col].iter_mut().for_each(|x| *x /= d);
        let pivot = a[col].clone();
        for (r, row) in a.iter_mut().enumerate() {
            let f = row[col];
            if r != col && f != 0.0 {
                row.iter_mut().zip(&pivot).for_each(|(x, p)| *x -= f * p);
            }
        }
    }
    Some(a.into_iter().map(|r| r[k..].to_vec()).collect())
}

/// A least-squares fit: coefficients (one per x variable), intercept, and
/// the statistics LINEST's extra rows show.
struct Fit {
    m: Vec<f64>,
    b: f64,
    se: Vec<f64>,
    se_b: Option<f64>,
    r2: f64,
    sey: f64,
    f: f64,
    df: f64,
    ssreg: f64,
    ssresid: f64,
}

fn least_squares(d: &Design, konst: bool) -> Result<Fit, CellError> {
    let count = d.y.len();
    let k = d.x.first().map_or(0, Vec::len);
    let p = k + konst as usize;
    if count == 0 || p == 0 {
        return Err(Val);
    }
    let row = |i: usize| -> Vec<f64> {
        let mut r = d.x[i].clone();
        if konst {
            r.push(1.0);
        }
        r
    };
    let mut xtx = vec![vec![0.0; p]; p];
    let mut xty = vec![0.0; p];
    for i in 0..count {
        let r = row(i);
        for u in 0..p {
            xty[u] += r[u] * d.y[i];
            for v in 0..p {
                xtx[u][v] += r[u] * r[v];
            }
        }
    }
    let inv = invert_matrix(&xtx).ok_or(Num)?;
    let beta: Vec<f64> = inv.iter().map(|r| r.iter().zip(&xty).map(|(a, b)| a * b).sum()).collect();
    let fitted: Vec<f64> = (0..count).map(|i| row(i).iter().zip(&beta).map(|(x, b)| x * b).sum()).collect();
    let ssresid: f64 = d.y.iter().zip(&fitted).map(|(y, f)| (y - f).powi(2)).sum();
    let sstot: f64 = if konst { devsq_of(&d.y) } else { d.y.iter().map(|y| y * y).sum() };
    let ssreg = sstot - ssresid;
    let df = count as f64 - p as f64;
    let s2 = if df > 0.0 { ssresid / df } else { f64::NAN };
    let se: Vec<f64> = (0..p).map(|u| (inv[u][u] * s2).sqrt()).collect();
    Ok(Fit {
        m: beta[..k].to_vec(),
        b: if konst { beta[k] } else { 0.0 },
        se: se[..k].to_vec(),
        se_b: konst.then(|| se[k]),
        r2: if sstot == 0.0 { 1.0 } else { ssreg / sstot },
        sey: s2.sqrt(),
        f: (ssreg / k as f64) / s2,
        df,
        ssreg,
        ssresid,
    })
}

fn opt_array(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<Option<Rc<Array>>, CellError> {
    match arg(a, i) {
        Some(e) => array_arg(cx, e).map(Some),
        None => Ok(None),
    }
}

/// A fit and what it was made from.
struct Fitted {
    d: Design,
    fit: Fit,
    y: Rc<Array>,
    x: Option<Rc<Array>>,
}

/// LINEST, LOGEST, TREND and GROWTH's fit, on ln(y) for LOGEST and GROWTH.
fn fit_args(cx: &mut Ctx, a: &[Expr], log: bool, konst_at: usize) -> Result<Fitted, CellError> {
    let y = array_arg(cx, &a[0])?;
    let x = opt_array(cx, a, 1)?;
    let konst = flag(cx, a, konst_at, true)?;
    let mut d = design(&y, x.as_deref())?;
    if log {
        if d.y.iter().any(|&v| v <= 0.0) {
            return Err(Num);
        }
        d.y.iter_mut().for_each(|v| *v = v.ln());
    }
    let fit = least_squares(&d, konst)?;
    Ok(Fitted { d, fit, y, x })
}

/// LINEST and LOGEST: the coefficients (last variable first, then the
/// intercept), with four more rows of statistics when asked.
fn linest_impl(cx: &mut Ctx, a: &[Expr], log: bool) -> Result<V, CellError> {
    let fit = fit_args(cx, a, log, 2)?.fit;
    let stats = flag(cx, a, 3, false)?;
    let konst = fit.se_b.is_some();
    let tr = |v: f64| if log { v.exp() } else { v };
    let cols = fit.m.len() + 1;
    let num = |v: f64| if v.is_finite() { Value::Number(v) } else { Value::Error(NA) };
    let mut data: Vec<Value> = fit.m.iter().rev().map(|&m| Value::Number(tr(m))).collect();
    data.push(Value::Number(if konst { tr(fit.b) } else { tr(0.0) }));
    if !stats {
        return Ok(array_out(1, cols, data));
    }
    data.extend(fit.se.iter().rev().map(|&s| num(s)));
    data.push(fit.se_b.map_or(Value::Error(NA), num));
    let pad = |row: [Value; 2]| row.into_iter().chain(std::iter::repeat_n(Value::Error(NA), cols - 2));
    data.extend(pad([num(fit.r2), num(fit.sey)]));
    data.extend(pad([num(fit.f), num(fit.df)]));
    data.extend(pad([num(fit.ssreg), num(fit.ssresid)]));
    Ok(array_out(5, cols, data))
}

func!(linest(cx, a) -> V { linest_impl(cx, a, false) });

func!(logest(cx, a) -> V { linest_impl(cx, a, true) });

/// TREND and GROWTH: fitted values at new_x (the known x when left out), in
/// new_x's shape.
fn trend_impl(cx: &mut Ctx, a: &[Expr], log: bool) -> Result<V, CellError> {
    let Fitted { d, fit, y, x } = fit_args(cx, a, log, 3)?;
    let new_x = opt_array(cx, a, 2)?;
    let k = fit.m.len();
    let predict = |xs: &[f64]| {
        let v = xs.iter().zip(&fit.m).map(|(x, m)| x * m).sum::<f64>() + fit.b;
        Value::num(if log { v.exp() } else { v })
    };
    let Some(nx) = new_x.or(x) else {
        let data = d.x.iter().map(|r| predict(r)).collect();
        return Ok(array_out(y.rows, y.cols, data));
    };
    let vals = numbers_of(&nx)?;
    if k == 1 {
        let data = vals.iter().map(|v| predict(&[*v])).collect();
        return Ok(array_out(nx.rows, nx.cols, data));
    }
    if d.across {
        if nx.rows != k {
            return Err(CellError::Ref);
        }
        let data = (0..nx.cols).map(|c| predict(&(0..k).map(|r| vals[r * nx.cols + c]).collect::<Vec<_>>())).collect();
        return Ok(array_out(1, nx.cols, data));
    }
    if nx.cols != k {
        return Err(CellError::Ref);
    }
    let data = (0..nx.rows).map(|r| predict(&vals[r * k..(r + 1) * k])).collect();
    Ok(array_out(nx.rows, 1, data))
}

func!(trend(cx, a) -> V { trend_impl(cx, a, false) });

func!(growth(cx, a) -> V { trend_impl(cx, a, true) });

// ---------------------------------------------------------------------------
// Math

func!(sumsq(cx, a) -> f64 {
    let mut s = 0.0;
    cx.numbers(a, &mut |x| s += x * x)?;
    Ok(s)
});

fn sum_pairs(cx: &mut Ctx, a: &[Expr], f: fn(f64, f64) -> f64) -> Result<f64, CellError> {
    let (x, y) = (array_arg(cx, &a[0])?, array_arg(cx, &a[1])?);
    if x.data.len() != y.data.len() {
        return Err(NA);
    }
    let mut s = 0.0;
    for (p, q) in x.data.iter().zip(&y.data) {
        match (p, q) {
            (Value::Error(e), _) | (_, Value::Error(e)) => return Err(*e),
            (Value::Number(p), Value::Number(q)) => s += f(*p, *q),
            _ => {}
        }
    }
    Ok(s)
}

func!(sumx2my2(cx, a) -> f64 { sum_pairs(cx, a, |x, y| x * x - y * y) });

func!(sumx2py2(cx, a) -> f64 { sum_pairs(cx, a, |x, y| x * x + y * y) });

func!(sumxmy2(cx, a) -> f64 { sum_pairs(cx, a, |x, y| (x - y) * (x - y)) });

/// CEILING.MATH and FLOOR.MATH: to a multiple of |significance|; for a
/// negative number a nonzero mode rounds away from zero instead.
fn round_math(cx: &mut Ctx, a: &[Expr], up: bool) -> Result<f64, CellError> {
    let x = n(cx, a, 0)?;
    let sig = cx.num_or(a, 1, 1.0)?.abs();
    let mode = cx.num_or(a, 2, 0.0)?;
    if sig == 0.0 {
        return Ok(0.0);
    }
    let q = round15(x / sig);
    let up = if x < 0.0 && mode != 0.0 { !up } else { up };
    Ok(round15(if up { q.ceil() } else { q.floor() } * sig))
}

func!(ceiling_math(cx, a) -> f64 { round_math(cx, a, true) });

func!(floor_math(cx, a) -> f64 { round_math(cx, a, false) });

fn round_precise(cx: &mut Ctx, a: &[Expr], up: bool) -> Result<f64, CellError> {
    let x = n(cx, a, 0)?;
    let sig = cx.num_or(a, 1, 1.0)?.abs();
    if sig == 0.0 {
        return Ok(0.0);
    }
    let q = round15(x / sig);
    Ok(round15(if up { q.ceil() } else { q.floor() } * sig))
}

func!(ceiling_precise(cx, a) -> f64 { round_precise(cx, a, true) });

func!(floor_precise(cx, a) -> f64 { round_precise(cx, a, false) });

/// 2^53: the largest whole number a double holds exactly.
const EXACT: f64 = 9_007_199_254_740_992.0;

/// The whole numbers GCD and LCM take: truncated, none negative.
fn whole_args(cx: &mut Ctx, a: &[Expr]) -> Result<Vec<u64>, CellError> {
    let mut out = Vec::new();
    let mut bad = false;
    cx.each_value(a, &mut |v, _| {
        match v {
            Value::Error(e) => return Err(*e),
            Value::Empty => {}
            _ => {
                let x = to_num(v)?.trunc();
                bad |= !(0.0..EXACT).contains(&x);
                out.push(x as u64);
            }
        }
        Ok(())
    })?;
    if bad { Err(Num) } else { Ok(out) }
}

fn gcd2(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

func!(gcd(cx, a) -> f64 { Ok(whole_args(cx, a)?.into_iter().fold(0, gcd2) as f64) });

func!(lcm(cx, a) -> f64 {
    let v = whole_args(cx, a)?;
    if v.contains(&0) {
        return Ok(0.0);
    }
    let mut l = 1.0f64;
    for x in v {
        l = l / gcd2(l as u64, x) as f64 * x as f64;
        if l >= EXACT {
            return Err(Num);
        }
    }
    Ok(l)
});

func!(factdouble(cx, a) -> f64 {
    let x = n(cx, a, 0)?.trunc();
    if x < -1.0 {
        return Err(Num);
    }
    let mut r = 1.0;
    let mut k = x;
    while k > 1.0 {
        r *= k;
        k -= 2.0;
    }
    if r.is_finite() { Ok(r) } else { Err(Num) }
});

func!(multinomial(cx, a) -> f64 {
    let mut v = Vec::new();
    cx.numbers(a, &mut |x| v.push(x.trunc()))?;
    if v.iter().any(|&x| x < 0.0) {
        return Err(Num);
    }
    let mut total = 0.0;
    let mut r = 1.0;
    for x in v {
        total += x;
        r *= choose(total, x);
    }
    if r.is_finite() { Ok(r) } else { Err(Num) }
});

const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// A whole number written in `radix`.
fn in_radix(mut x: u64, radix: u64) -> String {
    let mut s = Vec::new();
    loop {
        s.push(DIGITS[(x % radix) as usize]);
        x /= radix;
        if x == 0 {
            break;
        }
    }
    s.reverse();
    String::from_utf8_lossy(&s).into_owned()
}

func!(base(cx, a) -> Value {
    let x = n(cx, a, 0)?.trunc();
    let radix = n(cx, a, 1)?.trunc();
    let min_len = cx.num_or(a, 2, 0.0)?.trunc();
    if !(0.0..EXACT).contains(&x) || !(2.0..=36.0).contains(&radix) || !(0.0..=255.0).contains(&min_len) {
        return Err(Num);
    }
    let s = in_radix(x as u64, radix as u64);
    Ok(Value::Text(format!("{s:0>width$}", width = min_len as usize)))
});

func!(decimal(cx, a) -> f64 {
    let t = cx.text(&a[0])?;
    let radix = n(cx, a, 1)?.trunc();
    if !(2.0..=36.0).contains(&radix) || t.len() > 255 {
        return Err(Num);
    }
    let mut r = 0.0;
    for ch in t.chars() {
        let d = ch.to_digit(36).filter(|&d| (d as f64) < radix).ok_or(Num)?;
        r = r * radix + d as f64;
    }
    Ok(r)
});

func!(roman(cx, a) -> Value {
    let x = n(cx, a, 0)?.trunc();
    let form = match arg(a, 1) {
        None => 0.0,
        Some(e) => match cx.value(e) {
            Value::Bool(true) => 0.0,
            Value::Bool(false) => 4.0,
            v => to_num(&v)?.trunc(),
        },
    };
    if !(0.0..=3999.0).contains(&x) || !(0.0..=4.0).contains(&form) {
        return Err(Val);
    }
    Ok(Value::Text(roman_text(x as u16, form as u16)))
});

/// Excel's ROMAN, forms 0 (classic) to 4 (most concise).
fn roman_text(mut val: u16, mode: u16) -> String {
    const CHARS: [char; 7] = ['M', 'D', 'C', 'L', 'X', 'V', 'I'];
    const VALUES: [u16; 7] = [1000, 500, 100, 50, 10, 5, 1];
    const MAX: usize = 6;
    let mut out = String::new();
    for i in 0..=MAX / 2 {
        let mut idx = 2 * i;
        let digit = val / VALUES[idx];
        if digit % 5 == 4 {
            let idx2 = if digit == 4 { idx - 1 } else { idx - 2 };
            let mut steps = 0;
            while steps < mode && idx < MAX {
                steps += 1;
                if VALUES[idx2] - VALUES[idx + 1] <= val {
                    idx += 1;
                } else {
                    steps = mode;
                }
            }
            out.push(CHARS[idx]);
            out.push(CHARS[idx2]);
            val = val + VALUES[idx] - VALUES[idx2];
        } else {
            if digit > 4 {
                out.push(CHARS[idx - 1]);
            }
            for _ in 0..digit % 5 {
                out.push(CHARS[idx]);
            }
            val %= VALUES[idx];
        }
    }
    out
}

func!(arabic(cx, a) -> f64 {
    let t = cx.text(&a[0])?;
    let t = t.trim();
    if t.len() > 255 {
        return Err(Val);
    }
    let (neg, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t),
    };
    let val = |c: char| match c.to_ascii_uppercase() {
        'I' => Some(1.0),
        'V' => Some(5.0),
        'X' => Some(10.0),
        'L' => Some(50.0),
        'C' => Some(100.0),
        'D' => Some(500.0),
        'M' => Some(1000.0),
        _ => None,
    };
    let digits: Vec<f64> = body.chars().map(val).collect::<Option<_>>().ok_or(Val)?;
    let mut r = 0.0;
    for (i, d) in digits.iter().enumerate() {
        if digits.get(i + 1).is_some_and(|next| next > d) {
            r -= d;
        } else {
            r += d;
        }
    }
    Ok(if neg { -r } else { r })
});

fn math1(cx: &mut Ctx, a: &[Expr], f: fn(f64) -> Result<f64, CellError>) -> V {
    wrap(n(cx, a, 0).and_then(f))
}

/// The trigonometric functions refuse arguments of 2^27 and beyond.
fn big(x: f64) -> Result<f64, CellError> {
    if x.abs() >= 134_217_728.0 { Err(Num) } else { Ok(x) }
}

fn recip(x: f64) -> Result<f64, CellError> {
    if x == 0.0 { Err(Div0) } else { Ok(1.0 / x) }
}

fn sin(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| big(x).map(f64::sin))
}

fn cos(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| big(x).map(f64::cos))
}

fn tan(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| big(x).map(f64::tan))
}

fn cot(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| big(x).and_then(|x| recip(x.tan())))
}

fn csc(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| big(x).and_then(|x| recip(x.sin())))
}

fn sec(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| big(x).and_then(|x| recip(x.cos())))
}

fn asin(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| if x.abs() > 1.0 { Err(Num) } else { Ok(x.asin()) })
}

fn acos(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| if x.abs() > 1.0 { Err(Num) } else { Ok(x.acos()) })
}

fn atan(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(x.atan()))
}

fn acot(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(PI / 2.0 - x.atan()))
}

fn sinh(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(x.sinh()))
}

fn cosh(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(x.cosh()))
}

fn tanh(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(x.tanh()))
}

fn coth(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| recip(x.tanh()))
}

fn csch(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| recip(x.sinh()))
}

fn sech(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| recip(x.cosh()))
}

fn asinh(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(x.asinh()))
}

fn acosh(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| if x < 1.0 { Err(Num) } else { Ok(x.acosh()) })
}

fn atanh(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| if x.abs() >= 1.0 { Err(Num) } else { Ok(x.atanh()) })
}

fn acoth(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| if x.abs() <= 1.0 { Err(Num) } else { Ok(0.5 * ((x + 1.0) / (x - 1.0)).ln()) })
}

fn degrees(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(x.to_degrees()))
}

fn radians(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| Ok(x.to_radians()))
}

fn sqrtpi(cx: &mut Ctx, a: &[Expr]) -> V {
    math1(cx, a, |x| if x < 0.0 { Err(Num) } else { Ok((x * PI).sqrt()) })
}

func!(atan2(cx, a) -> f64 {
    let (x, y) = (n(cx, a, 0)?, n(cx, a, 1)?);
    if x == 0.0 && y == 0.0 {
        return Err(Div0);
    }
    Ok(y.atan2(x))
});

// ---------------------------------------------------------------------------
// SUBTOTAL and AGGREGATE

/// Which values SUBTOTAL and AGGREGATE leave out.
#[derive(Clone, Copy)]
struct Skip {
    nested: bool,
    hidden: bool,
    /// Rows an AutoFilter hides, which SUBTOTAL leaves out whatever its
    /// function number.
    filtered: bool,
    errors: bool,
}

/// The values of the reference arguments, leaving out what `skip` says:
/// cells holding SUBTOTAL or AGGREGATE, cells in hidden or filtered-out
/// rows, errors.
fn skip_values(cx: &mut Ctx, args: &[Expr], skip: Skip) -> Result<Vec<Value>, CellError> {
    let mut out = Vec::new();
    for e in args {
        match cx.eval(e) {
            V::Ref(s, r) => {
                let r = cx.clip(s, r);
                let sheet = &cx.sheets[s];
                for (c, cell) in sheet.cells_in_columns(r) {
                    let nested = cell.formula.as_deref().is_some_and(|f| {
                        let f = f.to_ascii_uppercase();
                        f.contains("SUBTOTAL(") || f.contains("AGGREGATE(")
                    });
                    let hidden = sheet.rows.is_hidden(c.row);
                    let filtered = hidden && sheet.filter.as_ref().is_some_and(|f| f.range.start.row < c.row && c.row <= f.range.end.row);
                    if !(skip.hidden && hidden || skip.filtered && filtered || skip.nested && nested) {
                        out.push(cell.value.clone());
                    }
                }
            }
            V::Arr(arr) => out.extend(arr.data.iter().cloned()),
            V::Val(v) => out.push(v),
        }
    }
    if skip.errors {
        out.retain(|v| !matches!(v, Value::Error(_)));
    } else if let Some(Value::Error(e)) = out.iter().find(|v| matches!(v, Value::Error(_))) {
        return Err(*e);
    }
    Ok(out)
}

/// One of SUBTOTAL's and AGGREGATE's functions, by number, over the values
/// left; `k` is the second argument of 14 to 19.
fn aggregate_by(code: u32, vals: &[Value], k: Option<f64>) -> Result<f64, CellError> {
    let v: Vec<f64> = vals.iter().filter_map(Value::as_number).collect();
    let k = || k.ok_or(Val);
    Ok(match code {
        1 if v.is_empty() => return Err(Div0),
        1 => mean(&v),
        2 => v.len() as f64,
        3 => vals.iter().filter(|v| !v.is_empty()).count() as f64,
        4 => v.into_iter().reduce(f64::max).unwrap_or(0.0),
        5 => v.into_iter().reduce(f64::min).unwrap_or(0.0),
        6 if v.is_empty() => 0.0,
        6 => v.iter().product(),
        7 => var_of(&v, true)?.sqrt(),
        8 => var_of(&v, false)?.sqrt(),
        9 => v.iter().sum(),
        10 => var_of(&v, true)?,
        11 => var_of(&v, false)?,
        12 if v.is_empty() => return Err(Num),
        12 => percentile_inc(&sorted(v), 0.5)?,
        13 => modes(&v)?[0],
        14 | 15 => {
            let mut s = sorted(v);
            if code == 14 {
                s.reverse();
            }
            let k = k()?.ceil();
            if k < 1.0 || k as usize > s.len() {
                return Err(Num);
            }
            s[k as usize - 1]
        }
        16 => percentile_inc(&sorted(v), k()?)?,
        17 => quartile_inc(&sorted(v), k()?)?,
        18 => percentile_exc(&sorted(v), k()?)?,
        19 => quartile_exc(&sorted(v), k()?)?,
        _ => return Err(Val),
    })
}

func!(subtotal(cx, a) -> f64 {
    let code = n(cx, a, 0)?.trunc();
    let (code, hidden) = match code as i64 {
        1..=11 => (code as u32, false),
        101..=111 => (code as u32 - 100, true),
        _ => return Err(Val),
    };
    let vals = skip_values(cx, &a[1..], Skip { nested: true, hidden, filtered: true, errors: false })?;
    aggregate_by(code, &vals, None)
});

func!(aggregate(cx, a) -> f64 {
    let code = n(cx, a, 0)?.trunc();
    let opt = cx.num_or(a, 1, 0.0)?.trunc();
    if !(1.0..=19.0).contains(&code) || !(0.0..=7.0).contains(&opt) || a.len() < 3 {
        return Err(Val);
    }
    let (code, opt) = (code as u32, opt as u32);
    let hidden = matches!(opt, 1 | 3 | 5 | 7);
    let skip = Skip { nested: opt <= 3, hidden, filtered: hidden, errors: matches!(opt, 2 | 3 | 6 | 7) };
    if code >= 14 {
        if a.len() != 4 {
            return Err(Val);
        }
        let k = n(cx, a, 3)?;
        let vals = skip_values(cx, &a[2..3], skip)?;
        return aggregate_by(code, &vals, Some(k));
    }
    let vals = skip_values(cx, &a[2..], skip)?;
    aggregate_by(code, &vals, None)
});

// ---------------------------------------------------------------------------
// Engineering: bases and bits

/// A BIN2/OCT2/HEX2 argument: up to ten digits in `radix`, the tenth
/// carrying the sign as two's complement.
fn from_radix(cx: &mut Ctx, e: &Expr, radix: u32) -> Result<i64, CellError> {
    let t = match cx.value(e) {
        Value::Number(x) => {
            if x < 0.0 || x.fract() != 0.0 {
                return Err(Num);
            }
            format!("{x:.0}")
        }
        Value::Text(t) => t,
        Value::Empty => String::new(),
        Value::Bool(_) => return Err(Val),
        Value::Error(e) => return Err(e),
    };
    if t.len() > 10 {
        return Err(Num);
    }
    let mut v: i64 = 0;
    for ch in t.chars() {
        v = v * radix as i64 + ch.to_digit(radix).ok_or(Num)? as i64;
    }
    let full = (radix as i64).pow(10);
    if t.len() == 10 && v >= full / 2 { Ok(v - full) } else { Ok(v) }
}

/// A number in `radix` for DEC2BIN and the others, `places` digits when
/// given; a negative number is ten digits of two's complement.
fn to_radix(cx: &mut Ctx, a: &[Expr], value: i64, radix: u32) -> Result<Value, CellError> {
    let full = (radix as i64).pow(10);
    if value < -full / 2 || value >= full / 2 {
        return Err(Num);
    }
    if value < 0 {
        return Ok(Value::Text(in_radix((full + value) as u64, radix as u64)));
    }
    let s = in_radix(value as u64, radix as u64);
    match arg(a, 1) {
        None => Ok(Value::Text(s)),
        Some(e) => {
            let places = cx.num(e)?.trunc();
            if !(0.0..=10.0).contains(&places) || (places as usize) < s.len() {
                return Err(Num);
            }
            Ok(Value::Text(format!("{s:0>width$}", width = places as usize)))
        }
    }
}

fn convert_base(cx: &mut Ctx, a: &[Expr], from: u32, to: u32) -> Result<Value, CellError> {
    let v = from_radix(cx, &a[0], from)?;
    to_radix(cx, a, v, to)
}

fn dec_to(cx: &mut Ctx, a: &[Expr], to: u32) -> Result<Value, CellError> {
    let x = n(cx, a, 0)?.trunc();
    if x.abs() > 1e12 {
        return Err(Num);
    }
    to_radix(cx, a, x as i64, to)
}

fn radix_to_dec(cx: &mut Ctx, a: &[Expr], from: u32) -> Result<f64, CellError> {
    Ok(from_radix(cx, &a[0], from)? as f64)
}

func!(bin2dec(cx, a) -> f64 { radix_to_dec(cx, a, 2) });
func!(oct2dec(cx, a) -> f64 { radix_to_dec(cx, a, 8) });
func!(hex2dec(cx, a) -> f64 { radix_to_dec(cx, a, 16) });
func!(bin2oct(cx, a) -> Value { convert_base(cx, a, 2, 8) });
func!(bin2hex(cx, a) -> Value { convert_base(cx, a, 2, 16) });
func!(oct2bin(cx, a) -> Value { convert_base(cx, a, 8, 2) });
func!(oct2hex(cx, a) -> Value { convert_base(cx, a, 8, 16) });
func!(hex2bin(cx, a) -> Value { convert_base(cx, a, 16, 2) });
func!(hex2oct(cx, a) -> Value { convert_base(cx, a, 16, 8) });
func!(dec2bin(cx, a) -> Value { dec_to(cx, a, 2) });
func!(dec2oct(cx, a) -> Value { dec_to(cx, a, 8) });
func!(dec2hex(cx, a) -> Value { dec_to(cx, a, 16) });

/// 2^48: the bit functions take whole numbers below it.
const BIT_LIMIT: f64 = 281_474_976_710_656.0;

fn bit_arg(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<u64, CellError> {
    let x = n(cx, a, i)?;
    if !(0.0..BIT_LIMIT).contains(&x) || x.fract() != 0.0 {
        return Err(Num);
    }
    Ok(x as u64)
}

func!(bitand(cx, a) -> f64 { Ok((bit_arg(cx, a, 0)? & bit_arg(cx, a, 1)?) as f64) });
func!(bitor(cx, a) -> f64 { Ok((bit_arg(cx, a, 0)? | bit_arg(cx, a, 1)?) as f64) });
func!(bitxor(cx, a) -> f64 { Ok((bit_arg(cx, a, 0)? ^ bit_arg(cx, a, 1)?) as f64) });

fn shift(cx: &mut Ctx, a: &[Expr], left: bool) -> Result<f64, CellError> {
    let x = bit_arg(cx, a, 0)? as f64;
    let s = n(cx, a, 1)?.trunc();
    if s.abs() > 53.0 {
        return Err(Num);
    }
    let s = if left { s } else { -s };
    let r = (x * 2f64.powf(s)).floor();
    if r >= BIT_LIMIT { Err(Num) } else { Ok(r) }
}

func!(bitlshift(cx, a) -> f64 { shift(cx, a, true) });
func!(bitrshift(cx, a) -> f64 { shift(cx, a, false) });

func!(delta(cx, a) -> f64 { Ok((n(cx, a, 0)? == cx.num_or(a, 1, 0.0)?) as u8 as f64) });

func!(gestep(cx, a) -> f64 { Ok((n(cx, a, 0)? >= cx.num_or(a, 1, 0.0)?) as u8 as f64) });

func!(erf_fn(cx, a) -> f64 {
    let lo = n(cx, a, 0)?;
    Ok(match arg(a, 1) {
        Some(e) => erf(cx.num(e)?) - erf(lo),
        None => erf(lo),
    })
});

func!(erf_precise(cx, a) -> f64 { Ok(erf(n(cx, a, 0)?)) });

func!(erfc_fn(cx, a) -> f64 { Ok(erfc(n(cx, a, 0)?)) });

// ---------------------------------------------------------------------------
// CONVERT

/// The quantities CONVERT knows; units of different ones do not convert.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Qty {
    Mass,
    Length,
    Time,
    Pressure,
    Force,
    Energy,
    Power,
    Magnetism,
    Temperature,
    Volume,
    Area,
    Information,
    Speed,
}

const INCH: f64 = 0.0254;
const PICA: f64 = INCH / 72.0;
const LIGHT_YEAR: f64 = 9.460_730_472_580_8e15;
const MILE: f64 = 1_609.344;
const NMILE: f64 = 1_852.0;

/// (unit, quantity, factor to the quantity's SI unit, takes metric
/// prefixes). A temperature's factor names its scale for `to_kelvin`.
const UNITS: &[(&str, Qty, f64, bool)] = {
    use Qty::*;
    &[
        ("g", Mass, 1e-3, true),
        ("sg", Mass, 14.593_902_937_206_4, false),
        ("lbm", Mass, 0.453_592_37, false),
        ("u", Mass, 1.660_538_782e-27, true),
        ("ozm", Mass, 0.028_349_523_125, false),
        ("grain", Mass, 6.479_891e-5, false),
        ("cwt", Mass, 45.359_237, false),
        ("shweight", Mass, 45.359_237, false),
        ("uk_cwt", Mass, 50.802_345_44, false),
        ("lcwt", Mass, 50.802_345_44, false),
        ("hweight", Mass, 50.802_345_44, false),
        ("stone", Mass, 6.350_293_18, false),
        ("ton", Mass, 907.184_74, false),
        ("uk_ton", Mass, 1_016.046_908_8, false),
        ("LTON", Mass, 1_016.046_908_8, false),
        ("brton", Mass, 1_016.046_908_8, false),
        ("m", Length, 1.0, true),
        ("mi", Length, MILE, false),
        ("Nmi", Length, NMILE, false),
        ("in", Length, INCH, false),
        ("ft", Length, 0.3048, false),
        ("yd", Length, 0.9144, false),
        ("ang", Length, 1e-10, true),
        ("ell", Length, 1.143, false),
        ("ly", Length, LIGHT_YEAR, true),
        ("parsec", Length, 3.085_677_581_281_55e16, true),
        ("pc", Length, 3.085_677_581_281_55e16, true),
        ("Pica", Length, PICA, false),
        ("Picapt", Length, PICA, false),
        ("pica", Length, INCH / 6.0, false),
        ("survey_mi", Length, 1_609.347_218_694_4, false),
        ("yr", Time, 31_557_600.0, false),
        ("day", Time, 86_400.0, false),
        ("d", Time, 86_400.0, false),
        ("hr", Time, 3_600.0, false),
        ("mn", Time, 60.0, false),
        ("min", Time, 60.0, false),
        ("sec", Time, 1.0, true),
        ("s", Time, 1.0, true),
        ("Pa", Pressure, 1.0, true),
        ("p", Pressure, 1.0, true),
        ("atm", Pressure, 101_325.0, true),
        ("at", Pressure, 101_325.0, true),
        ("mmHg", Pressure, 133.322_368_421, true),
        ("psi", Pressure, 6_894.757_293_168_36, false),
        ("Torr", Pressure, 133.322_368_421_053, false),
        ("N", Force, 1.0, true),
        ("dyn", Force, 1e-5, true),
        ("dy", Force, 1e-5, true),
        ("lbf", Force, 4.448_221_615_260_5, false),
        ("pond", Force, 9.806_65e-3, true),
        ("J", Energy, 1.0, true),
        ("e", Energy, 1e-7, true),
        ("c", Energy, 4.184, true),
        ("cal", Energy, 4.1868, true),
        ("eV", Energy, 1.602_176_487e-19, true),
        ("ev", Energy, 1.602_176_487e-19, true),
        ("HPh", Energy, 2_684_519.537_696_17, false),
        ("hh", Energy, 2_684_519.537_696_17, false),
        ("Wh", Energy, 3_600.0, true),
        ("wh", Energy, 3_600.0, true),
        ("flb", Energy, 1.355_817_948_331_4, false),
        ("BTU", Energy, 1_055.055_852_62, false),
        ("btu", Energy, 1_055.055_852_62, false),
        ("HP", Power, 745.699_871_582_27, false),
        ("h", Power, 745.699_871_582_27, false),
        ("PS", Power, 735.498_75, false),
        ("W", Power, 1.0, true),
        ("w", Power, 1.0, true),
        ("T", Magnetism, 1.0, true),
        ("ga", Magnetism, 1e-4, true),
        ("C", Temperature, 0.0, false),
        ("cel", Temperature, 0.0, false),
        ("F", Temperature, 1.0, false),
        ("fah", Temperature, 1.0, false),
        ("K", Temperature, 2.0, true),
        ("kel", Temperature, 2.0, true),
        ("Rank", Temperature, 3.0, false),
        ("Reau", Temperature, 4.0, false),
        ("tsp", Volume, 4.928_921_593_75e-6, false),
        ("tspm", Volume, 5e-6, false),
        ("tbs", Volume, 1.478_676_478_125e-5, false),
        ("oz", Volume, 2.957_352_956_25e-5, false),
        ("cup", Volume, 2.365_882_365e-4, false),
        ("pt", Volume, 4.731_764_73e-4, false),
        ("us_pt", Volume, 4.731_764_73e-4, false),
        ("uk_pt", Volume, 5.682_612_5e-4, false),
        ("qt", Volume, 9.463_529_46e-4, false),
        ("uk_qt", Volume, 1.136_522_5e-3, false),
        ("gal", Volume, 3.785_411_784e-3, false),
        ("uk_gal", Volume, 4.546_09e-3, false),
        ("l", Volume, 1e-3, true),
        ("L", Volume, 1e-3, true),
        ("lt", Volume, 1e-3, true),
        ("ang3", Volume, 1e-30, true),
        ("ang^3", Volume, 1e-30, true),
        ("barrel", Volume, 0.158_987_294_928, false),
        ("bushel", Volume, 0.035_239_070_166_88, false),
        ("ft3", Volume, 0.028_316_846_592, false),
        ("ft^3", Volume, 0.028_316_846_592, false),
        ("in3", Volume, 1.638_706_4e-5, false),
        ("in^3", Volume, 1.638_706_4e-5, false),
        ("ly3", Volume, LIGHT_YEAR * LIGHT_YEAR * LIGHT_YEAR, false),
        ("ly^3", Volume, LIGHT_YEAR * LIGHT_YEAR * LIGHT_YEAR, false),
        ("m3", Volume, 1.0, true),
        ("m^3", Volume, 1.0, true),
        ("mi3", Volume, MILE * MILE * MILE, false),
        ("mi^3", Volume, MILE * MILE * MILE, false),
        ("yd3", Volume, 0.764_554_857_984, false),
        ("yd^3", Volume, 0.764_554_857_984, false),
        ("Nmi3", Volume, NMILE * NMILE * NMILE, false),
        ("Nmi^3", Volume, NMILE * NMILE * NMILE, false),
        ("Pica3", Volume, PICA * PICA * PICA, false),
        ("Pica^3", Volume, PICA * PICA * PICA, false),
        ("Picapt3", Volume, PICA * PICA * PICA, false),
        ("Picapt^3", Volume, PICA * PICA * PICA, false),
        ("GRT", Volume, 2.831_684_659_2, false),
        ("regton", Volume, 2.831_684_659_2, false),
        ("MTON", Volume, 1.132_673_863_68, false),
        ("uk_acre", Area, 4_046.856_422_4, false),
        ("us_acre", Area, 4_046.872_609_874_25, false),
        ("ang2", Area, 1e-20, true),
        ("ang^2", Area, 1e-20, true),
        ("ar", Area, 100.0, true),
        ("ft2", Area, 0.092_903_04, false),
        ("ft^2", Area, 0.092_903_04, false),
        ("ha", Area, 10_000.0, false),
        ("in2", Area, 6.4516e-4, false),
        ("in^2", Area, 6.4516e-4, false),
        ("ly2", Area, LIGHT_YEAR * LIGHT_YEAR, false),
        ("ly^2", Area, LIGHT_YEAR * LIGHT_YEAR, false),
        ("m2", Area, 1.0, true),
        ("m^2", Area, 1.0, true),
        ("Morgen", Area, 2_500.0, false),
        ("mi2", Area, MILE * MILE, false),
        ("mi^2", Area, MILE * MILE, false),
        ("Nmi2", Area, NMILE * NMILE, false),
        ("Nmi^2", Area, NMILE * NMILE, false),
        ("Pica2", Area, PICA * PICA, false),
        ("Pica^2", Area, PICA * PICA, false),
        ("Picapt2", Area, PICA * PICA, false),
        ("Picapt^2", Area, PICA * PICA, false),
        ("yd2", Area, 0.836_127_36, false),
        ("yd^2", Area, 0.836_127_36, false),
        ("bit", Information, 1.0, true),
        ("byte", Information, 8.0, true),
        ("admkn", Speed, 0.514_773_333_333_333, false),
        ("kn", Speed, NMILE / 3_600.0, false),
        ("m/h", Speed, 1.0 / 3_600.0, true),
        ("m/hr", Speed, 1.0 / 3_600.0, true),
        ("m/s", Speed, 1.0, true),
        ("m/sec", Speed, 1.0, true),
        ("mph", Speed, 0.447_04, false),
    ]
};

const PREFIXES: &[(&str, f64)] = &[
    ("Y", 1e24),
    ("Z", 1e21),
    ("E", 1e18),
    ("P", 1e15),
    ("T", 1e12),
    ("G", 1e9),
    ("M", 1e6),
    ("k", 1e3),
    ("h", 1e2),
    ("da", 1e1),
    ("e", 1e1),
    ("d", 1e-1),
    ("c", 1e-2),
    ("m", 1e-3),
    ("u", 1e-6),
    ("n", 1e-9),
    ("p", 1e-12),
    ("f", 1e-15),
    ("a", 1e-18),
    ("z", 1e-21),
    ("y", 1e-24),
];

/// The binary prefixes, for bits and bytes only.
const BINARY_PREFIXES: &[(&str, i32)] = &[("ki", 10), ("Mi", 20), ("Gi", 30), ("Ti", 40), ("Pi", 50), ("Ei", 60), ("Zi", 70), ("Yi", 80)];

/// A unit name as (quantity, factor including any prefix, scale name for a
/// temperature).
fn unit(name: &str) -> Option<(Qty, f64, f64)> {
    let plain = |u: &(&str, Qty, f64, bool)| (u.1, u.2, u.2);
    if let Some(u) = UNITS.iter().find(|u| u.0 == name) {
        return Some(plain(u));
    }
    for (p, bits) in BINARY_PREFIXES {
        if let Some(rest) = name.strip_prefix(p)
            && let Some(u) = UNITS.iter().find(|u| u.0 == rest && u.1 == Qty::Information)
        {
            return Some((u.1, u.2 * 2f64.powi(*bits), u.2));
        }
    }
    for (p, scale) in PREFIXES {
        if let Some(rest) = name.strip_prefix(p)
            && let Some(u) = UNITS.iter().find(|u| u.0 == rest && u.3)
        {
            // The prefix of m2 or m3 applies to each dimension.
            let power = if rest.ends_with('2') {
                2
            } else if rest.ends_with('3') {
                3
            } else {
                1
            };
            return Some((u.1, u.2 * scale.powi(power), u.2));
        }
    }
    None
}

fn to_kelvin(scale: f64, x: f64) -> f64 {
    match scale as u8 {
        0 => x + 273.15,
        1 => (x - 32.0) * 5.0 / 9.0 + 273.15,
        3 => x * 5.0 / 9.0,
        4 => x * 1.25 + 273.15,
        _ => x,
    }
}

fn from_kelvin(scale: f64, k: f64) -> f64 {
    match scale as u8 {
        0 => k - 273.15,
        1 => (k - 273.15) * 9.0 / 5.0 + 32.0,
        3 => k * 9.0 / 5.0,
        4 => (k - 273.15) * 0.8,
        _ => k,
    }
}

func!(convert(cx, a) -> f64 {
    let x = n(cx, a, 0)?;
    let (from, to) = (cx.text(&a[1])?, cx.text(&a[2])?);
    let ((q1, f1, s1), (q2, f2, s2)) = (unit(&from).ok_or(NA)?, unit(&to).ok_or(NA)?);
    if q1 != q2 {
        return Err(NA);
    }
    if q1 == Qty::Temperature {
        // The factor of a prefixed kelvin is its prefix's scale.
        let k = if s1 == 2.0 { x * f1 / 2.0 } else { to_kelvin(s1, x) };
        let out = from_kelvin(s2, k);
        return Ok(round15(if s2 == 2.0 { out * 2.0 / f2 } else { out }));
    }
    Ok(round15(x * f1 / f2))
});

// ---------------------------------------------------------------------------
// Complex numbers, as text like "3+4i"

#[derive(Clone, Copy)]
struct Complex {
    re: f64,
    im: f64,
}

fn parse_real(s: &str) -> Option<f64> {
    if s.is_empty() || s.contains(|c: char| c.is_whitespace() || matches!(c, 'n' | 'N' | 'f' | 'F')) {
        return None;
    }
    s.parse().ok()
}

/// "3+4i", "-2.5j", "i", "7" as a complex number and its suffix.
fn parse_complex(s: &str) -> Option<(Complex, Option<char>)> {
    if s.is_empty() {
        return Some((Complex { re: 0.0, im: 0.0 }, None));
    }
    let Some(body) = s.strip_suffix(['i', 'j']) else {
        return parse_real(s).map(|re| (Complex { re, im: 0.0 }, None));
    };
    let suffix = s.chars().last();
    let bytes = body.as_bytes();
    let split = (1..bytes.len()).rev().find(|&i| matches!(bytes[i], b'+' | b'-') && !matches!(bytes[i - 1], b'e' | b'E'));
    let (re, im) = match split {
        Some(i) => (parse_real(&body[..i])?, &body[i..]),
        None => (0.0, body),
    };
    let im = match im {
        "" | "+" => 1.0,
        "-" => -1.0,
        t => parse_real(t)?,
    };
    Some((Complex { re, im }, suffix))
}

fn complex_text(z: Complex, suffix: char) -> String {
    let (re, im) = (round15(z.re), round15(z.im));
    let im_part = if im == 1.0 {
        suffix.to_string()
    } else if im == -1.0 {
        format!("-{suffix}")
    } else {
        format!("{}{suffix}", number_text(im))
    };
    if im == 0.0 {
        number_text(re)
    } else if re == 0.0 {
        im_part
    } else {
        format!("{}{}{im_part}", number_text(re), if im > 0.0 { "+" } else { "" })
    }
}

/// The complex arguments of an IM function and the suffix the result
/// takes; mixing i and j is #VALUE!.
fn complex_args(cx: &mut Ctx, a: &[Expr]) -> Result<(Vec<Complex>, char), CellError> {
    let mut out = Vec::new();
    let mut suffix = None;
    for e in a {
        let items: Vec<Value> = match cx.eval(e) {
            V::Val(v) => vec![v],
            v => cx.materialize(v).data.clone(),
        };
        for v in items {
            let (z, s) = match v {
                Value::Number(x) => (Complex { re: x, im: 0.0 }, None),
                Value::Empty => continue,
                Value::Bool(_) => return Err(Val),
                Value::Error(e) => return Err(e),
                Value::Text(t) => parse_complex(&t).ok_or(Num)?,
            };
            if let Some(s) = s {
                if suffix.is_some_and(|x| x != s) {
                    return Err(Val);
                }
                suffix = Some(s);
            }
            out.push(z);
        }
    }
    Ok((out, suffix.unwrap_or('i')))
}

fn one_complex(cx: &mut Ctx, a: &[Expr]) -> Result<(Complex, char), CellError> {
    let v = cx.value(&a[0]);
    let (z, s) = match v {
        Value::Number(x) => (Complex { re: x, im: 0.0 }, None),
        Value::Bool(_) => return Err(Val),
        other => parse_complex(&to_text(&other)?).ok_or(Num)?,
    };
    Ok((z, s.unwrap_or('i')))
}

fn two_complex(cx: &mut Ctx, a: &[Expr]) -> Result<(Complex, Complex, char), CellError> {
    let (v, s) = complex_args(cx, a)?;
    if v.len() != 2 {
        return Err(Val);
    }
    Ok((v[0], v[1], s))
}

fn complex_out(z: Complex, suffix: char) -> Result<Value, CellError> {
    if !z.re.is_finite() || !z.im.is_finite() {
        return Err(Num);
    }
    Ok(Value::Text(complex_text(z, suffix)))
}

fn mul(a: Complex, b: Complex) -> Complex {
    Complex { re: a.re * b.re - a.im * b.im, im: a.re * b.im + a.im * b.re }
}

fn polar(z: Complex) -> (f64, f64) {
    (z.re.hypot(z.im), z.im.atan2(z.re))
}

func!(complex(cx, a) -> Value {
    let (re, im) = (n(cx, a, 0)?, n(cx, a, 1)?);
    let suffix = match arg(a, 2) {
        None => 'i',
        Some(e) => match cx.text(e)?.as_str() {
            "i" | "" => 'i',
            "j" => 'j',
            _ => return Err(Val),
        },
    };
    complex_out(Complex { re, im }, suffix)
});

func!(imreal(cx, a) -> f64 { Ok(one_complex(cx, a)?.0.re) });

func!(imaginary(cx, a) -> f64 { Ok(one_complex(cx, a)?.0.im) });

func!(imabs(cx, a) -> f64 { Ok(polar(one_complex(cx, a)?.0).0) });

func!(imargument(cx, a) -> f64 {
    let z = one_complex(cx, a)?.0;
    if z.re == 0.0 && z.im == 0.0 {
        return Err(Div0);
    }
    Ok(polar(z).1)
});

func!(imconjugate(cx, a) -> Value {
    let (z, s) = one_complex(cx, a)?;
    complex_out(Complex { re: z.re, im: -z.im }, s)
});

func!(imsum(cx, a) -> Value {
    let (v, s) = complex_args(cx, a)?;
    complex_out(v.into_iter().fold(Complex { re: 0.0, im: 0.0 }, |p, z| Complex { re: p.re + z.re, im: p.im + z.im }), s)
});

func!(improduct(cx, a) -> Value {
    let (v, s) = complex_args(cx, a)?;
    complex_out(v.into_iter().fold(Complex { re: 1.0, im: 0.0 }, mul), s)
});

func!(imsub(cx, a) -> Value {
    let (x, y, s) = two_complex(cx, a)?;
    complex_out(Complex { re: x.re - y.re, im: x.im - y.im }, s)
});

func!(imdiv(cx, a) -> Value {
    let (x, y, s) = two_complex(cx, a)?;
    let d = y.re * y.re + y.im * y.im;
    if d == 0.0 {
        return Err(Num);
    }
    complex_out(Complex { re: (x.re * y.re + x.im * y.im) / d, im: (x.im * y.re - x.re * y.im) / d }, s)
});

func!(imsqrt(cx, a) -> Value {
    let (z, s) = one_complex(cx, a)?;
    let (r, t) = polar(z);
    let r = r.sqrt();
    complex_out(Complex { re: r * (t / 2.0).cos(), im: r * (t / 2.0).sin() }, s)
});

func!(impower(cx, a) -> Value {
    let (z, s) = one_complex(cx, a)?;
    let p = n(cx, a, 1)?;
    let (r, t) = polar(z);
    if r == 0.0 {
        return if p > 0.0 { complex_out(z, s) } else { Err(Num) };
    }
    let r = r.powf(p);
    complex_out(Complex { re: r * (t * p).cos(), im: r * (t * p).sin() }, s)
});

func!(imexp(cx, a) -> Value {
    let (z, s) = one_complex(cx, a)?;
    let e = z.re.exp();
    complex_out(Complex { re: e * z.im.cos(), im: e * z.im.sin() }, s)
});

func!(imln(cx, a) -> Value {
    let (z, s) = one_complex(cx, a)?;
    let (r, t) = polar(z);
    if r == 0.0 {
        return Err(Num);
    }
    complex_out(Complex { re: r.ln(), im: t }, s)
});

func!(imsin(cx, a) -> Value {
    let (z, s) = one_complex(cx, a)?;
    complex_out(Complex { re: z.re.sin() * z.im.cosh(), im: z.re.cos() * z.im.sinh() }, s)
});

func!(imcos(cx, a) -> Value {
    let (z, s) = one_complex(cx, a)?;
    complex_out(Complex { re: z.re.cos() * z.im.cosh(), im: -z.re.sin() * z.im.sinh() }, s)
});

// ---------------------------------------------------------------------------
// Financial

fn pmt_of(rate: f64, nper: f64, pv: f64, fv: f64, due: bool) -> f64 {
    if rate == 0.0 {
        return -(pv + fv) / nper;
    }
    let g = (1.0 + rate).powf(nper);
    -(rate * (fv + pv * g)) / ((1.0 + rate * due as u8 as f64) * (g - 1.0))
}

fn fv_of(rate: f64, nper: f64, pmt: f64, pv: f64, due: bool) -> f64 {
    if rate == 0.0 {
        return -(pv + pmt * nper);
    }
    let g = (1.0 + rate).powf(nper);
    -(pv * g + pmt * (1.0 + rate * due as u8 as f64) * (g - 1.0) / rate)
}

/// The interest part of payment `per`.
fn ipmt_of(rate: f64, per: f64, nper: f64, pv: f64, fv: f64, due: bool) -> f64 {
    let pmt = pmt_of(rate, nper, pv, fv, due);
    let i = if per == 1.0 {
        if due { 0.0 } else { -pv }
    } else if due {
        fv_of(rate, per - 2.0, pmt, pv, true) - pmt
    } else {
        fv_of(rate, per - 1.0, pmt, pv, false)
    };
    i * rate
}

/// IPMT and PPMT's arguments: rate, period, periods, pv, fv, due.
fn per_args(cx: &mut Ctx, a: &[Expr]) -> Result<(f64, f64, f64, f64, f64, bool), CellError> {
    let (rate, per, nper, pv) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, n(cx, a, 3)?);
    let fv = cx.num_or(a, 4, 0.0)?;
    let due = cx.num_or(a, 5, 0.0)? != 0.0;
    if per < 1.0 || per > nper {
        return Err(Num);
    }
    Ok((rate, per, nper, pv, fv, due))
}

func!(ipmt(cx, a) -> f64 {
    let (rate, per, nper, pv, fv, due) = per_args(cx, a)?;
    Ok(ipmt_of(rate, per, nper, pv, fv, due))
});

func!(ppmt(cx, a) -> f64 {
    let (rate, per, nper, pv, fv, due) = per_args(cx, a)?;
    Ok(pmt_of(rate, nper, pv, fv, due) - ipmt_of(rate, per, nper, pv, fv, due))
});

fn cumulative(cx: &mut Ctx, a: &[Expr], interest: bool) -> Result<f64, CellError> {
    let (rate, nper, pv) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    let (start, end, kind) = (n(cx, a, 3)?.trunc(), n(cx, a, 4)?.trunc(), n(cx, a, 5)?);
    if rate <= 0.0 || nper <= 0.0 || pv <= 0.0 || start < 1.0 || end < start || end > nper || (kind != 0.0 && kind != 1.0) {
        return Err(Num);
    }
    let due = kind == 1.0;
    let pmt = pmt_of(rate, nper, pv, 0.0, due);
    let mut sum = 0.0;
    let mut p = start;
    while p <= end {
        let i = ipmt_of(rate, p, nper, pv, 0.0, due);
        sum += if interest { i } else { pmt - i };
        p += 1.0;
    }
    Ok(sum)
}

func!(cumipmt(cx, a) -> f64 { cumulative(cx, a, true) });

func!(cumprinc(cx, a) -> f64 { cumulative(cx, a, false) });

func!(ispmt(cx, a) -> f64 {
    let (rate, per, nper, pv) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, n(cx, a, 3)?);
    if nper == 0.0 {
        return Err(Div0);
    }
    Ok(pv * rate * (per / nper - 1.0))
});

func!(sln(cx, a) -> f64 {
    let (cost, salvage, life) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    if life == 0.0 {
        return Err(Div0);
    }
    Ok((cost - salvage) / life)
});

func!(syd(cx, a) -> f64 {
    let (cost, salvage, life, per) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, n(cx, a, 3)?);
    if life <= 0.0 || per <= 0.0 || per > life {
        return Err(Num);
    }
    Ok((cost - salvage) * (life - per + 1.0) * 2.0 / (life * (life + 1.0)))
});

func!(ddb(cx, a) -> f64 {
    let (cost, salvage, life, period) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, n(cx, a, 3)?);
    let factor = cx.num_or(a, 4, 2.0)?;
    if cost < 0.0 || salvage < 0.0 || life <= 0.0 || period <= 0.0 || period > life || factor <= 0.0 {
        return Err(Num);
    }
    let rate = (factor / life).min(1.0);
    let old = if rate == 1.0 {
        if period == 1.0 { cost } else { 0.0 }
    } else {
        cost * (1.0 - rate).powf(period - 1.0)
    };
    let new = cost * (1.0 - rate).powf(period);
    let d = if new < salvage { old - salvage } else { old - new };
    Ok(d.max(0.0))
});

func!(db(cx, a) -> f64 {
    let (cost, salvage, life, period) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?, n(cx, a, 3)?.trunc());
    let month = cx.num_or(a, 4, 12.0)?.trunc();
    if cost < 0.0 || salvage < 0.0 || life <= 0.0 || period <= 0.0 || !(1.0..=12.0).contains(&month) || period > life + 1.0 || (period > life && month == 12.0) {
        return Err(Num);
    }
    if cost == 0.0 {
        return Ok(0.0);
    }
    let rate = ((1.0 - (salvage / cost).powf(1.0 / life)) * 1000.0).round() / 1000.0;
    let mut dep = cost * rate * month / 12.0;
    let mut total = dep;
    let mut p = 2.0;
    while p <= period {
        dep = if p == life + 1.0 { (cost - total) * rate * (12.0 - month) / 12.0 } else { (cost - total) * rate };
        total += dep;
        p += 1.0;
    }
    Ok(dep)
});

func!(effect(cx, a) -> f64 {
    let (rate, k) = (n(cx, a, 0)?, n(cx, a, 1)?.trunc());
    if rate <= 0.0 || k < 1.0 {
        return Err(Num);
    }
    Ok((1.0 + rate / k).powf(k) - 1.0)
});

func!(nominal(cx, a) -> f64 {
    let (rate, k) = (n(cx, a, 0)?, n(cx, a, 1)?.trunc());
    if rate <= 0.0 || k < 1.0 {
        return Err(Num);
    }
    Ok(k * ((1.0 + rate).powf(1.0 / k) - 1.0))
});

func!(pduration(cx, a) -> f64 {
    let (rate, pv, fv) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    if rate <= 0.0 || pv <= 0.0 || fv <= 0.0 {
        return Err(Num);
    }
    Ok((fv.ln() - pv.ln()) / (1.0 + rate).ln())
});

func!(rri(cx, a) -> f64 {
    let (periods, pv, fv) = (n(cx, a, 0)?, n(cx, a, 1)?, n(cx, a, 2)?);
    if periods <= 0.0 || pv == 0.0 {
        return Err(Num);
    }
    Ok((fv / pv).powf(1.0 / periods) - 1.0)
});

func!(fvschedule(cx, a) -> f64 {
    let mut p = n(cx, a, 0)?;
    let rates = array_arg(cx, &a[1])?;
    for r in &rates.data {
        p *= 1.0 + to_num(r)?;
    }
    Ok(p)
});

func!(mirr(cx, a) -> f64 {
    let v = nums_at(cx, a, 0)?;
    let (fr, rr) = (n(cx, a, 1)?, n(cx, a, 2)?);
    let count = v.len() as f64;
    let (mut pos, mut neg) = (0.0, 0.0);
    for (i, x) in v.iter().enumerate() {
        if *x > 0.0 {
            pos += x / (1.0 + rr).powi(i as i32);
        } else {
            neg += x / (1.0 + fr).powi(i as i32);
        }
    }
    if pos == 0.0 || neg == 0.0 || count < 2.0 {
        return Err(Div0);
    }
    Ok((-pos * (1.0 + rr).powf(count) / (neg * (1.0 + rr))).powf(1.0 / (count - 1.0)) - 1.0)
});

/// XNPV and XIRR's cash flows and their dates, as (amount, years after the
/// first date).
fn dated_flows(cx: &mut Ctx, a: &[Expr]) -> Result<Vec<(f64, f64)>, CellError> {
    let (v, d) = (array_arg(cx, &a[0])?, array_arg(cx, &a[1])?);
    if v.data.len() != d.data.len() {
        return Err(Num);
    }
    let mut out = Vec::new();
    let mut first = None;
    for (x, t) in v.data.iter().zip(&d.data) {
        let (x, t) = match (x, t) {
            (Value::Error(e), _) | (_, Value::Error(e)) => return Err(*e),
            (Value::Number(x), Value::Number(t)) => (*x, t.trunc()),
            _ => return Err(Val),
        };
        let t0 = *first.get_or_insert(t);
        if t < t0 || t < 0.0 {
            return Err(Num);
        }
        out.push((x, (t - t0) / 365.0));
    }
    if out.is_empty() {
        return Err(Num);
    }
    Ok(out)
}

fn xnpv_of(rate: f64, flows: &[(f64, f64)]) -> f64 {
    flows.iter().map(|(x, t)| x / (1.0 + rate).powf(*t)).sum()
}

func!(xnpv(cx, a) -> f64 {
    let rate = n(cx, a, 0)?;
    let flows = dated_flows(cx, &a[1..])?;
    if rate <= -1.0 {
        return Err(Num);
    }
    Ok(xnpv_of(rate, &flows))
});

func!(xirr(cx, a) -> f64 {
    let flows = dated_flows(cx, a)?;
    let mut r = cx.num_or(a, 2, 0.1)?;
    if !flows.iter().any(|f| f.0 > 0.0) || !flows.iter().any(|f| f.0 < 0.0) {
        return Err(Num);
    }
    for _ in 0..200 {
        let f = xnpv_of(r, &flows);
        let df: f64 = flows.iter().map(|(x, t)| -t * x / (1.0 + r).powf(t + 1.0)).sum();
        if df == 0.0 || !df.is_finite() {
            return Err(Num);
        }
        let next = r - f / df;
        if !next.is_finite() {
            return Err(Num);
        }
        let next = if next <= -1.0 { (r - 1.0) / 2.0 } else { next };
        if (next - r).abs() < 1e-12 {
            return Ok(next);
        }
        r = next;
    }
    Err(Num)
});

/// This module's functions: (name, implementation, fewest arguments, most
/// arguments, volatile), sorted by name.
pub(crate) const TABLE: &[Entry] = &[
    ("ACOS", acos, 1, 1, false),
    ("ACOSH", acosh, 1, 1, false),
    ("ACOT", acot, 1, 1, false),
    ("ACOTH", acoth, 1, 1, false),
    ("AGGREGATE", aggregate, 3, MANY, false),
    ("ARABIC", arabic, 1, 1, false),
    ("ASIN", asin, 1, 1, false),
    ("ASINH", asinh, 1, 1, false),
    ("ATAN", atan, 1, 1, false),
    ("ATAN2", atan2, 2, 2, false),
    ("ATANH", atanh, 1, 1, false),
    ("AVEDEV", avedev, 1, MANY, false),
    ("AVERAGEA", averagea, 1, MANY, false),
    ("BASE", base, 2, 3, false),
    ("BETA.DIST", beta_dist, 4, 6, false),
    ("BETA.INV", beta_inv, 3, 5, false),
    ("BETADIST", betadist, 3, 5, false),
    ("BETAINV", beta_inv, 3, 5, false),
    ("BIN2DEC", bin2dec, 1, 1, false),
    ("BIN2HEX", bin2hex, 1, 2, false),
    ("BIN2OCT", bin2oct, 1, 2, false),
    ("BINOM.DIST", binom_dist, 4, 4, false),
    ("BINOM.DIST.RANGE", binom_dist_range, 3, 4, false),
    ("BINOM.INV", binom_inv, 3, 3, false),
    ("BINOMDIST", binom_dist, 4, 4, false),
    ("BITAND", bitand, 2, 2, false),
    ("BITLSHIFT", bitlshift, 2, 2, false),
    ("BITOR", bitor, 2, 2, false),
    ("BITRSHIFT", bitrshift, 2, 2, false),
    ("BITXOR", bitxor, 2, 2, false),
    ("CEILING.MATH", ceiling_math, 1, 3, false),
    ("CEILING.PRECISE", ceiling_precise, 1, 2, false),
    ("CHIDIST", chisq_dist_rt, 2, 2, false),
    ("CHIINV", chisq_inv_rt, 2, 2, false),
    ("CHISQ.DIST", chisq_dist, 3, 3, false),
    ("CHISQ.DIST.RT", chisq_dist_rt, 2, 2, false),
    ("CHISQ.INV", chisq_inv, 2, 2, false),
    ("CHISQ.INV.RT", chisq_inv_rt, 2, 2, false),
    ("CHISQ.TEST", chisq_test, 2, 2, false),
    ("CHITEST", chisq_test, 2, 2, false),
    ("COMBIN", combin, 2, 2, false),
    ("COMBINA", combina, 2, 2, false),
    ("COMPLEX", complex, 2, 3, false),
    ("CONFIDENCE", confidence_norm, 3, 3, false),
    ("CONFIDENCE.NORM", confidence_norm, 3, 3, false),
    ("CONFIDENCE.T", confidence_t, 3, 3, false),
    ("CONVERT", convert, 3, 3, false),
    ("CORREL", correl, 2, 2, false),
    ("COS", cos, 1, 1, false),
    ("COSH", cosh, 1, 1, false),
    ("COT", cot, 1, 1, false),
    ("COTH", coth, 1, 1, false),
    ("COVAR", covariance_p, 2, 2, false),
    ("COVARIANCE.P", covariance_p, 2, 2, false),
    ("COVARIANCE.S", covariance_s, 2, 2, false),
    ("CRITBINOM", binom_inv, 3, 3, false),
    ("CSC", csc, 1, 1, false),
    ("CSCH", csch, 1, 1, false),
    ("CUMIPMT", cumipmt, 6, 6, false),
    ("CUMPRINC", cumprinc, 6, 6, false),
    ("DB", db, 4, 5, false),
    ("DDB", ddb, 4, 5, false),
    ("DEC2BIN", dec2bin, 1, 2, false),
    ("DEC2HEX", dec2hex, 1, 2, false),
    ("DEC2OCT", dec2oct, 1, 2, false),
    ("DECIMAL", decimal, 2, 2, false),
    ("DEGREES", degrees, 1, 1, false),
    ("DELTA", delta, 1, 2, false),
    ("DEVSQ", devsq, 1, MANY, false),
    ("EFFECT", effect, 2, 2, false),
    ("ERF", erf_fn, 1, 2, false),
    ("ERF.PRECISE", erf_precise, 1, 1, false),
    ("ERFC", erfc_fn, 1, 1, false),
    ("ERFC.PRECISE", erfc_fn, 1, 1, false),
    ("EXPON.DIST", expon_dist, 3, 3, false),
    ("EXPONDIST", expon_dist, 3, 3, false),
    ("F.DIST", f_dist, 4, 4, false),
    ("F.DIST.RT", f_dist_rt, 3, 3, false),
    ("F.INV", f_inv, 3, 3, false),
    ("F.INV.RT", f_inv_rt, 3, 3, false),
    ("F.TEST", f_test, 2, 2, false),
    ("FACTDOUBLE", factdouble, 1, 1, false),
    ("FDIST", f_dist_rt, 3, 3, false),
    ("FINV", f_inv_rt, 3, 3, false),
    ("FISHER", fisher, 1, 1, false),
    ("FISHERINV", fisherinv, 1, 1, false),
    ("FLOOR.MATH", floor_math, 1, 3, false),
    ("FLOOR.PRECISE", floor_precise, 1, 2, false),
    ("FORECAST", forecast, 3, 3, false),
    ("FORECAST.LINEAR", forecast, 3, 3, false),
    ("FREQUENCY", frequency, 2, 2, false),
    ("FTEST", f_test, 2, 2, false),
    ("FVSCHEDULE", fvschedule, 2, 2, false),
    ("GAMMA", gamma, 1, 1, false),
    ("GAMMA.DIST", gamma_dist, 4, 4, false),
    ("GAMMA.INV", gamma_inv, 3, 3, false),
    ("GAMMADIST", gamma_dist, 4, 4, false),
    ("GAMMAINV", gamma_inv, 3, 3, false),
    ("GAMMALN", gammaln, 1, 1, false),
    ("GAMMALN.PRECISE", gammaln, 1, 1, false),
    ("GAUSS", gauss, 1, 1, false),
    ("GCD", gcd, 1, MANY, false),
    ("GEOMEAN", geomean, 1, MANY, false),
    ("GESTEP", gestep, 1, 2, false),
    ("GROWTH", growth, 1, 4, false),
    ("HARMEAN", harmean, 1, MANY, false),
    ("HEX2BIN", hex2bin, 1, 2, false),
    ("HEX2DEC", hex2dec, 1, 1, false),
    ("HEX2OCT", hex2oct, 1, 2, false),
    ("HYPGEOM.DIST", hypgeom_dist, 5, 5, false),
    ("HYPGEOMDIST", hypgeom_dist, 4, 4, false),
    ("IMABS", imabs, 1, 1, false),
    ("IMAGINARY", imaginary, 1, 1, false),
    ("IMARGUMENT", imargument, 1, 1, false),
    ("IMCONJUGATE", imconjugate, 1, 1, false),
    ("IMCOS", imcos, 1, 1, false),
    ("IMDIV", imdiv, 2, 2, false),
    ("IMEXP", imexp, 1, 1, false),
    ("IMLN", imln, 1, 1, false),
    ("IMPOWER", impower, 2, 2, false),
    ("IMPRODUCT", improduct, 1, MANY, false),
    ("IMREAL", imreal, 1, 1, false),
    ("IMSIN", imsin, 1, 1, false),
    ("IMSQRT", imsqrt, 1, 1, false),
    ("IMSUB", imsub, 2, 2, false),
    ("IMSUM", imsum, 1, MANY, false),
    ("INTERCEPT", intercept, 2, 2, false),
    ("IPMT", ipmt, 4, 6, false),
    ("ISO.CEILING", ceiling_precise, 1, 2, false),
    ("ISPMT", ispmt, 4, 4, false),
    ("KURT", kurt, 1, MANY, false),
    ("LCM", lcm, 1, MANY, false),
    ("LINEST", linest, 1, 4, false),
    ("LOGEST", logest, 1, 4, false),
    ("LOGINV", lognorm_inv, 3, 3, false),
    ("LOGNORM.DIST", lognorm_dist, 4, 4, false),
    ("LOGNORM.INV", lognorm_inv, 3, 3, false),
    ("LOGNORMDIST", lognorm_dist, 3, 3, false),
    ("MAXA", maxa, 1, MANY, false),
    ("MINA", mina, 1, MANY, false),
    ("MIRR", mirr, 3, 3, false),
    ("MODE", mode_sngl, 1, MANY, false),
    ("MODE.MULT", mode_mult, 1, MANY, false),
    ("MODE.SNGL", mode_sngl, 1, MANY, false),
    ("MULTINOMIAL", multinomial, 1, MANY, false),
    ("NEGBINOM.DIST", negbinom_dist, 4, 4, false),
    ("NEGBINOMDIST", negbinom_dist, 3, 3, false),
    ("NOMINAL", nominal, 2, 2, false),
    ("NORM.DIST", norm_dist, 4, 4, false),
    ("NORM.INV", norm_inv_fn, 3, 3, false),
    ("NORM.S.DIST", norm_s_dist, 2, 2, false),
    ("NORM.S.INV", norm_s_inv, 1, 1, false),
    ("NORMDIST", norm_dist, 4, 4, false),
    ("NORMINV", norm_inv_fn, 3, 3, false),
    ("NORMSDIST", normsdist, 1, 1, false),
    ("NORMSINV", norm_s_inv, 1, 1, false),
    ("OCT2BIN", oct2bin, 1, 2, false),
    ("OCT2DEC", oct2dec, 1, 1, false),
    ("OCT2HEX", oct2hex, 1, 2, false),
    ("PDURATION", pduration, 3, 3, false),
    ("PEARSON", correl, 2, 2, false),
    ("PERCENTILE", percentile_inc_fn, 2, 2, false),
    ("PERCENTILE.EXC", percentile_exc_fn, 2, 2, false),
    ("PERCENTILE.INC", percentile_inc_fn, 2, 2, false),
    ("PERCENTRANK", percentrank_inc, 2, 3, false),
    ("PERCENTRANK.EXC", percentrank_exc, 2, 3, false),
    ("PERCENTRANK.INC", percentrank_inc, 2, 3, false),
    ("PERMUT", permut, 2, 2, false),
    ("PERMUTATIONA", permutationa, 2, 2, false),
    ("PHI", phi, 1, 1, false),
    ("POISSON", poisson_dist, 3, 3, false),
    ("POISSON.DIST", poisson_dist, 3, 3, false),
    ("PPMT", ppmt, 4, 6, false),
    ("QUARTILE", quartile_inc_fn, 2, 2, false),
    ("QUARTILE.EXC", quartile_exc_fn, 2, 2, false),
    ("QUARTILE.INC", quartile_inc_fn, 2, 2, false),
    ("RADIANS", radians, 1, 1, false),
    ("RANK.AVG", rank_avg, 2, 3, false),
    ("ROMAN", roman, 1, 2, false),
    ("RRI", rri, 3, 3, false),
    ("RSQ", rsq, 2, 2, false),
    ("SEC", sec, 1, 1, false),
    ("SECH", sech, 1, 1, false),
    ("SIN", sin, 1, 1, false),
    ("SINH", sinh, 1, 1, false),
    ("SKEW", skew, 1, MANY, false),
    ("SKEW.P", skew_p, 1, MANY, false),
    ("SLN", sln, 3, 3, false),
    ("SLOPE", slope, 2, 2, false),
    ("SQRTPI", sqrtpi, 1, 1, false),
    ("STANDARDIZE", standardize, 3, 3, false),
    ("STDEVA", stdeva, 1, MANY, false),
    ("STDEVPA", stdevpa, 1, MANY, false),
    ("STEYX", steyx, 2, 2, false),
    ("SUBTOTAL", subtotal, 2, MANY, false),
    ("SUMSQ", sumsq, 1, MANY, false),
    ("SUMX2MY2", sumx2my2, 2, 2, false),
    ("SUMX2PY2", sumx2py2, 2, 2, false),
    ("SUMXMY2", sumxmy2, 2, 2, false),
    ("SYD", syd, 4, 4, false),
    ("T.DIST", t_dist, 3, 3, false),
    ("T.DIST.2T", t_dist_2t, 2, 2, false),
    ("T.DIST.RT", t_dist_rt, 2, 2, false),
    ("T.INV", t_inv_fn, 2, 2, false),
    ("T.INV.2T", t_inv_2t, 2, 2, false),
    ("T.TEST", t_test, 4, 4, false),
    ("TAN", tan, 1, 1, false),
    ("TANH", tanh, 1, 1, false),
    ("TDIST", tdist, 3, 3, false),
    ("TINV", t_inv_2t, 2, 2, false),
    ("TREND", trend, 1, 4, false),
    ("TRIMMEAN", trimmean, 2, 2, false),
    ("TTEST", t_test, 4, 4, false),
    ("VARA", vara, 1, MANY, false),
    ("VARPA", varpa, 1, MANY, false),
    ("WEIBULL", weibull_dist, 4, 4, false),
    ("WEIBULL.DIST", weibull_dist, 4, 4, false),
    ("XIRR", xirr, 2, 3, false),
    ("XNPV", xnpv, 3, 3, false),
    ("Z.TEST", z_test, 2, 3, false),
    ("ZTEST", z_test, 2, 3, false),
];

/// Evaluating formulas in a fresh workbook, for this module's tests and its
/// siblings'.
#[cfg(test)]
pub(crate) mod testing {
    use crate::addr::CellRef;
    use crate::value::{CellError, Value};

    pub fn ev_in(b: &mut crate::Book, src: &str) -> Value {
        let c = CellRef::parse("Z100").unwrap();
        b.set_input(0, c, &format!("={src}")).unwrap_or_else(|e| panic!("{src}: {e}"));
        b.value(0, c).clone()
    }

    pub fn ev(src: &str) -> Value {
        ev_in(&mut crate::Book::new(), src)
    }

    pub fn num(src: &str) -> f64 {
        match ev(src) {
            Value::Number(n) => n,
            v => panic!("{src} gave {v:?}"),
        }
    }

    pub fn text(src: &str) -> String {
        match ev(src) {
            Value::Text(t) => t,
            v => panic!("{src} gave {v:?}"),
        }
    }

    pub fn err(src: &str) -> CellError {
        match ev(src) {
            Value::Error(e) => e,
            v => panic!("{src} gave {v:?}"),
        }
    }

    /// An array result written out by ARRAYTOTEXT's strict form.
    pub fn arr(src: &str) -> String {
        text(&format!("ARRAYTOTEXT({src},1)"))
    }

    /// `src` matches Excel's published `want` to the digits Excel shows.
    pub fn near(src: &str, want: f64, tol: f64) {
        let got = num(src);
        assert!((got - want).abs() <= tol, "{src} gave {got}, Excel {want}");
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{arr, err, near, num, text};
    use crate::value::CellError::{Div0, NA, Num, Value as Val};

    #[test]
    fn normal_family() {
        near("NORM.DIST(42,40,1.5,TRUE)", 0.908_788_8, 1e-7);
        near("NORM.DIST(42,40,1.5,FALSE)", 0.109_340_05, 1e-7);
        near("NORM.INV(0.908789,40,1.5)", 42.000_002, 1e-6);
        near("NORM.S.DIST(1.333333,TRUE)", 0.908_788_726, 1e-9);
        near("NORM.S.DIST(1.333333,FALSE)", 0.164_010_148, 1e-9);
        near("NORM.S.INV(0.908789)", 1.333_334_7, 1e-6);
        near("NORMSDIST(0)", 0.5, 1e-15);
        near("NORM.S.INV(0.975)", 1.959_963_984_540_054, 1e-12);
        near("NORM.S.INV(1E-10)", -6.361_340_902_404_056, 1e-9);
        near("LOGNORM.DIST(4,3.5,1.2,TRUE)", 0.039_083_6, 1e-7);
        near("LOGNORM.DIST(4,3.5,1.2,FALSE)", 0.017_617_6, 1e-7);
        near("LOGNORM.INV(0.039084,3.5,1.2)", 4.000_025_2, 1e-6);
        near("STANDARDIZE(42,40,1.5)", 1.333_333_33, 1e-8);
        near("PHI(0.75)", 0.301_137_432, 1e-9);
        near("GAUSS(2)", 0.477_249_868, 1e-9);
        near("FISHER(0.75)", 0.972_955_074, 1e-9);
        near("FISHERINV(0.972955)", 0.75, 1e-6);
        near("CONFIDENCE.NORM(0.05,2.5,50)", 0.692_951_912, 1e-9);
        near("CONFIDENCE.T(0.05,1,50)", 0.284_196_855, 1e-9);
        assert_eq!(err("NORM.DIST(1,0,0,TRUE)"), Num);
        assert_eq!(err("NORM.INV(1,0,1)"), Num);
        assert_eq!(err("NORM.S.INV(0)"), Num);
        assert_eq!(err("LOGNORM.DIST(0,1,1,TRUE)"), Num);
    }

    #[test]
    fn t_chi_f() {
        near("T.DIST(60,1,TRUE)", 0.994_695_33, 1e-8);
        near("T.DIST(8,3,FALSE)", 0.000_736_91, 1e-8);
        near("T.DIST.2T(1.959999998,60)", 0.054_644_93, 1e-8);
        near("T.DIST.RT(1.959999998,60)", 0.027_322_46, 1e-8);
        near("TDIST(1.959999998,60,2)", 0.054_644_93, 1e-8);
        near("T.INV(0.75,2)", 0.816_496_581, 1e-9);
        near("T.INV.2T(0.546449,60)", 0.606_533_076, 1e-8);
        near("TINV(0.05,10)", 2.228_138_852, 1e-9);
        near("CHISQ.DIST(0.5,1,TRUE)", 0.520_499_878, 1e-9);
        near("CHISQ.DIST(2,3,FALSE)", 0.207_553_749, 1e-9);
        near("CHISQ.DIST.RT(18.307,10)", 0.050_000_589, 1e-9);
        near("CHISQ.INV(0.93,1)", 3.283_020_287, 1e-8);
        near("CHISQ.INV(0.6,2)", 1.832_581_464, 1e-8);
        near("CHISQ.INV.RT(0.050001,10)", 18.306_973_46, 1e-7);
        near("CHISQ.TEST({58,35;11,25;10,23},{45.35,47.65;17.56,18.44;16.09,16.91})", 0.000_308_192, 1e-9);
        near("F.DIST(15.2069,6,4,TRUE)", 0.99, 1e-6);
        near("F.DIST(15.2069,6,4,FALSE)", 0.001_223_792, 1e-9);
        near("F.DIST.RT(15.2068649,6,4)", 0.01, 1e-8);
        near("F.INV(0.01,6,4)", 0.109_309_914, 1e-8);
        near("F.INV.RT(0.01,6,4)", 15.206_864_9, 1e-6);
        near("F.TEST({6,7,9,15,21},{20,28,31,38,40})", 0.648_317_847, 1e-9);
        near("T.TEST({3,4,5,8,9,1,2,4,5},{6,19,3,2,14,4,5,17,1},2,1)", 0.196_015_785, 1e-9);
        near("Z.TEST({3,6,7,8,6,5,4,2,1,9},4)", 0.090_574_197, 1e-9);
        near("Z.TEST({3,6,7,8,6,5,4,2,1,9},6)", 0.863_043_389, 1e-9);
        assert_eq!(err("T.DIST(1,0,TRUE)"), Num);
        assert_eq!(err("T.DIST.2T(-1,2)"), Num);
        assert_eq!(err("CHISQ.DIST(-1,2,TRUE)"), Num);
        assert_eq!(err("T.TEST({1,2},{1,2},3,1)"), Num);
    }

    #[test]
    fn other_distributions() {
        near("EXPON.DIST(0.2,10,TRUE)", 0.864_664_717, 1e-9);
        near("EXPON.DIST(0.2,10,FALSE)", 1.353_352_832, 1e-9);
        near("GAMMA.DIST(10.00001131,9,2,FALSE)", 0.032_639, 1e-6);
        near("GAMMA.DIST(10.00001131,9,2,TRUE)", 0.068_094, 1e-6);
        near("GAMMA.INV(0.068094,9,2)", 10.000_011_2, 1e-6);
        near("GAMMA(2.5)", 1.329_340_388, 1e-9);
        near("GAMMA(-3.75)", 0.267_866_129, 1e-9);
        near("GAMMA(5)", 24.0, 0.0);
        near("GAMMALN(4)", 1.791_759_469, 1e-9);
        near("BETA.DIST(2,8,10,TRUE,1,3)", 0.685_470_581, 1e-9);
        near("BETA.DIST(2,8,10,FALSE,1,3)", 1.483_764_648, 1e-9);
        near("BETA.INV(0.685470581,8,10,1,3)", 2.0, 1e-8);
        near("WEIBULL.DIST(105,20,100,TRUE)", 0.929_581, 1e-6);
        near("WEIBULL.DIST(105,20,100,FALSE)", 0.035_588_864, 1e-9);
        near("BINOM.DIST(6,10,0.5,FALSE)", 0.205_078_125, 1e-12);
        near("BINOM.DIST(6,10,0.5,TRUE)", 0.828_125, 1e-12);
        near("BINOM.DIST.RANGE(60,0.75,48)", 0.083_974_967, 1e-9);
        near("BINOM.DIST.RANGE(60,0.75,45,50)", 0.523_629_793, 1e-9);
        near("BINOM.INV(6,0.5,0.75)", 4.0, 0.0);
        near("NEGBINOM.DIST(10,5,0.25,TRUE)", 0.313_514_058, 1e-9);
        near("NEGBINOM.DIST(10,5,0.25,FALSE)", 0.055_048_660, 1e-9);
        near("HYPGEOM.DIST(1,4,8,20,TRUE)", 0.465_428_277, 1e-9);
        near("HYPGEOM.DIST(1,4,8,20,FALSE)", 0.363_261_094, 1e-9);
        near("POISSON.DIST(2,5,TRUE)", 0.124_652_019, 1e-9);
        near("POISSON.DIST(2,5,FALSE)", 0.084_224_337, 1e-9);
        assert_eq!(num("PERMUT(100,3)"), 970_200.0);
        assert_eq!(num("PERMUTATIONA(3,2)"), 9.0);
        assert_eq!(num("COMBIN(8,2)"), 28.0);
        assert_eq!(num("COMBINA(4,3)"), 20.0);
        assert_eq!(err("GAMMA(0)"), Num);
        assert_eq!(err("GAMMA(-2)"), Num);
        assert_eq!(err("BINOM.DIST(11,10,0.5,TRUE)"), Num);
        assert_eq!(err("PERMUT(2,3)"), Num);
    }

    #[test]
    fn descriptive() {
        near("AVEDEV(4,5,6,7,5,4,3)", 1.020_408_163, 1e-9);
        assert_eq!(num("DEVSQ(4,5,8,7,11,4,3)"), 48.0);
        near("GEOMEAN(4,5,8,7,11,4,3)", 5.476_986_969, 1e-9);
        near("HARMEAN(4,5,8,7,11,4,3)", 5.028_375_962, 1e-9);
        near("KURT(3,4,5,2,3,4,5,6,4,7)", -0.151_799_637, 1e-9);
        near("SKEW(3,4,5,2,3,4,5,6,4,7)", 0.359_543_071, 1e-9);
        near("SKEW.P(3,4,5,2,3,4,5,6,4,7)", 0.303_193_339, 1e-9);
        near("TRIMMEAN({4,5,6,7,2,3,4,5,1,2,3},0.2)", 3.777_777_778, 1e-9);
        assert_eq!(num("MODE.SNGL({5.6,4,4,3,2,4})"), 4.0);
        assert_eq!(num("MODE(1,2,2,3,3)"), 2.0);
        assert_eq!(arr("MODE.MULT({1,2,3,4,3,2,1,2,3})"), "{2;3}");
        assert_eq!(num("AVERAGEA(10,7,9,2,\"5\")"), 6.6);
        assert_eq!(num("MAXA({0.1,0.2},TRUE)"), 1.0);
        near("STDEVA(1345,1301,1368,1322,1310,1370,1318,1350,1303,1299)", 27.463_915_719, 1e-8);
        assert_eq!(err("MODE(1,2,3)"), NA);
        assert_eq!(err("GEOMEAN(1,0)"), Num);
        assert_eq!(err("KURT(1,2,3)"), Div0);
    }

    #[test]
    fn percentiles_and_ranks() {
        near("PERCENTILE.INC({1,3,2,4},0.3)", 1.9, 1e-12);
        near("PERCENTILE({1,3,2,4},0.3)", 1.9, 1e-12);
        near("PERCENTILE.EXC({1,2,3,6,6,6,7,8,9},0.25)", 2.5, 1e-12);
        assert_eq!(err("PERCENTILE.EXC({1,2,3,6,6,6,7,8,9},0)"), Num);
        assert_eq!(err("PERCENTILE.EXC({1,2,3,6,6,6,7,8,9},0.01)"), Num);
        assert_eq!(err("PERCENTILE.INC({1,2},1.5)"), Num);
        assert_eq!(num("QUARTILE.INC({1,2,4,7,8,9,10,12},1)"), 3.5);
        assert_eq!(num("QUARTILE({1,2,4,7,8,9,10,12},4)"), 12.0);
        assert_eq!(num("QUARTILE.EXC({6,7,15,36,39,40,41,42,43,47,49},1)"), 15.0);
        assert_eq!(num("QUARTILE.EXC({6,7,15,36,39,40,41,42,43,47,49},3)"), 43.0);
        assert_eq!(err("QUARTILE.EXC({1,2,3},4)"), Num);
        assert_eq!(num("PERCENTRANK.INC({13,12,11,8,4,3,2,1,1,1},2)"), 0.333);
        assert_eq!(num("PERCENTRANK.INC({13,12,11,8,4,3,2,1,1,1},4)"), 0.555);
        assert_eq!(num("PERCENTRANK.INC({13,12,11,8,4,3,2,1,1,1},8)"), 0.666);
        assert_eq!(num("PERCENTRANK.INC({13,12,11,8,4,3,2,1,1,1},5)"), 0.583);
        assert_eq!(num("PERCENTRANK.EXC({1,2,3,6,6,6,7,8,9},7)"), 0.7);
        assert_eq!(num("PERCENTRANK.EXC({1,2,3,6,6,6,7,8,9},5.43)"), 0.381);
        assert_eq!(num("PERCENTRANK.EXC({1,2,3,6,6,6,7,8,9},5.43,1)"), 0.3);
        assert_eq!(err("PERCENTRANK({1,2},3)"), NA);
        assert_eq!(num("RANK.AVG(94,{89,88,92,101,94,97,95})"), 4.0);
        assert_eq!(num("RANK.AVG(2,{1,2,2,3},1)"), 2.5);
        assert_eq!(err("RANK.AVG(5,{1,2})"), NA);
        assert_eq!(arr("FREQUENCY({79,85,78,85,50,81,95,88,97},{70,79,89})"), "{1;2;4;2}");
        assert_eq!(arr("FREQUENCY({1,2,3},{2,1})"), "{1;1;1}");
    }

    #[test]
    fn regression() {
        near("CORREL({3,2,4,5,6},{9,7,12,15,17})", 0.997_054_486, 1e-9);
        near("PEARSON({9,7,5,3,1},{10,6,1,5,3})", 0.699_379, 1e-6);
        near("COVARIANCE.P({3,2,4,5,6},{9,7,12,15,17})", 5.2, 1e-12);
        near("COVARIANCE.S({2,4,8},{5,11,12})", 9.666_666_667, 1e-9);
        near("SLOPE({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})", 0.305_555_556, 1e-9);
        near("INTERCEPT({2,3,9,1,8},{6,5,11,7,5})", 0.048_387_097, 1e-9);
        near("RSQ({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})", 0.057_950_192, 1e-9);
        near("STEYX({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})", 3.305_718_950, 1e-9);
        near("FORECAST.LINEAR(30,{6,7,9,15,21},{20,28,31,38,40})", 10.607_253, 1e-6);
        assert_eq!(err("CORREL({1,2},{1,2,3})"), NA);
        assert_eq!(err("SLOPE({1,2},{3,3})"), Div0);
        assert_eq!(arr("LINEST({1,9,5,7},{0,4,2,3})"), "{2,1}");
        near("INDEX(LINEST({3100;4500;4400;5400;7500;8100},{1;2;3;4;5;6}),1)", 1_000.0, 1e-9);
        near("INDEX(LINEST({3100;4500;4400;5400;7500;8100},{1;2;3;4;5;6}),2)", 2_000.0, 1e-9);
        near("INDEX(LINEST({3100;4500;4400;5400;7500;8100},{1;2;3;4;5;6},TRUE,TRUE),3,1)", 0.933_831_376_734_258, 1e-12);
        near("INDEX(LINEST({3100;4500;4400;5400;7500;8100},{1;2;3;4;5;6},TRUE,TRUE),4,2)", 4.0, 1e-9);
        assert_eq!(err("INDEX(LINEST({1;2;3.5;3.9},{1,2;2,1;3,5;4,4},TRUE,TRUE),3,3)"), NA);
        near("INDEX(LINEST({1;2;3.5;3.9},{1,2;2,1;3,5;4,4}),1,2)", 0.86, 1e-12);
        near("INDEX(LINEST({1;2;3.5;3.9},{1,2;2,1;3,5;4,4}),1,3)", -0.03, 1e-12);
        near("INDEX(LINEST({1;2;3.5;3.9},{1,2;2,1;3,5;4,4}),1,1)", 0.16, 1e-12);
        near("INDEX(TREND({1;9;5;7},{0;4;2;3},{5}),1)", 11.0, 1e-9);
        assert_eq!(arr("TREND({1,9,5,7},{0,4,2,3},{5,6})"), "{11,13}");
        near("INDEX(GROWTH({33100;47300;69000;102000;150000;220000},{11;12;13;14;15;16},{17;18}),1)", 320_196.718_363_633, 1e-6);
        near("INDEX(GROWTH({33100;47300;69000;102000;150000;220000},{11;12;13;14;15;16},{17;18}),2)", 468_536.054_184_59, 1e-6);
        near("INDEX(LOGEST({33100;47300;69000;102000;150000;220000},{11;12;13;14;15;16}),1)", 1.463_275_628, 1e-9);
        near("INDEX(LOGEST({33100;47300;69000;102000;150000;220000},{11;12;13;14;15;16}),2)", 495.304_770_1, 1e-6);
    }

    #[test]
    fn math() {
        assert_eq!(num("SUMSQ(3,4)"), 25.0);
        assert_eq!(num("SUMX2MY2({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})"), -55.0);
        assert_eq!(num("SUMX2PY2({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})"), 521.0);
        assert_eq!(num("SUMXMY2({2,3,9,1,8,7,5},{6,5,11,7,5,4,4})"), 79.0);
        assert_eq!(num("CEILING.MATH(24.3,5)"), 25.0);
        assert_eq!(num("CEILING.MATH(6.7)"), 7.0);
        assert_eq!(num("CEILING.MATH(-8.1,2)"), -8.0);
        assert_eq!(num("CEILING.MATH(-5.5,2,-1)"), -6.0);
        assert_eq!(num("FLOOR.MATH(24.3,5)"), 20.0);
        assert_eq!(num("FLOOR.MATH(6.7)"), 6.0);
        assert_eq!(num("FLOOR.MATH(-8.1,2)"), -10.0);
        assert_eq!(num("FLOOR.MATH(-5.5,2,-1)"), -4.0);
        assert_eq!(num("CEILING.PRECISE(-4.6,-2)"), -4.0);
        assert_eq!(num("FLOOR.PRECISE(-3.2,-1)"), -4.0);
        assert_eq!(num("ISO.CEILING(4.3)"), 5.0);
        assert_eq!(num("GCD(24,36)"), 12.0);
        assert_eq!(num("GCD(5,0)"), 5.0);
        assert_eq!(num("LCM(24,36)"), 72.0);
        assert_eq!(num("LCM(5,2)"), 10.0);
        assert_eq!(err("GCD(-1,2)"), Num);
        assert_eq!(num("FACTDOUBLE(6)"), 48.0);
        assert_eq!(num("FACTDOUBLE(7)"), 105.0);
        assert_eq!(num("MULTINOMIAL(2,3,4)"), 1260.0);
        assert_eq!(text("BASE(7,2)"), "111");
        assert_eq!(text("BASE(100,16)"), "64");
        assert_eq!(text("BASE(15,2,10)"), "0000001111");
        assert_eq!(num("DECIMAL(\"FF\",16)"), 255.0);
        assert_eq!(num("DECIMAL(111,2)"), 7.0);
        assert_eq!(num("DECIMAL(\"zap\",36)"), 45745.0);
        assert_eq!(text("ROMAN(499,0)"), "CDXCIX");
        assert_eq!(text("ROMAN(499,1)"), "LDVLIV");
        assert_eq!(text("ROMAN(499,2)"), "XDIX");
        assert_eq!(text("ROMAN(499,3)"), "VDIV");
        assert_eq!(text("ROMAN(499,4)"), "ID");
        assert_eq!(text("ROMAN(2013,FALSE)"), "MMXIII");
        assert_eq!(text("ROMAN(1999)"), "MCMXCIX");
        assert_eq!(err("ROMAN(4000)"), Val);
        assert_eq!(num("ARABIC(\"LVII\")"), 57.0);
        assert_eq!(num("ARABIC(\"mcmxii\")"), 1912.0);
        assert_eq!(num("ARABIC(\"-MMXI\")"), -2011.0);
        assert_eq!(num("ARABIC(\"\")"), 0.0);
        assert_eq!(err("ARABIC(\"ABC\")"), Val);
        near("SIN(PI()/6)", 0.5, 1e-15);
        near("ATAN2(1,1)", std::f64::consts::FRAC_PI_4, 1e-15);
        near("DEGREES(PI())", 180.0, 1e-12);
        near("ACOT(2)", 0.463_647_609, 1e-9);
        near("COTH(2)", 1.037_314_721, 1e-9);
        near("SQRTPI(2)", 2.506_628_275, 1e-9);
        assert_eq!(err("ATAN2(0,0)"), Div0);
        assert_eq!(err("COT(0)"), Div0);
        assert_eq!(err("ASIN(2)"), Num);
        assert_eq!(err("SIN(2^27)"), Num);
    }

    #[test]
    fn subtotal_and_aggregate() {
        let mut b = crate::Book::new();
        let rows: Vec<Vec<String>> = [["120"], ["10"], ["150"], ["23"]].iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
        b.set_inputs(0, crate::addr::CellRef::new(0, 0), &rows).unwrap();
        b.set_input(0, crate::addr::CellRef::new(4, 0), "=SUBTOTAL(9,A1:A4)").unwrap();
        b.set_input(0, crate::addr::CellRef::new(5, 0), "#DIV/0!").unwrap();
        let ev = |b: &mut crate::Book, s: &str| super::testing::ev_in(b, s);
        assert_eq!(ev(&mut b, "SUBTOTAL(9,A1:A5)"), crate::value::Value::Number(303.0));
        assert_eq!(ev(&mut b, "SUBTOTAL(1,A1:A4)"), crate::value::Value::Number(75.75));
        assert_eq!(ev(&mut b, "AGGREGATE(4,6,A1:A6)"), crate::value::Value::Number(303.0));
        assert_eq!(ev(&mut b, "AGGREGATE(14,6,A1:A6,3)"), crate::value::Value::Number(120.0));
        assert_eq!(ev(&mut b, "AGGREGATE(9,4,A1:A5)"), crate::value::Value::Number(606.0));
        assert_eq!(ev(&mut b, "AGGREGATE(9,0,A1:A6)"), crate::value::Value::Error(Div0));
        assert_eq!(ev(&mut b, "AGGREGATE(15,6,A1:A6,6)"), crate::value::Value::Error(Num));
        b.edit_meta(0, |m| m.rows.set_hidden(1, 1, true));
        assert_eq!(ev(&mut b, "SUBTOTAL(109,A1:A4)"), crate::value::Value::Number(293.0));
        assert_eq!(ev(&mut b, "SUBTOTAL(9,A1:A4)"), crate::value::Value::Number(303.0));
        assert_eq!(ev(&mut b, "AGGREGATE(9,5,A1:A4)"), crate::value::Value::Number(293.0));
        assert_eq!(ev(&mut b, "SUBTOTAL(12,A1:A4)"), crate::value::Value::Error(Val));
        // Rows an AutoFilter hides are left out by 1 to 11 as well.
        b.edit_meta(0, |m| m.filter = Some(crate::sheet::AutoFilter::new(crate::addr::Range::parse("A1:A4").unwrap())));
        assert_eq!(ev(&mut b, "SUBTOTAL(9,A1:A4)"), crate::value::Value::Number(293.0));
    }

    #[test]
    fn engineering() {
        assert_eq!(num("BIN2DEC(1100100)"), 100.0);
        assert_eq!(num("BIN2DEC(1111111111)"), -1.0);
        assert_eq!(text("BIN2HEX(11111011,4)"), "00FB");
        assert_eq!(text("BIN2HEX(1110)"), "E");
        assert_eq!(text("BIN2HEX(1111111111)"), "FFFFFFFFFF");
        assert_eq!(text("BIN2OCT(1001,3)"), "011");
        assert_eq!(text("BIN2OCT(1100100)"), "144");
        assert_eq!(text("DEC2BIN(9,4)"), "1001");
        assert_eq!(text("DEC2BIN(-100)"), "1110011100");
        assert_eq!(text("DEC2HEX(100,4)"), "0064");
        assert_eq!(text("DEC2HEX(-54)"), "FFFFFFFFCA");
        assert_eq!(text("DEC2HEX(28)"), "1C");
        assert_eq!(text("DEC2OCT(58,3)"), "072");
        assert_eq!(text("DEC2OCT(-100)"), "7777777634");
        assert_eq!(text("HEX2BIN(\"F\",8)"), "00001111");
        assert_eq!(text("HEX2BIN(\"FFFFFFFE00\")"), "1000000000");
        assert_eq!(num("HEX2DEC(\"A5\")"), 165.0);
        assert_eq!(num("HEX2DEC(\"FFFFFFFF5B\")"), -165.0);
        assert_eq!(text("HEX2OCT(\"F\",3)"), "017");
        assert_eq!(text("OCT2BIN(3,3)"), "011");
        assert_eq!(text("OCT2BIN(7777777000)"), "1000000000");
        assert_eq!(num("OCT2DEC(54)"), 44.0);
        assert_eq!(num("OCT2DEC(7777777533)"), -165.0);
        assert_eq!(text("OCT2HEX(100,4)"), "0040");
        assert_eq!(text("OCT2HEX(7777777533)"), "FFFFFFFF5B");
        assert_eq!(err("DEC2BIN(512)"), Num);
        assert_eq!(err("DEC2BIN(9,3)"), Num);
        assert_eq!(err("BIN2DEC(102)"), Num);
        assert_eq!(err("HEX2BIN(\"200\")"), Num);
        assert_eq!(num("BITAND(13,25)"), 9.0);
        assert_eq!(num("BITOR(23,10)"), 31.0);
        assert_eq!(num("BITXOR(5,3)"), 6.0);
        assert_eq!(num("BITLSHIFT(4,2)"), 16.0);
        assert_eq!(num("BITRSHIFT(13,2)"), 3.0);
        assert_eq!(num("BITLSHIFT(13,-2)"), 3.0);
        assert_eq!(err("BITAND(1.5,1)"), Num);
        assert_eq!(err("BITAND(-1,1)"), Num);
        assert_eq!(num("DELTA(5,4)"), 0.0);
        assert_eq!(num("DELTA(0.5,0.5)"), 1.0);
        assert_eq!(num("GESTEP(5,4)"), 1.0);
        assert_eq!(num("GESTEP(-4,-5)"), 1.0);
        near("ERF(0.745)", 0.707_928_920, 1e-9);
        near("ERF(1)", 0.842_700_793, 1e-9);
        near("ERF(0,1)", 0.842_700_793, 1e-9);
        near("ERF(-1)", -0.842_700_793, 1e-9);
        near("ERFC(1)", 0.157_299_207, 1e-9);
        near("ERFC(5)", 1.537_459_794_428e-12, 1e-22);
        near("ERF.PRECISE(0.745)", 0.707_928_920, 1e-9);
    }

    #[test]
    fn convert() {
        assert_eq!(num("CONVERT(1,\"lbm\",\"kg\")"), 0.453_592_37);
        assert_eq!(num("CONVERT(68,\"F\",\"C\")"), 20.0);
        assert_eq!(num("CONVERT(6,\"tsp\",\"tbs\")"), 2.0);
        near("CONVERT(6,\"gal\",\"l\")", 22.712_470_704, 1e-9);
        near("CONVERT(6,\"mi\",\"km\")", 9.656_064, 1e-12);
        near("CONVERT(6,\"km\",\"mi\")", 3.728_227_153, 1e-9);
        assert_eq!(num("CONVERT(6,\"in\",\"ft\")"), 0.5);
        near("CONVERT(6,\"cm\",\"in\")", 2.362_204_724, 1e-9);
        near("CONVERT(100,\"ft2\",\"m2\")", 9.290_304, 1e-12);
        assert_eq!(num("CONVERT(1,\"m2\",\"cm2\")"), 10_000.0);
        assert_eq!(num("CONVERT(1,\"kibyte\",\"bit\")"), 8192.0);
        assert_eq!(num("CONVERT(1,\"byte\",\"bit\")"), 8.0);
        assert_eq!(num("CONVERT(1,\"hr\",\"mn\")"), 60.0);
        assert_eq!(num("CONVERT(100,\"C\",\"K\")"), 373.15);
        assert_eq!(num("CONVERT(0,\"C\",\"F\")"), 32.0);
        assert_eq!(num("CONVERT(1,\"ml\",\"l\")"), 0.001);
        assert_eq!(err("CONVERT(2.5,\"ft\",\"sec\")"), NA);
        assert_eq!(err("CONVERT(1,\"furlong\",\"m\")"), NA);
    }

    #[test]
    fn complex_numbers() {
        assert_eq!(text("COMPLEX(3,4)"), "3+4i");
        assert_eq!(text("COMPLEX(3,4,\"j\")"), "3+4j");
        assert_eq!(text("COMPLEX(0,1)"), "i");
        assert_eq!(text("COMPLEX(0,-1)"), "-i");
        assert_eq!(text("COMPLEX(1.5,-2)"), "1.5-2i");
        assert_eq!(text("COMPLEX(3,0)"), "3");
        assert_eq!(err("COMPLEX(1,1,\"k\")"), Val);
        assert_eq!(num("IMREAL(\"6-9i\")"), 6.0);
        assert_eq!(num("IMAGINARY(\"3+4i\")"), 4.0);
        assert_eq!(num("IMAGINARY(\"-i\")"), -1.0);
        assert_eq!(num("IMABS(\"5+12i\")"), 13.0);
        near("IMARGUMENT(\"3+4i\")", 0.927_295_218, 1e-9);
        assert_eq!(text("IMCONJUGATE(\"3+4i\")"), "3-4i");
        assert_eq!(text("IMSUM(\"3+4i\",\"5-3i\")"), "8+i");
        assert_eq!(text("IMSUB(\"13+4i\",\"5+3i\")"), "8+i");
        assert_eq!(text("IMPRODUCT(\"3+4i\",\"5-3i\")"), "27+11i");
        assert_eq!(text("IMDIV(\"-238+240i\",\"10+24i\")"), "5+12i");
        assert_eq!(text("IMSQRT(\"1+i\")"), "1.09868411346781+0.455089860562227i");
        assert_eq!(text("IMLN(\"3+4i\")"), "1.6094379124341+0.927295218001612i");
        assert_eq!(err("IMSUM(\"1+i\",\"1+j\")"), Val);
        assert_eq!(err("IMREAL(\"1+2k\")"), Num);
        assert_eq!(err("IMDIV(\"1\",\"0\")"), Num);
    }

    #[test]
    fn financial() {
        near("IPMT(0.1/12,1,3*12,8000)", -66.666_666_67, 1e-8);
        near("IPMT(0.1,3,3,8000)", -292.447_129_9, 1e-7);
        near("PPMT(0.1/12,1,2*12,2000)", -75.62, 0.005);
        near("PPMT(0.08,10,10,200000)", -27_598.05, 0.005);
        near("CUMIPMT(0.09/12,30*12,125000,13,24,0)", -11_135.232_130_75, 1e-6);
        near("CUMIPMT(0.09/12,30*12,125000,1,1,0)", -937.5, 1e-9);
        near("CUMPRINC(0.09/12,30*12,125000,13,24,0)", -934.107_123_420_8, 1e-6);
        near("CUMPRINC(0.09/12,30*12,125000,1,1,0)", -68.278_271_180_4, 1e-8);
        assert_eq!(err("CUMIPMT(0,10,100,1,1,0)"), Num);
        assert_eq!(err("IPMT(0.1,0,3,8000)"), Num);
        assert_eq!(num("SLN(30000,7500,10)"), 2250.0);
        near("SYD(30000,7500,10,1)", 4_090.909_090_909, 1e-6);
        near("SYD(30000,7500,10,10)", 409.090_909_091, 1e-6);
        near("DB(1000000,100000,6,1,7)", 186_083.333_333_333, 1e-6);
        near("DB(1000000,100000,6,2,7)", 259_639.416_666_667, 1e-6);
        near("DB(1000000,100000,6,7,7)", 15_845.098_473_848, 1e-6);
        assert_eq!(err("DB(1000000,100000,6,8,7)"), Num);
        near("DDB(2400,300,10*365,1)", 1.315_068_493, 1e-8);
        near("DDB(2400,300,10*12,1,2)", 40.0, 1e-9);
        near("DDB(2400,300,10,1,2)", 480.0, 1e-9);
        near("DDB(2400,300,10,1,1.5)", 360.0, 1e-9);
        near("DDB(2400,300,10,10)", 22.122_547_2, 1e-6);
        near("EFFECT(0.0525,4)", 0.053_542_667, 1e-9);
        near("NOMINAL(0.053543,4)", 0.052_500_319, 1e-9);
        near("PDURATION(0.025,2000,2200)", 3.859_866_163, 1e-9);
        near("RRI(96,10000,11000)", 0.000_993_3, 1e-7);
        near("FVSCHEDULE(1,{0.09,0.11,0.1})", 1.330_89, 1e-12);
        near("ISPMT(0.1/12,1,36,8000000)", -64_814.814_814_815, 1e-6);
        near("MIRR({-120000,39000,30000,21000,37000,46000},0.1,0.12)", 0.126_094, 1e-6);
        near("MIRR({-120000,39000,30000,21000},0.1,0.12)", -0.048_044_655, 1e-9);
        near("XNPV(0.09,{-10000,2750,4250,3250,2750},{39448,39508,39751,39859,39904})", 2_086.647_602_44, 1e-6);
        near("XIRR({-10000,2750,4250,3250,2750},{39448,39508,39751,39859,39904},0.1)", 0.373_362_535, 1e-8);
        assert_eq!(err("XIRR({1,2},{39448,39508})"), Num);
        assert_eq!(err("XNPV(0.1,{1,2},{39448})"), Num);
    }
}
