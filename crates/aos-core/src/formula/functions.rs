//! The worksheet functions.
//!
//! Every function receives its arguments unevaluated, so IF and IFERROR only
//! evaluate the branch they need and lookups can read a range position by
//! position rather than as a copied array.

use std::collections::HashSet;
use std::rc::Rc;

use chrono::{Datelike, Months, NaiveDate};

use super::criteria::{Criteria, lookup_eq, wild_find};
use super::eval::{Array, Ctx, Grid, V, compare, power, to_bool, to_num, to_text};
use super::parser::Expr;
use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::date;
use crate::input;
use crate::numfmt::{self, round_half_away};
use crate::value::{CellError, Value, round15};

pub(crate) type FnImpl = fn(&mut Ctx, &[Expr]) -> V;

/// Variadic functions take up to 255 arguments, as in Excel.
pub(crate) const MANY: u8 = 255;

/// (name, implementation, fewest arguments, most arguments, volatile).
/// Each table is sorted by name.
pub(crate) type Entry = (&'static str, FnImpl, u8, u8, bool);

/// Every module's function table. A work package adds functions to its own
/// module's `TABLE`, never here; a new module is one more line. No name may
/// be in two tables (the test below checks).
const TABLES: &[&[Entry]] = &[
    TABLE,
    super::stats::TABLE,     // WP5: statistical and engineering
    super::text_more::TABLE, // WP5: the remaining text functions
    super::array::TABLE,     // WP5: dynamic arrays
    crate::notes::function::TABLE, // WP7: HYPERLINK
];

const TABLE: &[Entry] = &[
    ("ABS", abs, 1, 1, false),
    ("AND", and, 1, MANY, false),
    ("AVERAGE", average, 1, MANY, false),
    ("AVERAGEIF", averageif, 2, 3, false),
    ("AVERAGEIFS", averageifs, 3, MANY, false),
    ("CEILING", ceiling, 2, 2, false),
    ("CHAR", char_fn, 1, 1, false),
    ("CHOOSE", choose, 2, MANY, false),
    ("CODE", code, 1, 1, false),
    ("COLUMN", column, 0, 1, false),
    ("COLUMNS", columns, 1, 1, false),
    ("CONCAT", concat, 1, MANY, false),
    ("CONCATENATE", concatenate, 1, MANY, false),
    ("COUNT", count, 1, MANY, false),
    ("COUNTA", counta, 1, MANY, false),
    ("COUNTBLANK", countblank, 1, 1, false),
    ("COUNTIF", countif, 2, 2, false),
    ("COUNTIFS", countifs, 2, MANY, false),
    ("DATE", date_fn, 3, 3, false),
    ("DATEVALUE", datevalue, 1, 1, false),
    ("DAY", day, 1, 1, false),
    ("DAYS", days, 2, 2, false),
    ("EDATE", edate, 2, 2, false),
    ("EOMONTH", eomonth, 2, 2, false),
    ("EVEN", even, 1, 1, false),
    ("EXACT", exact, 2, 2, false),
    ("EXP", exp, 1, 1, false),
    ("FACT", fact, 1, 1, false),
    ("FALSE", false_fn, 0, 0, false),
    ("FIND", find, 2, 3, false),
    ("FLOOR", floor, 2, 2, false),
    ("FV", fv, 3, 5, false),
    ("HLOOKUP", hlookup, 3, 4, false),
    ("HOUR", hour, 1, 1, false),
    ("IF", if_fn, 2, 3, false),
    ("IFERROR", iferror, 2, 2, false),
    ("IFNA", ifna, 2, 2, false),
    ("IFS", ifs, 2, MANY, false),
    ("INDEX", index, 2, 3, false),
    ("INDIRECT", indirect, 1, 2, true),
    ("INT", int, 1, 1, false),
    ("IRR", irr, 1, 2, false),
    ("ISBLANK", isblank, 1, 1, false),
    ("ISERR", iserr, 1, 1, false),
    ("ISERROR", iserror, 1, 1, false),
    ("ISEVEN", iseven, 1, 1, false),
    ("ISLOGICAL", islogical, 1, 1, false),
    ("ISNA", isna, 1, 1, false),
    ("ISNONTEXT", isnontext, 1, 1, false),
    ("ISNUMBER", isnumber, 1, 1, false),
    ("ISODD", isodd, 1, 1, false),
    ("ISTEXT", istext, 1, 1, false),
    ("LARGE", large, 2, 2, false),
    ("LEFT", left, 1, 2, false),
    ("LEN", len, 1, 1, false),
    ("LN", ln, 1, 1, false),
    ("LOG", log, 1, 2, false),
    ("LOG10", log10, 1, 1, false),
    ("LOWER", lower, 1, 1, false),
    ("MATCH", match_fn, 2, 3, false),
    ("MAX", max, 1, MANY, false),
    ("MAXIFS", maxifs, 3, MANY, false),
    ("MEDIAN", median, 1, MANY, false),
    ("MID", mid, 3, 3, false),
    ("MIN", min, 1, MANY, false),
    ("MINIFS", minifs, 3, MANY, false),
    ("MINUTE", minute, 1, 1, false),
    ("MOD", mod_fn, 2, 2, false),
    ("MONTH", month, 1, 1, false),
    ("MROUND", mround, 2, 2, false),
    ("N", n_fn, 1, 1, false),
    ("NA", na, 0, 0, false),
    ("NETWORKDAYS", networkdays, 2, 3, false),
    ("NOT", not, 1, 1, false),
    ("NOW", now, 0, 0, true),
    ("NPER", nper, 3, 5, false),
    ("NPV", npv, 2, MANY, false),
    ("ODD", odd, 1, 1, false),
    ("OFFSET", offset, 3, 5, true),
    ("OR", or, 1, MANY, false),
    ("PI", pi, 0, 0, false),
    ("PMT", pmt, 3, 5, false),
    ("POWER", power_fn, 2, 2, false),
    ("PRODUCT", product, 1, MANY, false),
    ("PROPER", proper, 1, 1, false),
    ("PV", pv, 3, 5, false),
    ("QUOTIENT", quotient, 2, 2, false),
    ("RAND", rand, 0, 0, true),
    ("RANDBETWEEN", randbetween, 2, 2, true),
    ("RANK", rank, 2, 3, false),
    ("RANK.EQ", rank, 2, 3, false),
    ("RATE", rate, 3, 6, false),
    ("REPLACE", replace, 4, 4, false),
    ("REPT", rept, 2, 2, false),
    ("RIGHT", right, 1, 2, false),
    ("ROUND", round, 2, 2, false),
    ("ROUNDDOWN", rounddown, 2, 2, false),
    ("ROUNDUP", roundup, 2, 2, false),
    ("ROW", row, 0, 1, false),
    ("ROWS", rows, 1, 1, false),
    ("SEARCH", search, 2, 3, false),
    ("SECOND", second, 1, 1, false),
    ("SIGN", sign, 1, 1, false),
    ("SMALL", small, 2, 2, false),
    ("SQRT", sqrt, 1, 1, false),
    ("STDEV", stdev, 1, MANY, false),
    ("STDEV.P", stdevp, 1, MANY, false),
    ("STDEV.S", stdev, 1, MANY, false),
    ("STDEVP", stdevp, 1, MANY, false),
    ("SUBSTITUTE", substitute, 3, 4, false),
    ("SUM", sum, 1, MANY, false),
    ("SUMIF", sumif, 2, 3, false),
    ("SUMIFS", sumifs, 3, MANY, false),
    ("SUMPRODUCT", sumproduct, 1, MANY, false),
    ("T", t_fn, 1, 1, false),
    ("TEXT", text, 2, 2, false),
    ("TEXTJOIN", textjoin, 3, MANY, false),
    ("TIME", time, 3, 3, false),
    ("TIMEVALUE", timevalue, 1, 1, false),
    ("TODAY", today, 0, 0, true),
    ("TRIM", trim, 1, 1, false),
    ("TRUE", true_fn, 0, 0, false),
    ("TRUNC", trunc, 1, 2, false),
    ("UPPER", upper, 1, 1, false),
    ("VALUE", value_fn, 1, 1, false),
    ("VAR", var, 1, MANY, false),
    ("VAR.P", varp, 1, MANY, false),
    ("VAR.S", var, 1, MANY, false),
    ("VARP", varp, 1, MANY, false),
    ("VLOOKUP", vlookup, 3, 4, false),
    ("WEEKDAY", weekday, 1, 2, false),
    ("WORKDAY", workday, 2, 3, false),
    ("XLOOKUP", xlookup, 3, 6, false),
    ("XMATCH", xmatch, 2, 4, false),
    ("XOR", xor, 1, MANY, false),
    ("YEAR", year, 1, 1, false),
];

const N_TABLES: usize = TABLES.len();

const N_FUNCTIONS: usize = {
    let mut n = 0;
    let mut t = 0;
    while t < N_TABLES {
        n += TABLES[t].len();
        t += 1;
    }
    n
};

/// Byte order, as `str::cmp` and the tables' sorting use.
const fn str_before(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

/// Every table's names merged into one sorted list, at compile time.
const fn names() -> [&'static str; N_FUNCTIONS] {
    let mut out = [""; N_FUNCTIONS];
    let mut next = [0usize; N_TABLES];
    let mut n = 0;
    while n < N_FUNCTIONS {
        let mut best = N_TABLES;
        let mut t = 0;
        while t < N_TABLES {
            if next[t] < TABLES[t].len()
                && (best == N_TABLES || str_before(TABLES[t][next[t]].0, TABLES[best][next[best]].0))
            {
                best = t;
            }
            t += 1;
        }
        out[n] = TABLES[best][next[best]].0;
        next[best] += 1;
        n += 1;
    }
    out
}

const NAMES: [&str; N_FUNCTIONS] = names();

/// Every implemented function, sorted, for autocomplete and Insert Function.
pub const FUNCTIONS: &[&str] = &NAMES;

fn entry(name: &str) -> Option<&'static Entry> {
    TABLES.iter().find_map(|table| table.binary_search_by(|e| e.0.cmp(name)).ok().map(|i| &table[i]))
}

/// The implementation of a function (upper-case name) and whether it is
/// volatile.
pub(crate) fn lookup(name: &str) -> Option<(FnImpl, bool)> {
    entry(name).map(|e| (e.1, e.4))
}

/// An error message when a function is given the wrong number of arguments.
pub(crate) fn check_arity(name: &str, n: usize) -> Option<String> {
    let e = entry(name)?;
    let (lo, hi) = (e.2 as usize, e.3 as usize);
    if n < lo || n > hi {
        let want = if lo == hi {
            format!("{lo}")
        } else if e.3 == MANY {
            format!("at least {lo}")
        } else {
            format!("{lo} to {hi}")
        };
        return Some(format!("{name} takes {want} argument{}, not {n}.", if want.ends_with(" 1") || want == "1" { "" } else { "s" }));
    }
    None
}

// ---------------------------------------------------------------------------
// Small helpers

pub(crate) fn arg(args: &[Expr], i: usize) -> Option<&Expr> {
    args.get(i).filter(|e| !matches!(e, Expr::Missing))
}

pub(crate) fn num1(cx: &mut Ctx, args: &[Expr], f: impl Fn(f64) -> Result<f64, CellError>) -> V {
    cx.num(&args[0]).and_then(f).into()
}

pub(crate) fn nums(cx: &mut Ctx, args: &[Expr]) -> Result<Vec<f64>, CellError> {
    let mut v = Vec::new();
    cx.numbers(args, &mut |n| v.push(n))?;
    Ok(v)
}

pub(crate) fn text1(cx: &mut Ctx, args: &[Expr], f: impl Fn(String) -> Value) -> V {
    match cx.text(&args[0]) {
        Ok(t) => f(t).into(),
        Err(e) => V::err(e),
    }
}

pub(crate) fn is(cx: &mut Ctx, args: &[Expr], f: impl Fn(&Value) -> bool) -> V {
    let v = cx.value(&args[0]);
    V::Val(Value::Bool(f(&v)))
}

/// A reference argument without the clipping `grid` applies, for functions
/// that address positions (INDEX, OFFSET, ROWS).
pub(crate) fn raw_grid(cx: &mut Ctx, e: &Expr) -> Result<Grid, CellError> {
    match cx.eval(e) {
        V::Ref(s, r) => Ok(Grid::Ref(s, r)),
        V::Arr(a) => Ok(Grid::Arr(a)),
        V::Val(Value::Error(e)) => Err(e),
        V::Val(v) => Ok(Grid::Arr(Rc::new(Array { rows: 1, cols: 1, data: vec![v] }))),
    }
}

pub(crate) fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

// ---------------------------------------------------------------------------
// Aggregates

fn sum(cx: &mut Ctx, a: &[Expr]) -> V {
    let mut s = 0.0;
    cx.numbers(a, &mut |n| s += n).map(|_| s).into()
}

fn average(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).and_then(|v| if v.is_empty() { Err(CellError::Div0) } else { Ok(v.iter().sum::<f64>() / v.len() as f64) }).into()
}

fn min(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).map(|v| v.into_iter().reduce(f64::min).unwrap_or(0.0)).into()
}

fn max(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).map(|v| v.into_iter().reduce(f64::max).unwrap_or(0.0)).into()
}

fn product(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).map(|v| if v.is_empty() { 0.0 } else { v.iter().product() }).into()
}

fn count(cx: &mut Ctx, a: &[Expr]) -> V {
    let mut n = 0.0;
    let r = cx.each_value(a, &mut |v, direct| {
        let counts = match v {
            Value::Number(_) => true,
            Value::Bool(_) | Value::Text(_) if direct => to_num(v).is_ok(),
            _ => false,
        };
        if counts {
            n += 1.0;
        }
        Ok(())
    });
    r.map(|_| n).into()
}

fn counta(cx: &mut Ctx, a: &[Expr]) -> V {
    let mut n = 0.0;
    let r = cx.each_value(a, &mut |v, _| {
        if !v.is_empty() {
            n += 1.0;
        }
        Ok(())
    });
    r.map(|_| n).into()
}

fn countblank(cx: &mut Ctx, a: &[Expr]) -> V {
    let blank = |v: &Value| matches!(v, Value::Empty) || matches!(v, Value::Text(t) if t.is_empty());
    match cx.eval(&a[0]) {
        V::Ref(s, r) => {
            let filled = cx.sheets[s].cells_in_columns(r).filter(|(_, c)| !blank(&c.value)).count();
            V::num((r.area() - filled as u64) as f64)
        }
        V::Arr(arr) => V::num(arr.data.iter().filter(|v| blank(v)).count() as f64),
        V::Val(Value::Error(e)) => V::err(e),
        V::Val(_) => V::err(CellError::Value),
    }
}

fn sumproduct(cx: &mut Ctx, a: &[Expr]) -> V {
    let mut arrays = Vec::new();
    for e in a {
        let v = cx.eval(e);
        if let V::Val(Value::Error(err)) = v {
            return V::err(err);
        }
        arrays.push(cx.materialize(v));
    }
    let (rows, cols) = (arrays[0].rows, arrays[0].cols);
    if arrays.iter().any(|x| x.rows != rows || x.cols != cols) {
        return V::err(CellError::Value);
    }
    let mut total = 0.0;
    for i in 0..rows * cols {
        let mut p = 1.0;
        for arr in &arrays {
            match &arr.data[i] {
                Value::Number(n) => p *= n,
                Value::Error(e) => return V::err(*e),
                _ => p = 0.0,
            }
        }
        total += p;
    }
    V::num(total)
}

fn median(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a)
        .and_then(|mut v| {
            if v.is_empty() {
                return Err(CellError::Num);
            }
            v.sort_by(f64::total_cmp);
            let m = v.len() / 2;
            Ok(if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2.0 })
        })
        .into()
}

fn kth(cx: &mut Ctx, a: &[Expr], largest: bool) -> V {
    let k = match cx.num(&a[1]) {
        Ok(k) => k.ceil(),
        Err(e) => return V::err(e),
    };
    nums(cx, &a[..1])
        .and_then(|mut v| {
            if k < 1.0 || k as usize > v.len() {
                return Err(CellError::Num);
            }
            v.sort_by(f64::total_cmp);
            if largest {
                v.reverse();
            }
            Ok(v[k as usize - 1])
        })
        .into()
}

fn large(cx: &mut Ctx, a: &[Expr]) -> V {
    kth(cx, a, true)
}

fn small(cx: &mut Ctx, a: &[Expr]) -> V {
    kth(cx, a, false)
}

fn rank(cx: &mut Ctx, a: &[Expr]) -> V {
    let x = match cx.num(&a[0]) {
        Ok(x) => x,
        Err(e) => return V::err(e),
    };
    let asc = match cx.num_or(a, 2, 0.0) {
        Ok(o) => o != 0.0,
        Err(e) => return V::err(e),
    };
    nums(cx, &a[1..2])
        .and_then(|v| {
            if !v.iter().any(|&y| round15(y) == round15(x)) {
                return Err(CellError::NA);
            }
            let better = v.iter().filter(|&&y| if asc { y < x } else { y > x }).count();
            Ok(better as f64 + 1.0)
        })
        .into()
}

fn variance(v: &[f64], sample: bool) -> Result<f64, CellError> {
    let n = v.len() as f64;
    if v.is_empty() || (sample && v.len() < 2) {
        return Err(CellError::Div0);
    }
    let mean = v.iter().sum::<f64>() / n;
    let ss: f64 = v.iter().map(|x| (x - mean) * (x - mean)).sum();
    Ok(ss / if sample { n - 1.0 } else { n })
}

fn var(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).and_then(|v| variance(&v, true)).into()
}

fn varp(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).and_then(|v| variance(&v, false)).into()
}

fn stdev(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).and_then(|v| variance(&v, true)).map(f64::sqrt).into()
}

fn stdevp(cx: &mut Ctx, a: &[Expr]) -> V {
    nums(cx, a).and_then(|v| variance(&v, false)).map(f64::sqrt).into()
}

// ---------------------------------------------------------------------------
// Conditional aggregates

/// A criteria range and its criterion.
struct Crit {
    grid: Grid,
    crit: Criteria,
}

fn crit_pairs(cx: &mut Ctx, a: &[Expr]) -> Result<Vec<Crit>, CellError> {
    if !a.len().is_multiple_of(2) {
        return Err(CellError::Value);
    }
    let mut out = Vec::new();
    for pair in a.chunks(2) {
        let grid = raw_grid(cx, &pair[0])?;
        let cv = cx.value(&pair[1]);
        out.push(Crit { grid, crit: Criteria::new(&cv) });
    }
    let (rows, cols) = (out[0].grid.rows(), out[0].grid.cols());
    if out.iter().any(|c| c.grid.rows() != rows || c.grid.cols() != cols) {
        return Err(CellError::Value);
    }
    Ok(out)
}

/// Positions (row, column within the ranges) where every criterion holds,
/// plus how many more positions past the sheet's used area also hold (all
/// blank there), which only counting needs.
fn matching(cx: &Ctx, crits: &[Crit]) -> (Vec<(usize, usize)>, u64) {
    let all = |r: usize, c: usize| crits.iter().all(|k| k.crit.matches(&k.grid.get(cx.sheets, r, c)));
    // Visit only existing cells when some criterion rejects blanks.
    if let Some(k) = crits.iter().find(|k| !k.crit.matches_blank())
        && let Grid::Ref(s, range) = &k.grid
    {
        let mut pos: Vec<(usize, usize)> = cx.sheets[*s]
            .cells_in_columns(*range)
            .map(|(c, _)| ((c.row - range.start.row) as usize, (c.col - range.start.col) as usize))
            .filter(|&(r, c)| all(r, c))
            .collect();
        pos.sort_unstable();
        return (pos, 0);
    }
    let first = &crits[0].grid;
    let (rows, cols, extra) = match first {
        Grid::Ref(s, range) => {
            let clipped = cx.clip(*s, *range);
            let clipped = if range.area() > 1_000_000 { clipped } else { *range };
            (clipped.rows() as usize, clipped.cols() as usize, range.area() - clipped.area())
        }
        Grid::Arr(a) => (a.rows, a.cols, 0),
    };
    let mut pos = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            if all(r, c) {
                pos.push((r, c));
            }
        }
    }
    (pos, extra)
}

/// The range a SUMIF-style result is read from: the given one resized to
/// the criteria range, or the criteria range itself.
fn result_grid(cx: &mut Ctx, e: Option<&Expr>, like: &Grid) -> Result<Grid, CellError> {
    let Some(e) = e else {
        return Ok(like.clone());
    };
    Ok(match raw_grid(cx, e)? {
        Grid::Ref(s, r) => {
            let end = CellRef::new(
                (r.start.row + like.rows() as u32 - 1).min(MAX_ROWS - 1),
                (r.start.col + like.cols() as u32 - 1).min(MAX_COLS - 1),
            );
            Grid::Ref(s, Range::new(r.start, end))
        }
        g => g,
    })
}

/// The numbers in `target` at the matching positions.
fn matched_numbers(cx: &Ctx, target: &Grid, pos: &[(usize, usize)]) -> Result<Vec<f64>, CellError> {
    let mut out = Vec::new();
    for &(r, c) in pos {
        match target.get(cx.sheets, r, c) {
            Value::Number(n) => out.push(n),
            Value::Error(e) => return Err(e),
            _ => {}
        }
    }
    Ok(out)
}

fn if_numbers(cx: &mut Ctx, a: &[Expr], multi: bool) -> Result<Vec<f64>, CellError> {
    if multi {
        let crits = crit_pairs(cx, &a[1..])?;
        let target = result_grid(cx, Some(&a[0]), &crits[0].grid)?;
        let (pos, _) = matching(cx, &crits);
        matched_numbers(cx, &target, &pos)
    } else {
        let crits = crit_pairs(cx, &a[..2])?;
        let target = result_grid(cx, arg(a, 2), &crits[0].grid)?;
        let (pos, _) = matching(cx, &crits);
        matched_numbers(cx, &target, &pos)
    }
}

fn sumif(cx: &mut Ctx, a: &[Expr]) -> V {
    if_numbers(cx, a, false).map(|v| v.iter().sum::<f64>()).into()
}

fn sumifs(cx: &mut Ctx, a: &[Expr]) -> V {
    if_numbers(cx, a, true).map(|v| v.iter().sum::<f64>()).into()
}

fn mean_or_div0(v: Vec<f64>) -> Result<f64, CellError> {
    if v.is_empty() { Err(CellError::Div0) } else { Ok(v.iter().sum::<f64>() / v.len() as f64) }
}

fn averageif(cx: &mut Ctx, a: &[Expr]) -> V {
    if_numbers(cx, a, false).and_then(mean_or_div0).into()
}

fn averageifs(cx: &mut Ctx, a: &[Expr]) -> V {
    if_numbers(cx, a, true).and_then(mean_or_div0).into()
}

fn maxifs(cx: &mut Ctx, a: &[Expr]) -> V {
    if_numbers(cx, a, true).map(|v| v.into_iter().reduce(f64::max).unwrap_or(0.0)).into()
}

fn minifs(cx: &mut Ctx, a: &[Expr]) -> V {
    if_numbers(cx, a, true).map(|v| v.into_iter().reduce(f64::min).unwrap_or(0.0)).into()
}

fn countifs_impl(cx: &mut Ctx, a: &[Expr]) -> V {
    match crit_pairs(cx, a) {
        Ok(crits) => {
            let (pos, extra) = matching(cx, &crits);
            V::num(pos.len() as f64 + extra as f64)
        }
        Err(e) => V::err(e),
    }
}

fn countif(cx: &mut Ctx, a: &[Expr]) -> V {
    countifs_impl(cx, a)
}

fn countifs(cx: &mut Ctx, a: &[Expr]) -> V {
    countifs_impl(cx, a)
}

// ---------------------------------------------------------------------------
// Maths

fn abs(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| Ok(x.abs()))
}

fn sign(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| Ok(if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }))
}

fn sqrt(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| if x < 0.0 { Err(CellError::Num) } else { Ok(x.sqrt()) })
}

fn exp(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| Ok(x.exp()))
}

fn ln(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| if x <= 0.0 { Err(CellError::Num) } else { Ok(x.ln()) })
}

fn log10(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| if x <= 0.0 { Err(CellError::Num) } else { Ok(x.log10()) })
}

fn log(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = log_inner(cx, a);
    r.into()
}

fn log_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let x = cx.num(&a[0])?;
    let base = cx.num_or(a, 1, 10.0)?;
    if x <= 0.0 || base <= 0.0 {
        return Err(CellError::Num);
    }
    if base == 1.0 {
        return Err(CellError::Div0);
    }
    // Rounded to 15 digits so LOG(1000) is 3, not 2.9999999999999996.
    Ok(crate::value::round15(if base == 10.0 { x.log10() } else { x.ln() / base.ln() }))
}

fn pi(_: &mut Ctx, _: &[Expr]) -> V {
    V::num(std::f64::consts::PI)
}

fn power_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    match (cx.num(&a[0]), cx.num(&a[1])) {
        (Ok(x), Ok(y)) => V::Val(power(x, y)),
        (Err(e), _) | (_, Err(e)) => V::err(e),
    }
}

fn two(cx: &mut Ctx, a: &[Expr], f: impl Fn(f64, f64) -> Result<f64, CellError>) -> V {
    match (cx.num(&a[0]), cx.num(&a[1])) {
        (Ok(x), Ok(y)) => f(x, y).into(),
        (Err(e), _) | (_, Err(e)) => V::err(e),
    }
}

fn round(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |x, d| Ok(round_half_away(x, d.trunc() as i32)))
}

fn roundup(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |x, d| {
        let f = 10f64.powi(d.trunc() as i32);
        Ok(round15(x.signum() * (round15(x.abs() * f)).ceil() / f))
    })
}

fn rounddown(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |x, d| {
        let f = 10f64.powi(d.trunc() as i32);
        Ok(round15(x.signum() * (round15(x.abs() * f)).floor() / f))
    })
}

fn trunc(cx: &mut Ctx, a: &[Expr]) -> V {
    let d = match cx.num_or(a, 1, 0.0) {
        Ok(d) => d,
        Err(e) => return V::err(e),
    };
    num1(cx, a, |x| {
        let f = 10f64.powi(d.trunc() as i32);
        Ok(round15((round15(x * f)).trunc() / f))
    })
}

fn int(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| Ok(x.floor()))
}

fn mod_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |n, d| {
        if d == 0.0 {
            return Err(CellError::Div0);
        }
        // The result takes the sign of the divisor.
        let r = n - d * (n / d).floor();
        Ok(if round15(r) == round15(d) { 0.0 } else { round15(r) })
    })
}

fn quotient(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |n, d| if d == 0.0 { Err(CellError::Div0) } else { Ok((n / d).trunc()) })
}

fn mround(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |n, m| {
        if m == 0.0 {
            return Ok(0.0);
        }
        if n * m < 0.0 {
            return Err(CellError::Num);
        }
        Ok(round15(round_half_away(n / m, 0) * m))
    })
}

fn ceiling(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |x, s| {
        if s == 0.0 {
            return Ok(0.0);
        }
        if x > 0.0 && s < 0.0 {
            return Err(CellError::Num);
        }
        Ok(round15(round15(x / s).ceil() * s))
    })
}

fn floor(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |x, s| {
        if s == 0.0 {
            return if x == 0.0 { Ok(0.0) } else { Err(CellError::Div0) };
        }
        if x > 0.0 && s < 0.0 {
            return Err(CellError::Num);
        }
        Ok(round15(round15(x / s).floor() * s))
    })
}

fn even(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| Ok(x.signum() * (x.abs() / 2.0).ceil() * 2.0))
}

fn odd(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| {
        let m = x.abs().ceil();
        let m = if m % 2.0 == 0.0 { m + 1.0 } else { m };
        Ok(if x < 0.0 { -m } else { m })
    })
}

fn fact(cx: &mut Ctx, a: &[Expr]) -> V {
    num1(cx, a, |x| {
        if x < 0.0 {
            return Err(CellError::Num);
        }
        Ok((1..=x.trunc() as u64).map(|i| i as f64).product())
    })
}

fn rand(cx: &mut Ctx, _: &[Expr]) -> V {
    V::num(cx.random())
}

fn randbetween(cx: &mut Ctx, a: &[Expr]) -> V {
    match (cx.num(&a[0]), cx.num(&a[1])) {
        (Ok(lo), Ok(hi)) => {
            let (lo, hi) = (lo.ceil(), hi.floor());
            if lo > hi {
                return V::err(CellError::Num);
            }
            let r = cx.random();
            V::num(lo + (r * (hi - lo + 1.0)).floor())
        }
        (Err(e), _) | (_, Err(e)) => V::err(e),
    }
}

// ---------------------------------------------------------------------------
// Logic

fn if_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    match cx.boolean(&a[0]) {
        Ok(true) => cx.eval(&a[1]),
        Ok(false) => match a.get(2) {
            Some(e) => cx.eval(e),
            None => V::Val(Value::Bool(false)),
        },
        Err(e) => V::err(e),
    }
    .missing_as_zero()
}

trait MissingZero {
    fn missing_as_zero(self) -> V;
}

impl MissingZero for V {
    /// A left-out branch, as in IF(A1,,1), gives 0.
    fn missing_as_zero(self) -> V {
        match self {
            V::Val(Value::Empty) => V::num(0.0),
            v => v,
        }
    }
}

fn ifs(cx: &mut Ctx, a: &[Expr]) -> V {
    if !a.len().is_multiple_of(2) {
        return V::err(CellError::Value);
    }
    for pair in a.chunks(2) {
        match cx.boolean(&pair[0]) {
            Ok(true) => return cx.eval(&pair[1]).missing_as_zero(),
            Ok(false) => {}
            Err(e) => return V::err(e),
        }
    }
    V::err(CellError::NA)
}

fn iferror(cx: &mut Ctx, a: &[Expr]) -> V {
    let v = cx.eval(&a[0]);
    let s = cx.scalar(v.clone());
    if matches!(s, Value::Error(_)) { cx.eval(&a[1]).missing_as_zero() } else { v }
}

fn ifna(cx: &mut Ctx, a: &[Expr]) -> V {
    let v = cx.eval(&a[0]);
    let s = cx.scalar(v.clone());
    if s == Value::Error(CellError::NA) { cx.eval(&a[1]).missing_as_zero() } else { v }
}

/// The TRUE/FALSE values AND, OR and XOR look at: from ranges only real
/// TRUE/FALSE and numbers, typed directly also "TRUE"/"FALSE" text.
fn logicals(cx: &mut Ctx, a: &[Expr]) -> Result<Vec<bool>, CellError> {
    let mut out = Vec::new();
    cx.each_value(a, &mut |v, direct| {
        match v {
            Value::Bool(b) => out.push(*b),
            Value::Number(n) => out.push(*n != 0.0),
            Value::Error(e) => return Err(*e),
            Value::Text(_) if direct => out.push(to_bool(v)?),
            _ => {}
        }
        Ok(())
    })?;
    if out.is_empty() { Err(CellError::Value) } else { Ok(out) }
}

fn and(cx: &mut Ctx, a: &[Expr]) -> V {
    logicals(cx, a).map(|v| Value::Bool(v.iter().all(|&b| b))).into()
}

fn or(cx: &mut Ctx, a: &[Expr]) -> V {
    logicals(cx, a).map(|v| Value::Bool(v.iter().any(|&b| b))).into()
}

fn xor(cx: &mut Ctx, a: &[Expr]) -> V {
    logicals(cx, a).map(|v| Value::Bool(v.iter().filter(|&&b| b).count() % 2 == 1)).into()
}

fn not(cx: &mut Ctx, a: &[Expr]) -> V {
    cx.boolean(&a[0]).map(|b| Value::Bool(!b)).into()
}

fn true_fn(_: &mut Ctx, _: &[Expr]) -> V {
    V::Val(Value::Bool(true))
}

fn false_fn(_: &mut Ctx, _: &[Expr]) -> V {
    V::Val(Value::Bool(false))
}

// ---------------------------------------------------------------------------
// Information

fn isblank(cx: &mut Ctx, a: &[Expr]) -> V {
    let v = cx.eval(&a[0]);
    let blank = matches!(v, V::Ref(..)) && cx.scalar(v) == Value::Empty;
    V::Val(Value::Bool(blank))
}

fn isnumber(cx: &mut Ctx, a: &[Expr]) -> V {
    is(cx, a, |v| matches!(v, Value::Number(_)))
}

fn istext(cx: &mut Ctx, a: &[Expr]) -> V {
    is(cx, a, |v| matches!(v, Value::Text(_)))
}

fn isnontext(cx: &mut Ctx, a: &[Expr]) -> V {
    is(cx, a, |v| !matches!(v, Value::Text(_)))
}

fn islogical(cx: &mut Ctx, a: &[Expr]) -> V {
    is(cx, a, |v| matches!(v, Value::Bool(_)))
}

fn iserror(cx: &mut Ctx, a: &[Expr]) -> V {
    is(cx, a, |v| matches!(v, Value::Error(_)))
}

fn iserr(cx: &mut Ctx, a: &[Expr]) -> V {
    is(cx, a, |v| matches!(v, Value::Error(e) if *e != CellError::NA))
}

fn isna(cx: &mut Ctx, a: &[Expr]) -> V {
    is(cx, a, |v| *v == Value::Error(CellError::NA))
}

fn parity(cx: &mut Ctx, a: &[Expr], want_even: bool) -> V {
    cx.num(&a[0]).map(|x| Value::Bool(((x.trunc() as i64) % 2 == 0) == want_even)).into()
}

fn iseven(cx: &mut Ctx, a: &[Expr]) -> V {
    parity(cx, a, true)
}

fn isodd(cx: &mut Ctx, a: &[Expr]) -> V {
    parity(cx, a, false)
}

fn na(_: &mut Ctx, _: &[Expr]) -> V {
    V::err(CellError::NA)
}

fn n_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    match cx.value(&a[0]) {
        Value::Number(n) => V::num(n),
        Value::Bool(b) => V::num(b as u8 as f64),
        Value::Error(e) => V::err(e),
        _ => V::num(0.0),
    }
}

fn t_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    match cx.value(&a[0]) {
        Value::Text(t) => V::Val(Value::Text(t)),
        Value::Error(e) => V::err(e),
        _ => V::Val(Value::Text(String::new())),
    }
}

// ---------------------------------------------------------------------------
// Lookup and reference

/// A single row or column out of a grid: the lookup vector of MATCH, the
/// first column of VLOOKUP's table, and so on.
struct Line<'g> {
    grid: &'g Grid,
    vertical: bool,
    fixed: usize,
}

impl Line<'_> {
    fn len(&self) -> usize {
        if self.vertical { self.grid.rows() } else { self.grid.cols() }
    }

    fn get(&self, cx: &Ctx, i: usize) -> Value {
        if self.vertical { self.grid.get(cx.sheets, i, self.fixed) } else { self.grid.get(cx.sheets, self.fixed, i) }
    }

    /// The vector as a line over a whole grid that is one row or column.
    fn of(grid: &Grid) -> Option<Line<'_>> {
        if grid.cols() == 1 {
            Some(Line { grid, vertical: true, fixed: 0 })
        } else if grid.rows() == 1 {
            Some(Line { grid, vertical: false, fixed: 0 })
        } else {
            None
        }
    }

    /// First (or last) exact match. A column of a sheet is walked through its
    /// stored cells only.
    fn find_exact(&self, cx: &Ctx, key: &Value, wildcards: bool, reverse: bool) -> Option<usize> {
        if let Grid::Ref(s, r) = self.grid
            && !key.is_empty()
        {
            let line = if self.vertical {
                Range::new(CellRef::new(r.start.row, r.start.col + self.fixed as u32), CellRef::new(r.end.row, r.start.col + self.fixed as u32))
            } else {
                Range::new(CellRef::new(r.start.row + self.fixed as u32, r.start.col), CellRef::new(r.start.row + self.fixed as u32, r.end.col))
            };
            let hits = cx.sheets[*s].cells_in(line).filter(|(_, c)| lookup_eq(key, &c.value, wildcards));
            let idx = |c: CellRef| if self.vertical { (c.row - r.start.row) as usize } else { (c.col - r.start.col) as usize };
            return if reverse { hits.last().map(|(c, _)| idx(c)) } else { hits.map(|(c, _)| idx(c)).next() };
        }
        let n = self.len();
        let mut order: Box<dyn Iterator<Item = usize>> = if reverse { Box::new((0..n).rev()) } else { Box::new(0..n) };
        order.find(|&i| lookup_eq(key, &self.get(cx, i), wildcards))
    }

    /// Binary search for the last position whose value is <= key (or >= key
    /// for a descending vector), only comparing values of the key's type.
    fn find_sorted(&self, cx: &Ctx, key: &Value, descending: bool) -> Option<usize> {
        let same_kind = |v: &Value| std::mem::discriminant(v) == std::mem::discriminant(key);
        let (mut lo, mut hi) = (0usize, self.len());
        let mut best = None;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            // Step over blanks and other types to the nearest comparable value.
            let mut m = mid;
            let mut v = self.get(cx, m);
            while !same_kind(&v) && m > lo {
                m -= 1;
                v = self.get(cx, m);
            }
            if !same_kind(&v) {
                lo = mid + 1;
                continue;
            }
            let ord = compare(&v, key);
            let ok = if descending { ord != std::cmp::Ordering::Less } else { ord != std::cmp::Ordering::Greater };
            if ok {
                best = Some(m);
                lo = mid + 1;
            } else {
                hi = m;
            }
        }
        best
    }
}

fn lookup_key(cx: &mut Ctx, e: &Expr) -> Result<Value, CellError> {
    match cx.value(e) {
        Value::Error(err) => Err(err),
        v => Ok(v),
    }
}

fn vhlookup(cx: &mut Ctx, a: &[Expr], vertical: bool) -> V {
    let r = vhlookup_inner(cx, a, vertical);
    r.into()
}

fn vhlookup_inner(cx: &mut Ctx, a: &[Expr], vertical: bool) -> Result<Value, CellError> {
    let key = lookup_key(cx, &a[0])?;
    let grid = cx.grid(&a[1])?;
    let idx = cx.num(&a[2])?.trunc();
    let approx = match arg(a, 3) {
        Some(e) => cx.boolean(e)?,
        None => true,
    };
    let width = if vertical { grid.cols() } else { grid.rows() };
    if idx < 1.0 {
        return Err(CellError::Value);
    }
    if idx as usize > width {
        return Err(CellError::Ref);
    }
    let line = Line { grid: &grid, vertical, fixed: 0 };
    let pos = if approx { line.find_sorted(cx, &key, false) } else { line.find_exact(cx, &key, true, false) };
    let pos = pos.ok_or(CellError::NA)?;
    let k = idx as usize - 1;
    Ok(if vertical { grid.get(cx.sheets, pos, k) } else { grid.get(cx.sheets, k, pos) })
}

fn vlookup(cx: &mut Ctx, a: &[Expr]) -> V {
    vhlookup(cx, a, true)
}

fn hlookup(cx: &mut Ctx, a: &[Expr]) -> V {
    vhlookup(cx, a, false)
}

fn match_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = match_fn_inner(cx, a);
    r.into()
}

fn match_fn_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let key = lookup_key(cx, &a[0])?;
    let grid = cx.grid(&a[1])?;
    let kind = cx.num_or(a, 2, 1.0)?;
    let line = Line::of(&grid).ok_or(CellError::NA)?;
    let pos = if kind == 0.0 {
        line.find_exact(cx, &key, true, false)
    } else {
        line.find_sorted(cx, &key, kind < 0.0)
    };
    pos.map(|p| p as f64 + 1.0).ok_or(CellError::NA)
}

/// XMATCH's search: exact (0), exact or next smaller (-1), exact or next
/// larger (1), wildcard (2); from the first (1) or the last (-1) item.
fn xfind(cx: &Ctx, line: &Line, key: &Value, mode: i64, search: i64) -> Result<Option<usize>, CellError> {
    if !matches!(mode, -1..=2) || !matches!(search, -2..=2) || search == 0 {
        return Err(CellError::Value);
    }
    let reverse = search == -1 || search == -2;
    if let Some(p) = line.find_exact(cx, key, mode == 2, reverse) {
        return Ok(Some(p));
    }
    if mode == 0 || mode == 2 {
        return Ok(None);
    }
    let mut best: Option<(usize, Value)> = None;
    for i in 0..line.len() {
        let v = line.get(cx, i);
        if std::mem::discriminant(&v) != std::mem::discriminant(key) {
            continue;
        }
        let ord = compare(&v, key);
        let side_ok = if mode < 0 { ord == std::cmp::Ordering::Less } else { ord == std::cmp::Ordering::Greater };
        if !side_ok {
            continue;
        }
        let better = match &best {
            None => true,
            Some((_, b)) => {
                let o = compare(&v, b);
                if mode < 0 { o == std::cmp::Ordering::Greater } else { o == std::cmp::Ordering::Less }
            }
        };
        if better {
            best = Some((i, v));
        }
    }
    Ok(best.map(|(i, _)| i))
}

fn xmatch(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = xmatch_inner(cx, a);
    r.into()
}

fn xmatch_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let key = lookup_key(cx, &a[0])?;
    let grid = cx.grid(&a[1])?;
    let mode = cx.num_or(a, 2, 0.0)? as i64;
    let search = cx.num_or(a, 3, 1.0)? as i64;
    let line = Line::of(&grid).ok_or(CellError::Value)?;
    xfind(cx, &line, &key, mode, search)?.map(|p| p as f64 + 1.0).ok_or(CellError::NA)
}

fn xlookup(cx: &mut Ctx, a: &[Expr]) -> V {
    let found = xlookup_inner(cx, a);
    match found {
        Err(e) => V::err(e),
        Ok((None, _, _)) => match arg(a, 3) {
            Some(e) => cx.eval(e),
            None => V::err(CellError::NA),
        },
        Ok((Some(p), ret, vertical)) => {
            if vertical {
                if p >= ret.rows() {
                    return V::err(CellError::Value);
                }
                ret.sub(p, 0, 1, ret.cols())
            } else {
                if p >= ret.cols() {
                    return V::err(CellError::Value);
                }
                ret.sub(0, p, ret.rows(), 1)
            }
        }
    }
}

fn xlookup_inner(cx: &mut Ctx, a: &[Expr]) -> Result<(Option<usize>, Grid, bool), CellError> {
    let key = lookup_key(cx, &a[0])?;
    let look = cx.grid(&a[1])?;
    let ret = raw_grid(cx, &a[2])?;
    let mode = cx.num_or(a, 4, 0.0)? as i64;
    let search = cx.num_or(a, 5, 1.0)? as i64;
    let line = Line::of(&look).ok_or(CellError::Value)?;
    let pos = xfind(cx, &line, &key, mode, search)?;
    Ok((pos, ret, line.vertical))
}

fn index(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = index_inner(cx, a);
    r.unwrap_or_else(V::err)
}

fn index_inner(cx: &mut Ctx, a: &[Expr]) -> Result<V, CellError> {
    let grid = raw_grid(cx, &a[0])?;
    let r = cx.num_or(a, 1, 0.0)?.trunc();
    let c = cx.num_or(a, 2, 0.0)?.trunc();
    if r < 0.0 || c < 0.0 {
        return Err(CellError::Value);
    }
    let (rows, cols) = (grid.rows(), grid.cols());
    // INDEX(row_vector, n) picks the n-th column.
    let (r, c) = if rows == 1 && a.len() == 2 { (0.0, r) } else { (r, c) };
    if r as usize > rows || c as usize > cols {
        return Err(CellError::Ref);
    }
    let (r0, nr) = if r == 0.0 { (0, rows) } else { (r as usize - 1, 1) };
    let (c0, nc) = if c == 0.0 { (0, cols) } else { (c as usize - 1, 1) };
    Ok(grid.sub(r0, c0, nr, nc))
}

fn choose(cx: &mut Ctx, a: &[Expr]) -> V {
    match cx.num(&a[0]) {
        Ok(i) => {
            let i = i.trunc() as usize;
            if i < 1 || i >= a.len() { V::err(CellError::Value) } else { cx.eval(&a[i]).missing_as_zero() }
        }
        Err(e) => V::err(e),
    }
}

fn row_col(cx: &mut Ctx, a: &[Expr], row: bool) -> V {
    let Some(e) = arg(a, 0) else {
        return V::num(if row { cx.cell.row } else { cx.cell.col } as f64 + 1.0);
    };
    match cx.eval(e) {
        V::Ref(_, r) => V::num(if row { r.start.row } else { r.start.col } as f64 + 1.0),
        V::Val(Value::Error(e)) => V::err(e),
        _ => V::err(CellError::Value),
    }
}

fn row(cx: &mut Ctx, a: &[Expr]) -> V {
    row_col(cx, a, true)
}

fn column(cx: &mut Ctx, a: &[Expr]) -> V {
    row_col(cx, a, false)
}

fn rows(cx: &mut Ctx, a: &[Expr]) -> V {
    raw_grid(cx, &a[0]).map(|g| g.rows() as f64).into()
}

fn columns(cx: &mut Ctx, a: &[Expr]) -> V {
    raw_grid(cx, &a[0]).map(|g| g.cols() as f64).into()
}

fn offset(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = offset_inner(cx, a);
    r.unwrap_or_else(V::err)
}

fn offset_inner(cx: &mut Ctx, a: &[Expr]) -> Result<V, CellError> {
    let V::Ref(s, base) = cx.eval(&a[0]) else {
        return Err(CellError::Value);
    };
    let dr = cx.num(&a[1])?.trunc() as i64;
    let dc = cx.num(&a[2])?.trunc() as i64;
    let h = cx.num_or(a, 3, base.rows() as f64)?.trunc() as i64;
    let w = cx.num_or(a, 4, base.cols() as f64)?.trunc() as i64;
    if h < 1 || w < 1 {
        return Err(CellError::Ref);
    }
    let start = base.start.offset(dr, dc).ok_or(CellError::Ref)?;
    let end = start.offset(h - 1, w - 1).ok_or(CellError::Ref)?;
    Ok(V::Ref(s, Range::new(start, end)))
}

fn indirect(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = indirect_inner(cx, a);
    r.unwrap_or_else(V::err)
}

fn indirect_inner(cx: &mut Ctx, a: &[Expr]) -> Result<V, CellError> {
    let t = cx.text(&a[0])?;
    let (sheet, area) = match t.rfind('!') {
        Some(i) => {
            let name = t[..i].trim();
            let name = name.strip_prefix('\'').and_then(|n| n.strip_suffix('\'')).map(|n| n.replace("''", "'")).unwrap_or(name.to_string());
            let s = cx.sheets.iter().position(|sh| sh.name.eq_ignore_ascii_case(&name)).ok_or(CellError::Ref)?;
            (s, &t[i + 1..])
        }
        None => (cx.sheet, t.as_str()),
    };
    let range = Range::parse(area).ok_or(CellError::Ref)?;
    Ok(V::Ref(sheet, range))
}

// ---------------------------------------------------------------------------
// Text

fn len(cx: &mut Ctx, a: &[Expr]) -> V {
    text1(cx, a, |t| Value::Number(t.chars().count() as f64))
}

fn upper(cx: &mut Ctx, a: &[Expr]) -> V {
    text1(cx, a, |t| Value::Text(t.to_uppercase()))
}

fn lower(cx: &mut Ctx, a: &[Expr]) -> V {
    text1(cx, a, |t| Value::Text(t.to_lowercase()))
}

fn proper(cx: &mut Ctx, a: &[Expr]) -> V {
    text1(cx, a, |t| {
        let mut out = String::with_capacity(t.len());
        let mut prev_letter = false;
        for c in t.chars() {
            if c.is_alphabetic() {
                if prev_letter {
                    out.extend(c.to_lowercase());
                } else {
                    out.extend(c.to_uppercase());
                }
                prev_letter = true;
            } else {
                out.push(c);
                prev_letter = false;
            }
        }
        Value::Text(out)
    })
}

fn trim(cx: &mut Ctx, a: &[Expr]) -> V {
    text1(cx, a, |t| Value::Text(t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")))
}

fn left_right(cx: &mut Ctx, a: &[Expr], left: bool) -> V {
    let r = left_right_inner(cx, a, left);
    r.into()
}

fn left_right_inner(cx: &mut Ctx, a: &[Expr], left: bool) -> Result<Value, CellError> {
    let t = cx.text(&a[0])?;
    let n = cx.num_or(a, 1, 1.0)?;
    if n < 0.0 {
        return Err(CellError::Value);
    }
    let c = chars(&t);
    let n = (n.trunc() as usize).min(c.len());
    Ok(Value::Text(if left { c[..n].iter().collect() } else { c[c.len() - n..].iter().collect() }))
}

fn left(cx: &mut Ctx, a: &[Expr]) -> V {
    left_right(cx, a, true)
}

fn right(cx: &mut Ctx, a: &[Expr]) -> V {
    left_right(cx, a, false)
}

fn mid(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = mid_inner(cx, a);
    r.into()
}

fn mid_inner(cx: &mut Ctx, a: &[Expr]) -> Result<Value, CellError> {
    let t = cx.text(&a[0])?;
    let start = cx.num(&a[1])?.trunc();
    let n = cx.num(&a[2])?.trunc();
    if start < 1.0 || n < 0.0 {
        return Err(CellError::Value);
    }
    Ok(Value::Text(t.chars().skip(start as usize - 1).take(n as usize).collect()))
}

fn concat(cx: &mut Ctx, a: &[Expr]) -> V {
    let mut out = String::new();
    let r = cx.each_value(a, &mut |v, _| {
        out.push_str(&to_text(v)?);
        Ok(())
    });
    r.map(|_| Value::Text(out)).into()
}

fn concatenate(cx: &mut Ctx, a: &[Expr]) -> V {
    let mut out = String::new();
    for e in a {
        match cx.text(e) {
            Ok(t) => out.push_str(&t),
            Err(err) => return V::err(err),
        }
    }
    V::Val(Value::Text(out))
}

fn textjoin(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = textjoin_inner(cx, a);
    r.into()
}

fn textjoin_inner(cx: &mut Ctx, a: &[Expr]) -> Result<Value, CellError> {
    let delim = cx.text(&a[0])?;
    let skip = cx.boolean(&a[1])?;
    let mut parts = Vec::new();
    // Every cell of a range counts, blanks included, unless skipped; so the
    // ranges are walked whole rather than through their stored cells.
    for e in &a[2..] {
        let g = cx.grid(e)?;
        for r in 0..g.rows() {
            for c in 0..g.cols() {
                let t = to_text(&g.get(cx.sheets, r, c))?;
                if !(skip && t.is_empty()) {
                    parts.push(t);
                }
            }
        }
    }
    let out = parts.join(&delim);
    if out.chars().count() > 32_767 {
        return Err(CellError::Value);
    }
    Ok(Value::Text(out))
}

fn substitute(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = substitute_inner(cx, a);
    r.into()
}

fn substitute_inner(cx: &mut Ctx, a: &[Expr]) -> Result<Value, CellError> {
    let t = cx.text(&a[0])?;
    let old = cx.text(&a[1])?;
    let new = cx.text(&a[2])?;
    let inst = match arg(a, 3) {
        Some(e) => Some(cx.num(e)?.trunc()),
        None => None,
    };
    if old.is_empty() {
        return Ok(Value::Text(t));
    }
    match inst {
        None => Ok(Value::Text(t.replace(&old, &new))),
        Some(n) if n < 1.0 => Err(CellError::Value),
        Some(n) => {
            let mut out = t.clone();
            if let Some((pos, _)) = t.match_indices(&old).nth(n as usize - 1) {
                out.replace_range(pos..pos + old.len(), &new);
            }
            Ok(Value::Text(out))
        }
    }
}

fn replace(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = replace_inner(cx, a);
    r.into()
}

fn replace_inner(cx: &mut Ctx, a: &[Expr]) -> Result<Value, CellError> {
    let t = cx.text(&a[0])?;
    let start = cx.num(&a[1])?.trunc();
    let n = cx.num(&a[2])?.trunc();
    let new = cx.text(&a[3])?;
    if start < 1.0 || n < 0.0 {
        return Err(CellError::Value);
    }
    let c = chars(&t);
    let s = (start as usize - 1).min(c.len());
    let e = (s + n as usize).min(c.len());
    Ok(Value::Text(c[..s].iter().collect::<String>() + &new + &c[e..].iter().collect::<String>()))
}

fn rept(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = rept_inner(cx, a);
    r.into()
}

fn rept_inner(cx: &mut Ctx, a: &[Expr]) -> Result<Value, CellError> {
    let t = cx.text(&a[0])?;
    let n = cx.num(&a[1])?.trunc();
    if n < 0.0 || t.chars().count() as f64 * n > 32_767.0 {
        return Err(CellError::Value);
    }
    Ok(Value::Text(t.repeat(n as usize)))
}

fn find_impl(cx: &mut Ctx, a: &[Expr], search: bool) -> V {
    let r = find_impl_inner(cx, a, search);
    r.into()
}

fn find_impl_inner(cx: &mut Ctx, a: &[Expr], search: bool) -> Result<f64, CellError> {
    let needle = cx.text(&a[0])?;
    let hay = cx.text(&a[1])?;
    let start = cx.num_or(a, 2, 1.0)?.trunc();
    let hc = chars(&hay);
    if start < 1.0 || start as usize > hc.len() + 1 {
        return Err(CellError::Value);
    }
    let from = start as usize - 1;
    let pos = if search {
        wild_find(&needle, &hay, from)
    } else {
        let nc = chars(&needle);
        (from..=hc.len()).find(|&i| hc[i..].starts_with(&nc))
    };
    pos.map(|p| p as f64 + 1.0).ok_or(CellError::Value)
}

fn find(cx: &mut Ctx, a: &[Expr]) -> V {
    find_impl(cx, a, false)
}

fn search(cx: &mut Ctx, a: &[Expr]) -> V {
    find_impl(cx, a, true)
}

fn exact(cx: &mut Ctx, a: &[Expr]) -> V {
    match (cx.text(&a[0]), cx.text(&a[1])) {
        (Ok(x), Ok(y)) => V::Val(Value::Bool(x == y)),
        (Err(e), _) | (_, Err(e)) => V::err(e),
    }
}

fn text(cx: &mut Ctx, a: &[Expr]) -> V {
    let v = cx.value(&a[0]);
    let fmt = match cx.text(&a[1]) {
        Ok(f) => f,
        Err(e) => return V::err(e),
    };
    let v = match v {
        Value::Error(e) => return V::err(e),
        Value::Text(t) => input::text_to_number(&t).map(Value::Number).unwrap_or(Value::Text(t)),
        Value::Empty => Value::Number(0.0),
        other => other,
    };
    V::Val(Value::Text(numfmt::format_value(&v, &fmt, cx.date1904).text))
}

fn value_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    match cx.value(&a[0]) {
        Value::Number(n) => V::num(n),
        Value::Empty => V::num(0.0),
        Value::Text(t) => input::text_to_number(&t).ok_or(CellError::Value).into(),
        Value::Error(e) => V::err(e),
        Value::Bool(_) => V::err(CellError::Value),
    }
}

/// CHAR's code page is Windows-1252, the one Excel uses on Windows.
fn char_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    match cx.num(&a[0]) {
        Ok(n) if (1.0..256.0).contains(&n) => V::Val(Value::Text(input::cp1252_char(n as u8).to_string())),
        Ok(_) => V::err(CellError::Value),
        Err(e) => V::err(e),
    }
}

fn code(cx: &mut Ctx, a: &[Expr]) -> V {
    text1(cx, a, |t| match t.chars().next() {
        Some(c) => Value::Number(input::cp1252_code(c) as f64),
        None => Value::Error(CellError::Value),
    })
}

// ---------------------------------------------------------------------------
// Dates and times

fn serial_arg(cx: &mut Ctx, e: &Expr) -> Result<f64, CellError> {
    let n = cx.num(e)?;
    if n < 0.0 {
        return Err(CellError::Num);
    }
    Ok(n)
}

fn ymd_part(cx: &mut Ctx, a: &[Expr], part: usize) -> V {
    let r = serial_arg(cx, &a[0]).and_then(|s| {
        let (y, m, d) = date::ymd_from_serial(s, cx.date1904).ok_or(CellError::Num)?;
        Ok([y as f64, m as f64, d as f64][part])
    });
    r.into()
}

fn year(cx: &mut Ctx, a: &[Expr]) -> V {
    ymd_part(cx, a, 0)
}

fn month(cx: &mut Ctx, a: &[Expr]) -> V {
    ymd_part(cx, a, 1)
}

fn day(cx: &mut Ctx, a: &[Expr]) -> V {
    ymd_part(cx, a, 2)
}

fn hms_part(cx: &mut Ctx, a: &[Expr], part: usize) -> V {
    serial_arg(cx, &a[0])
        .map(|s| {
            let (h, m, sec, _) = date::hms_from_serial(s);
            [h, m, sec][part] as f64
        })
        .into()
}

fn hour(cx: &mut Ctx, a: &[Expr]) -> V {
    hms_part(cx, a, 0)
}

fn minute(cx: &mut Ctx, a: &[Expr]) -> V {
    hms_part(cx, a, 1)
}

fn second(cx: &mut Ctx, a: &[Expr]) -> V {
    hms_part(cx, a, 2)
}

fn date_fn(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = date_fn_inner(cx, a);
    r.into()
}

fn date_fn_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let y = cx.num(&a[0])?.trunc() as i64;
    let m = cx.num(&a[1])?.trunc() as i64;
    let d = cx.num(&a[2])?.trunc() as i64;
    date::serial_from_ymd(y, m, d, cx.date1904).ok_or(CellError::Num)
}

fn time(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = time_inner(cx, a);
    r.into()
}

fn time_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let h = cx.num(&a[0])?.trunc();
    let m = cx.num(&a[1])?.trunc();
    let s = cx.num(&a[2])?.trunc();
    let total = h * 3600.0 + m * 60.0 + s;
    if total < 0.0 {
        return Err(CellError::Num);
    }
    Ok((total % 86_400.0) / 86_400.0)
}

fn today(cx: &mut Ctx, _: &[Expr]) -> V {
    V::num(cx.now.floor())
}

fn now(cx: &mut Ctx, _: &[Expr]) -> V {
    V::num(cx.now)
}

fn datevalue(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = cx.text(&a[0]).and_then(|t| input::text_to_date(&t).map(f64::floor).ok_or(CellError::Value));
    r.into()
}

fn timevalue(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = cx.text(&a[0]).and_then(|t| input::text_to_date(&t).map(|s| s - s.floor()).ok_or(CellError::Value));
    r.into()
}

fn weekday(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = weekday_inner(cx, a);
    r.into()
}

fn weekday_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let s = serial_arg(cx, &a[0])?;
    let kind = cx.num_or(a, 1, 1.0)?.trunc() as i64;
    let sun0 = date::weekday_sun0(s, cx.date1904) as i64;
    let v = match kind {
        1 | 17 => sun0 + 1,
        2 | 11 => (sun0 + 6) % 7 + 1,
        3 => (sun0 + 6) % 7,
        12..=16 => (sun0 + 6 - (kind - 11)).rem_euclid(7) + 1,
        _ => return Err(CellError::Num),
    };
    Ok(v as f64)
}

fn naive(cx: &Ctx, s: f64) -> Result<NaiveDate, CellError> {
    date::naive_from_serial(s, cx.date1904).ok_or(CellError::Num)
}

fn add_months(d: NaiveDate, months: i64) -> Option<NaiveDate> {
    if months >= 0 { d.checked_add_months(Months::new(months as u32)) } else { d.checked_sub_months(Months::new((-months) as u32)) }
}

fn edate(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = edate_inner(cx, a);
    r.into()
}

fn edate_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let s = serial_arg(cx, &a[0])?;
    let m = cx.num(&a[1])?.trunc() as i64;
    let d = add_months(naive(cx, s)?, m).ok_or(CellError::Num)?;
    date::serial_from_naive(d, cx.date1904).ok_or(CellError::Num)
}

fn eomonth(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = eomonth_inner(cx, a);
    r.into()
}

fn eomonth_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let s = serial_arg(cx, &a[0])?;
    let m = cx.num(&a[1])?.trunc() as i64;
    let d = naive(cx, s)?;
    let first = NaiveDate::from_ymd_opt(d.year(), d.month(), 1).ok_or(CellError::Num)?;
    let next = add_months(first, m + 1).ok_or(CellError::Num)?;
    let last = next.pred_opt().ok_or(CellError::Num)?;
    date::serial_from_naive(last, cx.date1904).ok_or(CellError::Num)
}

fn days(cx: &mut Ctx, a: &[Expr]) -> V {
    two(cx, a, |end, start| Ok(end.trunc() - start.trunc()))
}

fn holidays(cx: &mut Ctx, e: Option<&Expr>) -> Result<HashSet<i64>, CellError> {
    let mut set = HashSet::new();
    if let Some(e) = e {
        cx.numbers(std::slice::from_ref(e), &mut |n| {
            set.insert(n.trunc() as i64);
        })?;
    }
    Ok(set)
}

fn is_workday(cx: &Ctx, s: i64, hol: &HashSet<i64>) -> bool {
    let wd = date::weekday_sun0(s as f64, cx.date1904);
    wd != 0 && wd != 6 && !hol.contains(&s)
}

fn networkdays(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = networkdays_inner(cx, a);
    r.into()
}

fn networkdays_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let s = cx.num(&a[0])?.trunc() as i64;
    let e = cx.num(&a[1])?.trunc() as i64;
    let hol = holidays(cx, arg(a, 2))?;
    let (lo, hi, sign) = if s <= e { (s, e, 1.0) } else { (e, s, -1.0) };
    if hi - lo > 4_000_000 {
        return Err(CellError::Num);
    }
    Ok(sign * (lo..=hi).filter(|&d| is_workday(cx, d, &hol)).count() as f64)
}

fn workday(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = workday_inner(cx, a);
    r.into()
}

fn workday_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let mut d = cx.num(&a[0])?.trunc() as i64;
    let n = cx.num(&a[1])?.trunc() as i64;
    let hol = holidays(cx, arg(a, 2))?;
    if n.abs() > 1_000_000 {
        return Err(CellError::Num);
    }
    let step = if n >= 0 { 1 } else { -1 };
    let mut left = n.abs();
    while left > 0 {
        d += step;
        if d < 0 {
            return Err(CellError::Num);
        }
        if is_workday(cx, d, &hol) {
            left -= 1;
        }
    }
    Ok(d as f64)
}

// ---------------------------------------------------------------------------
// Finance

/// The five annuity arguments in order, the optional ones defaulted to 0.
fn annuity_args(cx: &mut Ctx, a: &[Expr]) -> Result<[f64; 5], CellError> {
    Ok([cx.num(&a[0])?, cx.num(&a[1])?, cx.num(&a[2])?, cx.num_or(a, 3, 0.0)?, cx.num_or(a, 4, 0.0)?])
}

fn pmt(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = annuity_args(cx, a).and_then(|[rate, n, pv, fv, ty]| {
        if n == 0.0 {
            return Err(CellError::Num);
        }
        if rate == 0.0 {
            return Ok(-(pv + fv) / n);
        }
        let g = (1.0 + rate).powf(n);
        let ty = if ty != 0.0 { 1.0 } else { 0.0 };
        Ok(-(rate * (fv + pv * g)) / ((1.0 + rate * ty) * (g - 1.0)))
    });
    r.into()
}

fn fv(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = annuity_args(cx, a).map(|[rate, n, pmt, pv, ty]| {
        if rate == 0.0 {
            return -(pv + pmt * n);
        }
        let g = (1.0 + rate).powf(n);
        let ty = if ty != 0.0 { 1.0 } else { 0.0 };
        -(pv * g + pmt * (1.0 + rate * ty) * (g - 1.0) / rate)
    });
    r.into()
}

fn pv(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = annuity_args(cx, a).map(|[rate, n, pmt, fv, ty]| {
        if rate == 0.0 {
            return -(fv + pmt * n);
        }
        let g = (1.0 + rate).powf(n);
        let ty = if ty != 0.0 { 1.0 } else { 0.0 };
        -(fv + pmt * (1.0 + rate * ty) * (g - 1.0) / rate) / g
    });
    r.into()
}

fn nper(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = annuity_args(cx, a).and_then(|[rate, pmt, pv, fv, ty]| {
        if rate == 0.0 {
            if pmt == 0.0 {
                return Err(CellError::Num);
            }
            return Ok(-(pv + fv) / pmt);
        }
        let ty = if ty != 0.0 { 1.0 } else { 0.0 };
        let num = pmt * (1.0 + rate * ty) - fv * rate;
        let den = pmt * (1.0 + rate * ty) + pv * rate;
        if num / den <= 0.0 {
            return Err(CellError::Num);
        }
        Ok((num / den).ln() / (1.0 + rate).ln())
    });
    r.into()
}

fn npv(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = npv_inner(cx, a);
    r.into()
}

fn npv_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let rate = cx.num(&a[0])?;
    let vals = nums(cx, &a[1..])?;
    if rate == -1.0 {
        return Err(CellError::Div0);
    }
    Ok(vals.iter().enumerate().map(|(i, v)| v / (1.0 + rate).powi(i as i32 + 1)).sum())
}

/// Newton's method from a guess, for IRR and RATE. Fails with #NUM! when it
/// does not settle, as Excel does after its own iteration limit.
fn newton(guess: f64, f: impl Fn(f64) -> f64) -> Result<f64, CellError> {
    let mut x = guess;
    for _ in 0..200 {
        let y = f(x);
        let h = 1e-7 * x.abs().max(1e-7);
        let d = (f(x + h) - f(x - h)) / (2.0 * h);
        if !d.is_finite() || d == 0.0 {
            return Err(CellError::Num);
        }
        let next = x - y / d;
        if !next.is_finite() || next <= -1.0 {
            return Err(CellError::Num);
        }
        if (next - x).abs() < 1e-12 * next.abs().max(1.0) {
            return Ok(next);
        }
        x = next;
    }
    Err(CellError::Num)
}

fn irr(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = irr_inner(cx, a);
    r.into()
}

fn irr_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let mut vals = Vec::new();
    match cx.eval(&a[0]) {
        V::Ref(s, r) => {
            for (_, c) in cx.sheets[s].cells_in(r) {
                match &c.value {
                    Value::Number(n) => vals.push(*n),
                    Value::Error(e) => return Err(*e),
                    _ => {}
                }
            }
        }
        v => vals = nums_of(cx, v)?,
    }
    let guess = cx.num_or(a, 1, 0.1)?;
    if !(vals.iter().any(|&v| v > 0.0) && vals.iter().any(|&v| v < 0.0)) {
        return Err(CellError::Num);
    }
    newton(guess, |r| vals.iter().enumerate().map(|(i, v)| v / (1.0 + r).powi(i as i32)).sum())
}

fn nums_of(cx: &mut Ctx, v: V) -> Result<Vec<f64>, CellError> {
    let arr = cx.materialize(v);
    let mut out = Vec::new();
    for x in &arr.data {
        match x {
            Value::Number(n) => out.push(*n),
            Value::Error(e) => return Err(*e),
            _ => {}
        }
    }
    Ok(out)
}

fn rate(cx: &mut Ctx, a: &[Expr]) -> V {
    let r = rate_inner(cx, a);
    r.into()
}

fn rate_inner(cx: &mut Ctx, a: &[Expr]) -> Result<f64, CellError> {
    let [n, pmt, pv, fv, ty] = annuity_args(cx, a)?;
    let guess = cx.num_or(a, 5, 0.1)?;
    let ty = if ty != 0.0 { 1.0 } else { 0.0 };
    newton(guess, |r| {
        if r.abs() < 1e-12 {
            return pv + pmt * n + fv;
        }
        let g = (1.0 + r).powf(n);
        pv * g + pmt * (1.0 + r * ty) * (g - 1.0) / r + fv
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_and_complete() {
        for table in TABLES {
            assert!(table.windows(2).all(|w| w[0].0 < w[1].0), "every table must be sorted by name");
        }
        assert!(FUNCTIONS.windows(2).all(|w| w[0] < w[1]), "FUNCTIONS must be sorted");
        for name in FUNCTIONS {
            assert!(lookup(name).is_some());
        }
        assert!(FUNCTIONS.len() >= 120);
        assert_eq!(check_arity("SUM", 0), Some("SUM takes at least 1 argument, not 0.".into()));
        assert_eq!(check_arity("IF", 2), None);
        assert!(check_arity("ROUND", 3).is_some());
    }
}
