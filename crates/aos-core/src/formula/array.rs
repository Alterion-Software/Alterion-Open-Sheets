//! Dynamic arrays: SEQUENCE, FILTER, SORT, SORTBY, UNIQUE, the shaping
//! functions (TAKE, DROP, VSTACK, TOCOL, WRAPROWS and the rest), the matrix
//! functions, and the helpers other modules use to take and give arrays.
//!
//! A function here returns a whole array. Inside another formula it is used
//! whole (`=SUM(SEQUENCE(10))`); as a cell's result the cell shows its first
//! value until the workbook spills results into the cells around it.

use std::cmp::Ordering;
use std::rc::Rc;

use super::eval::{Array, Ctx, V, compare, to_num};
use super::functions::{Entry, MANY, arg};
use super::parser::Expr;
use super::stats::{flag, func, invert_matrix};
use crate::addr::{MAX_COLS, MAX_ROWS};
use crate::value::{CellError, Value, round15};

/// Excel answers an empty result (FILTER matching nothing, TAKE of zero
/// rows) with #CALC!, an error this engine does not have yet; #VALUE!
/// stands in for it.
const CALC: CellError = CellError::Value;

/// An argument as an array: a range read whole, a single value as 1x1. An
/// error given as the argument itself is the result.
pub(crate) fn array_arg(cx: &mut Ctx, e: &Expr) -> Result<Rc<Array>, CellError> {
    match cx.eval(e) {
        V::Val(Value::Error(err)) => Err(err),
        v => Ok(cx.materialize(v)),
    }
}

/// An array result; a single value is returned as itself.
pub(crate) fn array_out(rows: usize, cols: usize, mut data: Vec<Value>) -> V {
    if rows * cols == 1 {
        return V::Val(data.pop().unwrap_or_default());
    }
    V::Arr(Rc::new(Array { rows, cols, data }))
}

fn at(a: &Array, r: usize, c: usize) -> Value {
    a.data[r * a.cols + c].clone()
}

/// The size an array result may have: at most the sheet's rows and columns.
fn size_arg(cx: &mut Ctx, a: &[Expr], i: usize, max: u32) -> Result<usize, CellError> {
    let x = cx.num_or(a, i, 1.0)?.trunc();
    if x < 0.0 || x > max as f64 {
        return Err(CellError::Value);
    }
    if x == 0.0 {
        return Err(CALC);
    }
    Ok(x as usize)
}

func!(sequence(cx, a) -> V {
    let rows = size_arg(cx, a, 0, MAX_ROWS)?;
    let cols = size_arg(cx, a, 1, MAX_COLS)?;
    let start = cx.num_or(a, 2, 1.0)?;
    let step = cx.num_or(a, 3, 1.0)?;
    let data = (0..rows * cols).map(|i| Value::num(start + step * i as f64)).collect();
    Ok(array_out(rows, cols, data))
});

func!(randarray(cx, a) -> V {
    let rows = size_arg(cx, a, 0, MAX_ROWS)?;
    let cols = size_arg(cx, a, 1, MAX_COLS)?;
    let lo = cx.num_or(a, 2, 0.0)?;
    let hi = cx.num_or(a, 3, 1.0)?;
    let whole = flag(cx, a, 4, false)?;
    if lo > hi || (whole && (lo.fract() != 0.0 || hi.fract() != 0.0)) {
        return Err(CellError::Value);
    }
    let data = (0..rows * cols)
        .map(|_| {
            let r = cx.random();
            Value::Number(if whole { lo + (r * (hi - lo + 1.0)).floor() } else { lo + r * (hi - lo) })
        })
        .collect();
    Ok(array_out(rows, cols, data))
});

/// Whether a FILTER include value keeps its row: numbers and TRUE/FALSE as
/// in IF, blanks as FALSE, text is #VALUE!.
fn keeps(v: &Value) -> Result<bool, CellError> {
    match v {
        Value::Number(n) => Ok(*n != 0.0),
        Value::Bool(b) => Ok(*b),
        Value::Empty => Ok(false),
        Value::Text(_) => Err(CellError::Value),
        Value::Error(e) => Err(*e),
    }
}

func!(filter(cx, a) -> V {
    let arr = array_arg(cx, &a[0])?;
    let inc = array_arg(cx, &a[1])?;
    let by_rows = if inc.cols == 1 && inc.rows == arr.rows {
        true
    } else if inc.rows == 1 && inc.cols == arr.cols {
        false
    } else {
        return Err(CellError::Value);
    };
    let flags = inc.data.iter().map(keeps).collect::<Result<Vec<_>, _>>()?;
    let kept: Vec<usize> = (0..flags.len()).filter(|&i| flags[i]).collect();
    if kept.is_empty() {
        return match arg(a, 2) {
            Some(e) => Ok(cx.eval(e)),
            None => Err(CALC),
        };
    }
    let (rows, cols) = if by_rows { (kept.len(), arr.cols) } else { (arr.rows, kept.len()) };
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            data.push(if by_rows { at(&arr, kept[r], c) } else { at(&arr, r, kept[c]) });
        }
    }
    Ok(array_out(rows, cols, data))
});

/// The lines (rows, or columns when `by_col`) of an array.
fn lines(arr: &Array, by_col: bool) -> Vec<Vec<Value>> {
    if by_col {
        (0..arr.cols).map(|c| (0..arr.rows).map(|r| at(arr, r, c)).collect()).collect()
    } else {
        arr.data.chunks(arr.cols.max(1)).map(<[Value]>::to_vec).collect()
    }
}

/// An array put back together from its lines.
fn from_lines(lines: Vec<Vec<Value>>, by_col: bool) -> V {
    let count = lines.len();
    let len = lines.first().map_or(0, Vec::len);
    if !by_col {
        return array_out(count, len, lines.into_iter().flatten().collect());
    }
    let mut data = Vec::with_capacity(count * len);
    for r in 0..len {
        for line in &lines {
            data.push(line[r].clone());
        }
    }
    array_out(len, count, data)
}

/// Sort order for SORT and SORTBY: numbers, then text, then TRUE/FALSE,
/// then errors, blanks last whichever the direction.
fn sort_cmp(x: &Value, y: &Value, desc: bool) -> Ordering {
    match (x.is_empty(), y.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    let o = compare(x, y);
    if desc { o.reverse() } else { o }
}

/// A sort order argument: 1 ascending, -1 descending.
fn order(v: &Value) -> Result<bool, CellError> {
    let x = to_num(v)?;
    if x == 1.0 {
        Ok(false)
    } else if x == -1.0 {
        Ok(true)
    } else {
        Err(CellError::Value)
    }
}

/// The values of an argument as a list (a single value as one).
fn list_arg(cx: &mut Ctx, a: &[Expr], i: usize, default: f64) -> Result<Vec<Value>, CellError> {
    match arg(a, i) {
        None => Ok(vec![Value::Number(default)]),
        Some(e) => Ok(array_arg(cx, e)?.data.clone()),
    }
}

func!(sort(cx, a) -> V {
    let arr = array_arg(cx, &a[0])?;
    let indices = list_arg(cx, a, 1, 1.0)?;
    let orders = list_arg(cx, a, 2, 1.0)?;
    let by_col = flag(cx, a, 3, false)?;
    let mut lines = lines(&arr, by_col);
    let width = lines.first().map_or(0, Vec::len);
    let mut keys = Vec::new();
    for (k, idx) in indices.iter().enumerate() {
        let i = to_num(idx)?.trunc();
        if i < 1.0 || i > width as f64 {
            return Err(CellError::Value);
        }
        let desc = order(orders.get(k).or(orders.first()).unwrap_or(&Value::Number(1.0)))?;
        keys.push((i as usize - 1, desc));
    }
    lines.sort_by(|x, y| keys.iter().map(|&(i, desc)| sort_cmp(&x[i], &y[i], desc)).find(|o| o.is_ne()).unwrap_or(Ordering::Equal));
    Ok(from_lines(lines, by_col))
});

func!(sortby(cx, a) -> V {
    let arr = array_arg(cx, &a[0])?;
    let mut keys: Vec<(Rc<Array>, bool)> = Vec::new();
    let mut by_col = None;
    let mut i = 1;
    while i < a.len() {
        let key = array_arg(cx, &a[i])?;
        let desc = match arg(a, i + 1) {
            Some(e) => order(&cx.value(e))?,
            None => false,
        };
        let cols = if key.cols == 1 && key.rows == arr.rows {
            false
        } else if key.rows == 1 && key.cols == arr.cols {
            true
        } else {
            return Err(CellError::Value);
        };
        if by_col.is_some_and(|b| b != cols) {
            return Err(CellError::Value);
        }
        by_col = Some(cols);
        keys.push((key, desc));
        i += 2;
    }
    let by_col = by_col.unwrap_or(false);
    let lines = lines(&arr, by_col);
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&x, &y| keys.iter().map(|(k, desc)| sort_cmp(&k.data[x], &k.data[y], *desc)).find(|o| o.is_ne()).unwrap_or(Ordering::Equal));
    Ok(from_lines(order.into_iter().map(|i| lines[i].clone()).collect(), by_col))
});

/// Equality as UNIQUE sees it: same type, text without regard to case.
fn same(x: &Value, y: &Value) -> bool {
    match (x, y) {
        (Value::Number(p), Value::Number(q)) => round15(*p) == round15(*q),
        (Value::Text(p), Value::Text(q)) => p.to_lowercase() == q.to_lowercase(),
        _ => x == y,
    }
}

func!(unique(cx, a) -> V {
    let arr = array_arg(cx, &a[0])?;
    let by_col = flag(cx, a, 1, false)?;
    let once = flag(cx, a, 2, false)?;
    let lines = lines(&arr, by_col);
    let eq = |p: &[Value], q: &[Value]| p.iter().zip(q).all(|(x, y)| same(x, y));
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        match groups.iter_mut().find(|g| eq(&lines[g.0], line)) {
            Some(g) => g.1 += 1,
            None => groups.push((i, 1)),
        }
    }
    let kept: Vec<Vec<Value>> = groups.into_iter().filter(|g| !once || g.1 == 1).map(|g| lines[g.0].clone()).collect();
    if kept.is_empty() {
        return Err(CALC);
    }
    Ok(from_lines(kept, by_col))
});

/// The rows or columns to pick: 1-based, negative from the end.
fn picks(cx: &mut Ctx, a: &[Expr], count: usize) -> Result<Vec<usize>, CellError> {
    let mut out = Vec::new();
    for e in &a[1..] {
        for v in &array_arg(cx, e)?.data {
            let i = to_num(v)?.trunc();
            if i == 0.0 || i.abs() > count as f64 {
                return Err(CellError::Value);
            }
            out.push(if i > 0.0 { i as usize - 1 } else { count - (-i) as usize });
        }
    }
    Ok(out)
}

fn choose_lines(cx: &mut Ctx, a: &[Expr], by_col: bool) -> Result<V, CellError> {
    let arr = array_arg(cx, &a[0])?;
    let lines = lines(&arr, by_col);
    let picked = picks(cx, a, lines.len())?;
    Ok(from_lines(picked.into_iter().map(|i| lines[i].clone()).collect(), by_col))
}

func!(chooserows(cx, a) -> V { choose_lines(cx, a, false) });

func!(choosecols(cx, a) -> V { choose_lines(cx, a, true) });

/// TAKE's and DROP's count: None when left out.
fn count_arg(cx: &mut Ctx, a: &[Expr], i: usize) -> Result<Option<i64>, CellError> {
    match arg(a, i) {
        None => Ok(None),
        Some(e) => Ok(Some(cx.num(e)?.trunc() as i64)),
    }
}

/// The range of indices TAKE keeps (or DROP drops) from `len`.
fn span(n: i64, len: usize) -> std::ops::Range<usize> {
    let k = (n.unsigned_abs() as usize).min(len);
    if n >= 0 { 0..k } else { len - k..len }
}

fn take_drop(cx: &mut Ctx, a: &[Expr], take: bool) -> Result<V, CellError> {
    let arr = array_arg(cx, &a[0])?;
    let rows = count_arg(cx, a, 1)?;
    let cols = count_arg(cx, a, 2)?;
    let keep = |n: Option<i64>, len: usize| -> Result<Vec<usize>, CellError> {
        let all: Vec<usize> = (0..len).collect();
        let Some(n) = n else { return Ok(all) };
        let s = span(n, len);
        let kept: Vec<usize> = if take { all[s].to_vec() } else { all.into_iter().filter(|i| !s.contains(i)).collect() };
        if kept.is_empty() { Err(CALC) } else { Ok(kept) }
    };
    let (rs, cs) = (keep(rows, arr.rows)?, keep(cols, arr.cols)?);
    let data = rs.iter().flat_map(|&r| cs.iter().map(move |&c| (r, c))).map(|(r, c)| at(&arr, r, c)).collect();
    Ok(array_out(rs.len(), cs.len(), data))
}

func!(take(cx, a) -> V { take_drop(cx, a, true) });

func!(drop_fn(cx, a) -> V { take_drop(cx, a, false) });

/// A pad value: the argument when given, else #N/A.
fn pad_arg(cx: &mut Ctx, a: &[Expr], i: usize) -> Value {
    match arg(a, i) {
        Some(e) => cx.value(e),
        None => Value::Error(CellError::NA),
    }
}

func!(expand(cx, a) -> V {
    let arr = array_arg(cx, &a[0])?;
    let rows = match arg(a, 1) {
        Some(e) => cx.num(e)?.trunc(),
        None => arr.rows as f64,
    };
    let cols = match arg(a, 2) {
        Some(e) => cx.num(e)?.trunc(),
        None => arr.cols as f64,
    };
    if rows < arr.rows as f64 || cols < arr.cols as f64 || rows > MAX_ROWS as f64 || cols > MAX_COLS as f64 {
        return Err(CellError::Value);
    }
    let pad = pad_arg(cx, a, 3);
    let (rows, cols) = (rows as usize, cols as usize);
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            data.push(if r < arr.rows && c < arr.cols { at(&arr, r, c) } else { pad.clone() });
        }
    }
    Ok(array_out(rows, cols, data))
});

fn stack(cx: &mut Ctx, a: &[Expr], vertical: bool) -> Result<V, CellError> {
    let mut parts = Vec::new();
    for e in a {
        parts.push(array_arg(cx, e)?);
    }
    let na = Value::Error(CellError::NA);
    let mut all: Vec<Vec<Value>> = Vec::new();
    for p in &parts {
        all.extend(lines(p, !vertical));
    }
    let width = all.iter().map(Vec::len).max().unwrap_or(0);
    for line in &mut all {
        line.resize(width, na.clone());
    }
    Ok(from_lines(all, !vertical))
}

func!(vstack(cx, a) -> V { stack(cx, a, true) });

func!(hstack(cx, a) -> V { stack(cx, a, false) });

/// TOCOL and TOROW: the values in one line, skipping blanks (ignore 1),
/// errors (2) or both (3), read across rows or down columns.
fn to_line(cx: &mut Ctx, a: &[Expr], column: bool) -> Result<V, CellError> {
    let arr = array_arg(cx, &a[0])?;
    let ignore = cx.num_or(a, 1, 0.0)?.trunc();
    let by_col = flag(cx, a, 2, false)?;
    if !(0.0..=3.0).contains(&ignore) {
        return Err(CellError::Value);
    }
    let ignore = ignore as u8;
    let values: Vec<Value> = lines(&arr, by_col)
        .into_iter()
        .flatten()
        .filter(|v| !(ignore & 1 != 0 && v.is_empty() || ignore & 2 != 0 && matches!(v, Value::Error(_))))
        .collect();
    if values.is_empty() {
        return Err(CALC);
    }
    let len = values.len();
    Ok(if column { array_out(len, 1, values) } else { array_out(1, len, values) })
}

func!(tocol(cx, a) -> V { to_line(cx, a, true) });

func!(torow(cx, a) -> V { to_line(cx, a, false) });

/// WRAPROWS and WRAPCOLS: a single row or column cut into lines of
/// `wrap_count`, the last padded.
fn wrap_lines(cx: &mut Ctx, a: &[Expr], by_col: bool) -> Result<V, CellError> {
    let arr = array_arg(cx, &a[0])?;
    if arr.rows != 1 && arr.cols != 1 {
        return Err(CellError::Value);
    }
    let count = cx.num(&a[1])?.trunc();
    if count < 1.0 {
        return Err(CellError::Num);
    }
    let pad = pad_arg(cx, a, 2);
    let count = count as usize;
    let lines = arr
        .data
        .chunks(count)
        .map(|c| {
            let mut v = c.to_vec();
            v.resize(count, pad.clone());
            v
        })
        .collect();
    Ok(from_lines(lines, by_col))
}

func!(wraprows(cx, a) -> V { wrap_lines(cx, a, false) });

func!(wrapcols(cx, a) -> V { wrap_lines(cx, a, true) });

func!(transpose(cx, a) -> V {
    let arr = array_arg(cx, &a[0])?;
    Ok(from_lines(lines(&arr, false), true))
});

/// A matrix argument: numbers only, else #VALUE!.
fn matrix(cx: &mut Ctx, e: &Expr) -> Result<Vec<Vec<f64>>, CellError> {
    let arr = array_arg(cx, e)?;
    lines(&arr, false)
        .into_iter()
        .map(|line| {
            line.iter()
                .map(|v| match v {
                    Value::Number(n) => Ok(*n),
                    Value::Error(e) => Err(*e),
                    _ => Err(CellError::Value),
                })
                .collect()
        })
        .collect()
}

fn matrix_out(m: Vec<Vec<f64>>) -> V {
    let rows = m.len();
    let cols = m.first().map_or(0, Vec::len);
    array_out(rows, cols, m.into_iter().flatten().map(Value::num).collect())
}

func!(mmult(cx, a) -> V {
    let (x, y) = (matrix(cx, &a[0])?, matrix(cx, &a[1])?);
    let inner = x.first().map_or(0, Vec::len);
    if inner != y.len() {
        return Err(CellError::Value);
    }
    let cols = y.first().map_or(0, Vec::len);
    Ok(matrix_out(x.iter().map(|row| (0..cols).map(|c| (0..inner).map(|k| row[k] * y[k][c]).sum()).collect()).collect()))
});

fn square(cx: &mut Ctx, e: &Expr) -> Result<Vec<Vec<f64>>, CellError> {
    let m = matrix(cx, e)?;
    if m.iter().any(|r| r.len() != m.len()) {
        return Err(CellError::Value);
    }
    Ok(m)
}

func!(minverse(cx, a) -> V {
    let m = square(cx, &a[0])?;
    Ok(matrix_out(invert_matrix(&m).ok_or(CellError::Num)?))
});

func!(mdeterm(cx, a) -> f64 {
    let mut m = square(cx, &a[0])?;
    let k = m.len();
    let mut det = 1.0;
    for col in 0..k {
        let Some(p) = (col..k).max_by(|&i, &j| m[i][col].abs().total_cmp(&m[j][col].abs())) else { break };
        if m[p][col] == 0.0 {
            return Ok(0.0);
        }
        if p != col {
            m.swap(p, col);
            det = -det;
        }
        det *= m[col][col];
        let pivot = m[col].clone();
        for row in m.iter_mut().skip(col + 1) {
            let f = row[col] / pivot[col];
            row.iter_mut().zip(&pivot).for_each(|(x, p)| *x -= f * p);
        }
    }
    Ok(round15(det))
});

func!(munit(cx, a) -> V {
    let k = cx.num(&a[0])?.trunc();
    if k < 1.0 || k > MAX_COLS as f64 {
        return Err(CellError::Value);
    }
    let k = k as usize;
    Ok(array_out(k, k, (0..k * k).map(|i| Value::Number((i / k == i % k) as u8 as f64)).collect()))
});

func!(
    /// LOOKUP: the last value in the lookup vector at or below the key (of
    /// the same type), and what stands at that position in the result
    /// vector. A two-dimensional lookup array searches its first row or
    /// column, whichever is the longer side, and returns from its last.
    lookup(cx, a) -> Value {
    let key = cx.value(&a[0]);
    if let Value::Error(e) = key {
        return Err(e);
    }
    let arr = array_arg(cx, &a[1])?;
    let across = arr.cols > arr.rows;
    let len = if across { arr.cols } else { arr.rows };
    let search: Vec<Value> = (0..len).map(|i| if across { at(&arr, 0, i) } else { at(&arr, i, 0) }).collect();
    let kind = |v: &Value| match v {
        Value::Number(_) => 0,
        Value::Text(_) => 1,
        Value::Bool(_) => 2,
        _ => 3,
    };
    let found = search.iter().rposition(|v| kind(v) == kind(&key) && compare(v, &key) != Ordering::Greater).ok_or(CellError::NA)?;
    match arg(a, 2) {
        Some(e) => {
            let res = array_arg(cx, e)?;
            res.data.get(found).cloned().ok_or(CellError::NA)
        }
        None => Ok(if across { at(&arr, arr.rows - 1, found) } else { at(&arr, found, arr.cols - 1) }),
    }
});

// ---------------------------------------------------------------------------
// Spilling

/// Spilling an array result into the cells around its formula. `Book`
/// keeps one `Spills`, places each formula's result through it while
/// recalculating, and releases spills before any write over their cells.
pub(crate) mod spill {
    use std::collections::HashMap;
    use std::rc::Rc;

    use super::at;
    use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
    use crate::formula::eval::{Array, Ctx, V};
    use crate::formula::parser::Expr;
    use crate::sheet::{Cell, Sheet};
    use crate::value::{CellError, Value};

    /// Excel shows a result that cannot spill as #SPILL!.
    const SPILL: CellError = CellError::Spill;

    /// What a formula gives its cell: one value, or an array to spill into the
    /// cells below and to the right.
    pub(crate) enum Top {
        One(Value),
        Many(Rc<Array>),
    }

    /// Evaluate a cell's formula keeping a multi-cell result whole, a range or
    /// an array, so that it can spill. Blank positions show as 0, as in Excel.
    pub(crate) fn eval_spill(cx: &mut Ctx, e: &Expr) -> Top {
        let v = cx.eval(e);
        // Excel 365 semantics: a range or array result spills.
        let multi = match &v {
            V::Ref(_, r) => r.area() > 1,
            V::Arr(a) => a.rows * a.cols > 1,
            V::Val(_) => false,
        };
        let cell = |v: Value| match v {
            Value::Empty => Value::Number(0.0),
            Value::Number(n) => Value::num(n),
            other => other,
        };
        if !multi {
            return Top::One(cell(cx.scalar(v)));
        }
        let a = cx.materialize(v);
        Top::Many(Rc::new(Array { rows: a.rows, cols: a.cols, data: a.data.iter().cloned().map(cell).collect() }))
    }

    /// The spilled areas of a workbook: for each formula whose result is an
    /// array, the range it fills (its own cell included) and whether it
    /// filled it, or is waiting for room and shows #SPILL!. The spilled
    /// values live in the sheets' cells as values without formulas, so every
    /// reader (formulas, the grid, copy) sees them like typed values.
    #[derive(Clone, Debug, Default)]
    pub(crate) struct Spills {
        areas: HashMap<(usize, CellRef), (Range, bool)>,
    }

    impl Spills {
        pub fn is_empty(&self) -> bool {
            self.areas.is_empty()
        }

        /// Whether `c` is a formula whose result spills, or waits to.
        pub fn has(&self, sheet: usize, c: CellRef) -> bool {
            self.areas.contains_key(&(sheet, c))
        }

        /// The formula cell whose spill covers `c`, other than `c` itself.
        pub fn owner(&self, sheet: usize, c: CellRef) -> Option<CellRef> {
            self.areas.iter().find(|((s, anchor), (r, filled))| *filled && *s == sheet && *anchor != c && r.contains(c)).map(|((_, anchor), _)| *anchor)
        }

        /// Every formula cell whose result fills, or would fill, `c`: the
        /// formulas to recalculate when `c` is typed into or cleared.
        pub fn anchors_over(&self, sheet: usize, c: CellRef) -> Vec<CellRef> {
            self.areas.iter().filter(|((s, anchor), (r, _))| *s == sheet && *anchor != c && r.contains(c)).map(|((_, anchor), _)| *anchor).collect()
        }

        /// The range an anchor's result fills, when it spills.
        pub fn area(&self, sheet: usize, anchor: CellRef) -> Option<Range> {
            self.areas.get(&(sheet, anchor)).filter(|a| a.1).map(|a| a.0)
        }

        /// Take back an anchor's spill, emptying the cells it filled. Returns
        /// the cells whose values changed, for recalculating what reads them.
        pub fn clear(&mut self, sheets: &mut [Sheet], sheet: usize, anchor: CellRef) -> Vec<CellRef> {
            let Some((r, true)) = self.areas.remove(&(sheet, anchor)) else { return Vec::new() };
            let mut changed = Vec::new();
            for row in r.start.row..=r.end.row {
                for col in r.start.col..=r.end.col {
                    let c = CellRef::new(row, col);
                    if c == anchor {
                        continue;
                    }
                    if let Some(mut cell) = sheets[sheet].get(c).cloned()
                        && cell.formula.is_none()
                    {
                        cell.value = Value::Empty;
                        sheets[sheet].put(c, Some(cell));
                        changed.push(c);
                    }
                }
            }
            changed
        }

        /// Before `c` is written (typed into, cleared, pasted, undone): take
        /// back every spill that covers it or comes from it, so the write
        /// and its undo record see the cell without spilled values. Returns
        /// the formula cells taken back, for recalculating.
        pub fn release(&mut self, sheets: &mut [Sheet], sheet: usize, c: CellRef) -> Vec<CellRef> {
            let mut anchors = self.anchors_over(sheet, c);
            if self.areas.contains_key(&(sheet, c)) {
                anchors.push(c);
            }
            for &a in &anchors {
                self.clear(sheets, sheet, a);
            }
            anchors
        }

        /// Take back every spill, as before rows or columns move.
        pub fn clear_all(&mut self, sheets: &mut [Sheet]) -> Vec<(usize, CellRef)> {
            let anchors: Vec<(usize, CellRef)> = self.areas.keys().copied().collect();
            anchors.into_iter().flat_map(|(s, a)| self.clear(sheets, s, a).into_iter().map(move |c| (s, c))).collect()
        }

        /// Put an anchor's new result: a single value stays in its cell, an
        /// array fills the cells around it unless one of them holds something
        /// (a value, a formula, another spill) or it would run off the sheet, in
        /// which case the anchor shows #SPILL!. Returns the anchor's value and
        /// the cells whose values changed.
        pub fn place(&mut self, sheets: &mut [Sheet], sheet: usize, anchor: CellRef, top: Top) -> (Value, Vec<CellRef>) {
            let mut changed = self.clear(sheets, sheet, anchor);
            let arr = match top {
                Top::One(v) => return (v, changed),
                Top::Many(arr) => arr,
            };
            let (last_row, last_col) = (anchor.row as usize + arr.rows - 1, anchor.col as usize + arr.cols - 1);
            if last_row >= MAX_ROWS as usize || last_col >= MAX_COLS as usize {
                return (Value::Error(SPILL), changed);
            }
            let r = Range::new(anchor, CellRef::new(last_row as u32, last_col as u32));
            let cells = || (0..arr.rows).flat_map(|dr| (0..arr.cols).map(move |dc| (dr, dc))).filter(|&p| p != (0, 0));
            let blocked = cells().any(|(dr, dc)| {
                let c = CellRef::new(anchor.row + dr as u32, anchor.col + dc as u32);
                sheets[sheet].get(c).is_some_and(|cell| cell.formula.is_some() || !cell.value.is_empty())
                    || self.owner(sheet, c).is_some_and(|other| other != anchor)
            });
            self.areas.insert((sheet, anchor), (r, !blocked));
            if blocked {
                return (Value::Error(SPILL), changed);
            }
            for (dr, dc) in cells() {
                let c = CellRef::new(anchor.row + dr as u32, anchor.col + dc as u32);
                let style = sheets[sheet].style_id_at(c);
                let mut cell = sheets[sheet].get(c).cloned().unwrap_or(Cell { style, ..Cell::default() });
                cell.value = at(&arr, dr, dc);
                sheets[sheet].put(c, Some(cell));
                changed.push(c);
            }
            (at(&arr, 0, 0), changed)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn sheets() -> Vec<Sheet> {
            vec![Sheet::new("Sheet1")]
        }

        fn many(rows: usize, cols: usize) -> Top {
            Top::Many(Rc::new(Array { rows, cols, data: (1..=rows * cols).map(|i| Value::Number(i as f64)).collect() }))
        }

        fn c(a1: &str) -> CellRef {
            CellRef::parse(a1).unwrap()
        }

        #[test]
        fn spills_and_takes_back() {
            let mut sh = sheets();
            let mut sp = Spills::default();
            let (v, changed) = sp.place(&mut sh, 0, c("B2"), many(2, 2));
            assert_eq!(v, Value::Number(1.0));
            assert_eq!(changed.len(), 3);
            assert_eq!(sh[0].value(c("C3")), &Value::Number(4.0));
            assert_eq!(sp.owner(0, c("C2")), Some(c("B2")));
            assert_eq!(sp.owner(0, c("B2")), None);
            assert_eq!(sp.area(0, c("B2")).map(|r| r.a1()), Some("B2:C3".into()));
            // A smaller result takes back the cells it no longer fills.
            let (_, changed) = sp.place(&mut sh, 0, c("B2"), many(2, 1));
            assert!(changed.contains(&c("C3")));
            assert!(sh[0].get(c("C3")).is_none());
            assert_eq!(sh[0].value(c("B3")), &Value::Number(2.0));
            let (v, _) = sp.place(&mut sh, 0, c("B2"), Top::One(Value::Number(7.0)));
            assert_eq!(v, Value::Number(7.0));
            assert!(sh[0].get(c("B3")).is_none());
            assert_eq!(sp.area(0, c("B2")), None);
            // Typing into a spilled cell takes the whole spill back.
            sp.place(&mut sh, 0, c("B2"), many(3, 1));
            assert_eq!(sp.release(&mut sh, 0, c("B4")), vec![c("B2")]);
            assert!(sh[0].get(c("B3")).is_none());
            assert!(sp.release(&mut sh, 0, c("B4")).is_empty());
        }

        #[test]
        fn blocked_spills_show_an_error() {
            let mut sh = sheets();
            let mut sp = Spills::default();
            sh[0].put(c("A3"), Some(Cell { value: Value::Text("x".into()), ..Cell::default() }));
            let (v, changed) = sp.place(&mut sh, 0, c("A1"), many(3, 1));
            assert_eq!(v, Value::Error(SPILL));
            assert!(changed.is_empty());
            assert!(sh[0].get(c("A2")).is_none());
            // The blocked formula waits for room over the cells it wants.
            assert_eq!(sp.anchors_over(0, c("A3")), vec![c("A1")]);
            assert_eq!(sp.owner(0, c("A2")), None);
            sh[0].put(c("A3"), None);
            assert_eq!(sp.place(&mut sh, 0, c("A1"), many(3, 1)).0, Value::Number(1.0));
            assert_eq!(sp.clear(&mut sh, 0, c("A1")).len(), 2);
            // Another spill blocks too, and running off the sheet does.
            sp.place(&mut sh, 0, c("C1"), many(1, 2));
            assert_eq!(sp.place(&mut sh, 0, c("D1"), many(1, 1)).0, Value::Number(1.0));
            assert_eq!(sp.place(&mut sh, 0, c("B1"), many(1, 3)).0, Value::Error(SPILL));
            let last = CellRef::new(MAX_ROWS - 1, 0);
            assert_eq!(sp.place(&mut sh, 0, last, many(2, 1)).0, Value::Error(SPILL));
            assert_eq!(sp.clear_all(&mut sh), vec![(0, c("D1"))]);
        }

        #[test]
        fn evaluates_whole() {
            let mut book = crate::Book::new();
            book.set_input(0, c("A1"), "5").unwrap();
            let sheets = vec![book.sheet(0).clone()];
            let mut rng = 1;
            let mut cx = Ctx { sheets: &sheets, sheet: 0, cell: c("Z1"), date1904: false, now: 0.0, rng: &mut rng };
            let range = Expr::Ref(0, Range::parse("A1:A2").unwrap());
            match eval_spill(&mut cx, &range) {
                Top::Many(a) => assert_eq!(a.data, vec![Value::Number(5.0), Value::Number(0.0)]),
                Top::One(v) => panic!("{v:?}"),
            }
            assert!(matches!(eval_spill(&mut cx, &Expr::Ref(0, Range::parse("A2").unwrap())), Top::One(Value::Number(0.0))));
        }
    }
}

/// This module's functions: (name, implementation, fewest arguments, most
/// arguments, volatile), sorted by name.
pub(crate) const TABLE: &[Entry] = &[
    ("CHOOSECOLS", choosecols, 2, MANY, false),
    ("CHOOSEROWS", chooserows, 2, MANY, false),
    ("DROP", drop_fn, 2, 3, false),
    ("EXPAND", expand, 2, 4, false),
    ("FILTER", filter, 2, 3, false),
    ("HSTACK", hstack, 1, MANY, false),
    ("LOOKUP", lookup, 2, 3, false),
    ("MDETERM", mdeterm, 1, 1, false),
    ("MINVERSE", minverse, 1, 1, false),
    ("MMULT", mmult, 2, 2, false),
    ("MUNIT", munit, 1, 1, false),
    ("RANDARRAY", randarray, 0, 5, true),
    ("SEQUENCE", sequence, 1, 4, false),
    ("SORT", sort, 1, 4, false),
    ("SORTBY", sortby, 2, MANY, false),
    ("TAKE", take, 2, 3, false),
    ("TOCOL", tocol, 1, 3, false),
    ("TOROW", torow, 1, 3, false),
    ("TRANSPOSE", transpose, 1, 1, false),
    ("UNIQUE", unique, 1, 3, false),
    ("VSTACK", vstack, 1, MANY, false),
    ("WRAPCOLS", wrapcols, 2, 3, false),
    ("WRAPROWS", wraprows, 2, 3, false),
];

#[cfg(test)]
mod tests {
    use super::super::stats::testing::{arr, err, ev_in, num};
    use crate::value::{CellError, Value};

    #[test]
    fn generating() {
        assert_eq!(arr("SEQUENCE(2,3)"), "{1,2,3;4,5,6}");
        assert_eq!(arr("SEQUENCE(3,1,10,-5)"), "{10;5;0}");
        assert_eq!(num("SUM(SEQUENCE(100))"), 5050.0);
        assert_eq!(err("SEQUENCE(0)"), CellError::Value);
        assert_eq!(err("SEQUENCE(-1)"), CellError::Value);
        assert_eq!(num("ROWS(RANDARRAY(4,2))"), 4.0);
        assert_eq!(num("COUNTIFS(RANDARRAY(50,1,5,7,TRUE),\">=5\",RANDARRAY(50,1,5,7,TRUE),\"<=7\")"), 50.0);
        assert_eq!(num("SUMPRODUCT(--(RANDARRAY(20)<1))"), 20.0);
        assert_eq!(err("RANDARRAY(2,2,5,1)"), CellError::Value);
    }

    #[test]
    fn filter_sort_unique() {
        assert_eq!(arr("FILTER({1;2;3},{TRUE;FALSE;TRUE})"), "{1;3}");
        assert_eq!(arr("FILTER({1,2,3;4,5,6},{1,0,1})"), "{1,3;4,6}");
        assert_eq!(arr("FILTER({\"a\",1;\"b\",2;\"c\",3},{1;2;3}>1)"), "{\"b\",2;\"c\",3}");
        assert_eq!(ev_in(&mut crate::Book::new(), "FILTER({1;2},{0;0},\"none\")"), Value::Text("none".into()));
        assert_eq!(err("FILTER({1;2},{0;0})"), CellError::Value);
        assert_eq!(err("FILTER({1;2},{1;0;1})"), CellError::Value);
        assert_eq!(err("FILTER({1;2},{1;#N/A})"), CellError::NA);
        assert_eq!(arr("SORT({3;1;2})"), "{1;2;3}");
        assert_eq!(arr("SORT({3;1;2},1,-1)"), "{3;2;1}");
        assert_eq!(arr("SORT({\"b\",2;\"a\",3;\"c\",1},2)"), "{\"c\",1;\"b\",2;\"a\",3}");
        assert_eq!(arr("SORT({3,1,2},1,1,TRUE)"), "{1,2,3}");
        assert_eq!(arr("SORT({\"b\";1;TRUE;\"A\"})"), "{1;\"A\";\"b\";TRUE}");
        assert_eq!(arr("SORT({1,2;1,1;0,5},{1,2},{1,-1})"), "{0,5;1,2;1,1}");
        assert_eq!(err("SORT({1;2},3)"), CellError::Value);
        assert_eq!(err("SORT({1;2},1,0)"), CellError::Value);
        assert_eq!(arr("SORTBY({\"a\";\"b\";\"c\"},{3;1;2})"), "{\"b\";\"c\";\"a\"}");
        assert_eq!(arr("SORTBY({\"a\";\"b\";\"c\"},{1;1;0},1,{3;2;1},-1)"), "{\"c\";\"a\";\"b\"}");
        assert_eq!(err("SORTBY({1;2},{1;2;3})"), CellError::Value);
        assert_eq!(arr("UNIQUE({1;2;1;3})"), "{1;2;3}");
        assert_eq!(arr("UNIQUE({\"a\";\"A\";\"b\"})"), "{\"a\";\"b\"}");
        assert_eq!(arr("UNIQUE({1;2;1;3},,TRUE)"), "{2;3}");
        assert_eq!(arr("UNIQUE({1,1,2},TRUE)"), "{1,2}");
        assert_eq!(arr("UNIQUE({1,2;1,2;1,3})"), "{1,2;1,3}");
        assert_eq!(err("UNIQUE({1;1},,TRUE)"), CellError::Value);
    }

    #[test]
    fn shaping() {
        let a = "{1,2,3;4,5,6;7,8,9}";
        assert_eq!(arr(&format!("CHOOSECOLS({a},1,3)")), "{1,3;4,6;7,9}");
        assert_eq!(arr(&format!("CHOOSECOLS({a},-1)")), "{3;6;9}");
        assert_eq!(arr(&format!("CHOOSEROWS({a},{{3,1}})")), "{7,8,9;1,2,3}");
        assert_eq!(err(&format!("CHOOSEROWS({a},4)")), CellError::Value);
        assert_eq!(err(&format!("CHOOSEROWS({a},0)")), CellError::Value);
        assert_eq!(arr(&format!("TAKE({a},2)")), "{1,2,3;4,5,6}");
        assert_eq!(arr(&format!("TAKE({a},,-1)")), "{3;6;9}");
        assert_eq!(arr(&format!("TAKE({a},-1,2)")), "{7,8}");
        assert_eq!(arr(&format!("TAKE({a},10)")), "{1,2,3;4,5,6;7,8,9}");
        assert_eq!(err(&format!("TAKE({a},0)")), CellError::Value);
        assert_eq!(arr(&format!("DROP({a},2)")), "{7,8,9}");
        assert_eq!(arr(&format!("DROP({a},-1,1)")), "{2,3;5,6}");
        assert_eq!(err(&format!("DROP({a},3)")), CellError::Value);
        assert_eq!(arr("EXPAND({1,2},2,3)"), "{1,2,#N/A;#N/A,#N/A,#N/A}");
        assert_eq!(arr("EXPAND({1,2},2,,0)"), "{1,2;0,0}");
        assert_eq!(err("EXPAND({1,2;3,4},1)"), CellError::Value);
        assert_eq!(arr("VSTACK({1,2},{3,4},{5})"), "{1,2;3,4;5,#N/A}");
        assert_eq!(arr("HSTACK({1;2},{3;4},5)"), "{1,3,5;2,4,#N/A}");
        assert_eq!(arr("TOCOL({1,2;3,4})"), "{1;2;3;4}");
        assert_eq!(arr("TOCOL({1,2;3,4},,TRUE)"), "{1;3;2;4}");
        assert_eq!(arr("TOROW({1,#N/A;3,4},2)"), "{1,3,4}");
        assert_eq!(arr("WRAPROWS({1,2,3,4,5},2)"), "{1,2;3,4;5,#N/A}");
        assert_eq!(arr("WRAPCOLS({1,2,3,4,5},2,0)"), "{1,3,5;2,4,0}");
        assert_eq!(err("WRAPROWS({1,2;3,4},2)"), CellError::Value);
        assert_eq!(err("WRAPROWS({1,2},0)"), CellError::Num);
        assert_eq!(arr("TRANSPOSE({1,2,3;4,5,6})"), "{1,4;2,5;3,6}");
    }

    #[test]
    fn matrices_and_lookup() {
        assert_eq!(arr("MMULT({1,3;7,2},{2,0;0,2})"), "{2,6;14,4}");
        assert_eq!(err("MMULT({1,2},{1,2})"), CellError::Value);
        assert_eq!(arr("MINVERSE({4,-1;2,0})"), "{0,0.5;-1,2}");
        assert_eq!(err("MINVERSE({1,2;2,4})"), CellError::Num);
        assert_eq!(num("MDETERM({1,3,8,5;1,3,6,1;1,1,1,0;7,3,10,2})"), 88.0);
        assert_eq!(num("MDETERM({3,6;1,1})"), -3.0);
        assert_eq!(err("MDETERM({1,2})"), CellError::Value);
        assert_eq!(arr("MUNIT(2)"), "{1,0;0,1}");
        assert_eq!(num("LOOKUP(4.19,{4.14,4.19,5.17,5.77,6.39},{1,2,3,4,5})"), 2.0);
        assert_eq!(num("LOOKUP(5,{4.14,4.19,5.17,5.77,6.39},{1,2,3,4,5})"), 2.0);
        assert_eq!(num("LOOKUP(7.66,{4.14,4.19,5.17,5.77,6.39},{1,2,3,4,5})"), 5.0);
        assert_eq!(err("LOOKUP(0,{4.14,4.19},{1,2})"), CellError::NA);
        assert_eq!(num("LOOKUP(\"c\",{\"a\",\"b\",\"c\",\"d\";1,2,3,4})"), 3.0);
        assert_eq!(num("LOOKUP(\"bump\",{\"a\",1;\"b\",2;\"c\",3})"), 2.0);
    }
}
