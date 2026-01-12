//! Evaluating an expression tree against the workbook, with Excel's rules for
//! turning one kind of value into another.

use std::cmp::Ordering;
use std::rc::Rc;

use super::parser::{BinOp, Expr};
use crate::addr::{CellRef, Range};
use crate::input;
use crate::sheet::Sheet;
use crate::value::{CellError, Value, round15};

/// A rectangle of values: an array constant, or the result of an operation
/// over a range.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Array {
    pub rows: usize,
    pub cols: usize,
    /// Row-major.
    pub data: Vec<Value>,
}

impl Array {
    pub fn get(&self, r: usize, c: usize) -> &Value {
        const NA: Value = Value::Error(CellError::NA);
        // A single row or column stretches across the other dimension, the
        // way Excel broadcasts in array arithmetic.
        let r = if self.rows == 1 { 0 } else { r };
        let c = if self.cols == 1 { 0 } else { c };
        if r >= self.rows || c >= self.cols {
            return &NA;
        }
        &self.data[r * self.cols + c]
    }
}

/// What an expression evaluates to before it is forced into a single value.
#[derive(Clone, Debug)]
pub(crate) enum V {
    Val(Value),
    Ref(usize, Range),
    Arr(Rc<Array>),
}

impl V {
    pub fn err(e: CellError) -> V {
        V::Val(Value::Error(e))
    }

    pub fn num(n: f64) -> V {
        V::Val(Value::num(n))
    }
}

impl From<Value> for V {
    fn from(v: Value) -> Self {
        V::Val(v)
    }
}

impl From<Result<Value, CellError>> for V {
    fn from(r: Result<Value, CellError>) -> Self {
        V::Val(r.unwrap_or_else(Value::Error))
    }
}

impl From<Result<f64, CellError>> for V {
    fn from(r: Result<f64, CellError>) -> Self {
        match r {
            Ok(n) => V::num(n),
            Err(e) => V::err(e),
        }
    }
}

/// A range or array read position by position.
#[derive(Clone, Debug)]
pub(crate) enum Grid {
    Ref(usize, Range),
    Arr(Rc<Array>),
}

impl Grid {
    pub fn rows(&self) -> usize {
        match self {
            Grid::Ref(_, r) => r.rows() as usize,
            Grid::Arr(a) => a.rows,
        }
    }

    pub fn cols(&self) -> usize {
        match self {
            Grid::Ref(_, r) => r.cols() as usize,
            Grid::Arr(a) => a.cols,
        }
    }

    pub fn get(&self, sheets: &[Sheet], r: usize, c: usize) -> Value {
        match self {
            Grid::Ref(s, range) => {
                if r >= range.rows() as usize || c >= range.cols() as usize {
                    return Value::Error(CellError::NA);
                }
                sheets[*s].value(CellRef::new(range.start.row + r as u32, range.start.col + c as u32)).clone()
            }
            Grid::Arr(a) => a.get(r, c).clone(),
        }
    }

    /// A sub-rectangle, kept as a reference when it is one.
    pub fn sub(&self, r0: usize, c0: usize, rows: usize, cols: usize) -> V {
        match self {
            Grid::Ref(s, range) => {
                let start = CellRef::new(range.start.row + r0 as u32, range.start.col + c0 as u32);
                let end = CellRef::new(start.row + rows as u32 - 1, start.col + cols as u32 - 1);
                V::Ref(*s, Range::new(start, end))
            }
            Grid::Arr(a) => {
                let mut data = Vec::with_capacity(rows * cols);
                for r in r0..r0 + rows {
                    for c in c0..c0 + cols {
                        data.push(a.get(r, c).clone());
                    }
                }
                if rows * cols == 1 {
                    return V::Val(data.pop().unwrap_or_default());
                }
                V::Arr(Rc::new(Array { rows, cols, data }))
            }
        }
    }
}

/// Everything a formula can see while it runs.
pub(crate) struct Ctx<'a> {
    pub sheets: &'a [Sheet],
    pub sheet: usize,
    pub cell: CellRef,
    pub date1904: bool,
    /// The serial for NOW(), fixed for one recalculation.
    pub now: f64,
    pub rng: &'a mut u64,
}

impl Ctx<'_> {
    /// Evaluate a whole formula to the value its cell holds.
    pub fn eval_top(&mut self, e: &Expr) -> Value {
        let v = self.eval(e);
        let v = self.scalar(v);
        match v {
            Value::Empty => Value::Number(0.0),
            Value::Number(n) => Value::num(n),
            other => other,
        }
    }

    pub fn eval(&mut self, e: &Expr) -> V {
        match e {
            Expr::Num(n) => V::Val(Value::Number(*n)),
            Expr::Str(s) => V::Val(Value::Text(s.to_string())),
            Expr::Bool(b) => V::Val(Value::Bool(*b)),
            Expr::Err(e) => V::err(*e),
            Expr::Missing => V::Val(Value::Empty),
            Expr::Ref(s, r) => {
                if *s >= self.sheets.len() {
                    V::err(CellError::Ref)
                } else {
                    V::Ref(*s, *r)
                }
            }
            Expr::Array(a) => V::Arr(a.clone()),
            Expr::Neg(x) => {
                let v = self.eval(x);
                self.map(v, |v| to_num(&v).map(|n| Value::Number(-n)).unwrap_or_else(Value::Error))
            }
            Expr::Pct(x) => {
                let v = self.eval(x);
                self.map(v, |v| to_num(&v).map(|n| Value::Number(n / 100.0)).unwrap_or_else(Value::Error))
            }
            Expr::Bin(BinOp::Range, a, b) => {
                let (a, b) = (self.eval(a), self.eval(b));
                match (a, b) {
                    (V::Ref(s1, r1), V::Ref(s2, r2)) if s1 == s2 => V::Ref(s1, r1.union(&r2)),
                    (V::Val(Value::Error(e)), _) | (_, V::Val(Value::Error(e))) => V::err(e),
                    _ => V::err(CellError::Value),
                }
            }
            Expr::Bin(op, a, b) => {
                let (a, b) = (self.eval(a), self.eval(b));
                self.binary(*op, a, b)
            }
            Expr::Call(f, args) => f(self, args),
        }
    }

    fn is_multi(&self, v: &V) -> bool {
        match v {
            V::Ref(_, r) => r.area() > 1,
            V::Arr(a) => a.rows * a.cols > 1,
            V::Val(_) => false,
        }
    }

    /// Apply a function to every element of a range or array, or to a value.
    pub fn map(&mut self, v: V, f: impl Fn(Value) -> Value) -> V {
        if self.is_multi(&v) {
            let a = self.materialize(v);
            V::Arr(Rc::new(Array { rows: a.rows, cols: a.cols, data: a.data.iter().cloned().map(f).collect() }))
        } else {
            let s = self.scalar(v);
            V::Val(f(s))
        }
    }

    fn binary(&mut self, op: BinOp, a: V, b: V) -> V {
        if self.is_multi(&a) || self.is_multi(&b) {
            let (x, y) = (self.materialize(a), self.materialize(b));
            let rows = x.rows.max(y.rows);
            let cols = x.cols.max(y.cols);
            let mut data = Vec::with_capacity(rows * cols);
            for r in 0..rows {
                for c in 0..cols {
                    data.push(scalar_op(op, x.get(r, c), y.get(r, c)));
                }
            }
            return V::Arr(Rc::new(Array { rows, cols, data }));
        }
        let (x, y) = (self.scalar(a), self.scalar(b));
        V::Val(scalar_op(op, &x, &y))
    }

    /// A whole-column or whole-row reference cut down to the part of the
    /// sheet that has cells, so A:A does not become a million values.
    pub fn clip(&self, s: usize, r: Range) -> Range {
        if !(r.is_whole_cols() || r.is_whole_rows()) {
            return r;
        }
        let Some(used) = self.sheets.get(s).and_then(Sheet::used_range) else {
            return Range::cell(r.start);
        };
        let end_row = r.end.row.min(used.end.row).max(r.start.row);
        let end_col = r.end.col.min(used.end.col).max(r.start.col);
        Range::new(r.start, CellRef::new(end_row, end_col))
    }

    /// A range or array as a dense array (a value becomes 1x1).
    pub fn materialize(&mut self, v: V) -> Rc<Array> {
        match v {
            V::Arr(a) => a,
            V::Val(x) => Rc::new(Array { rows: 1, cols: 1, data: vec![x] }),
            V::Ref(s, r) => {
                let r = self.clip(s, r);
                let (rows, cols) = (r.rows() as usize, r.cols() as usize);
                let mut data = vec![Value::Empty; rows * cols];
                for (c, cell) in self.sheets[s].cells_in_columns(r) {
                    data[(c.row - r.start.row) as usize * cols + (c.col - r.start.col) as usize] = cell.value.clone();
                }
                Rc::new(Array { rows, cols, data })
            }
        }
    }

    /// Force a result into one value. A multi-cell reference yields the cell
    /// in the formula's own row or column (implicit intersection), an array
    /// its first element.
    pub fn scalar(&self, v: V) -> Value {
        match v {
            V::Val(v) => v,
            V::Arr(a) => a.data.first().cloned().unwrap_or_default(),
            V::Ref(s, r) => {
                let sheet = &self.sheets[s];
                if r.area() == 1 {
                    return sheet.value(r.start).clone();
                }
                if r.cols() == 1 && r.start.row <= self.cell.row && self.cell.row <= r.end.row {
                    return sheet.value(CellRef::new(self.cell.row, r.start.col)).clone();
                }
                if r.rows() == 1 && r.start.col <= self.cell.col && self.cell.col <= r.end.col {
                    return sheet.value(CellRef::new(r.start.row, self.cell.col)).clone();
                }
                Value::Error(CellError::Value)
            }
        }
    }

    pub fn value(&mut self, e: &Expr) -> Value {
        let v = self.eval(e);
        self.scalar(v)
    }

    pub fn num(&mut self, e: &Expr) -> Result<f64, CellError> {
        let v = self.value(e);
        to_num(&v)
    }

    /// An optional numeric argument; missing or left out gives the default.
    pub fn num_or(&mut self, args: &[Expr], i: usize, default: f64) -> Result<f64, CellError> {
        match args.get(i) {
            None | Some(Expr::Missing) => Ok(default),
            Some(e) => self.num(e),
        }
    }

    pub fn text(&mut self, e: &Expr) -> Result<String, CellError> {
        let v = self.value(e);
        to_text(&v)
    }

    pub fn boolean(&mut self, e: &Expr) -> Result<bool, CellError> {
        let v = self.value(e);
        to_bool(&v)
    }

    /// An argument read position by position.
    pub fn grid(&mut self, e: &Expr) -> Result<Grid, CellError> {
        match self.eval(e) {
            V::Ref(s, r) => Ok(Grid::Ref(s, self.clip(s, r))),
            V::Arr(a) => Ok(Grid::Arr(a)),
            V::Val(Value::Error(e)) => Err(e),
            V::Val(v) => Ok(Grid::Arr(Rc::new(Array { rows: 1, cols: 1, data: vec![v] }))),
        }
    }

    /// Visit every number the SUM family counts: in a range or array only
    /// real numbers (text and TRUE/FALSE are skipped), typed directly as an
    /// argument also TRUE/FALSE and numeric text. Errors stop everything.
    pub fn numbers(&mut self, args: &[Expr], f: &mut dyn FnMut(f64)) -> Result<(), CellError> {
        for a in args {
            match self.eval(a) {
                V::Ref(s, r) => {
                    for (_, cell) in self.sheets[s].cells_in_columns(r) {
                        match &cell.value {
                            Value::Number(n) => f(*n),
                            Value::Error(e) => return Err(*e),
                            _ => {}
                        }
                    }
                }
                V::Arr(arr) => {
                    for v in &arr.data {
                        match v {
                            Value::Number(n) => f(*n),
                            Value::Error(e) => return Err(*e),
                            _ => {}
                        }
                    }
                }
                V::Val(v) => match v {
                    Value::Empty if !matches!(a, Expr::Missing) => {}
                    other => f(to_num(&other)?),
                },
            }
        }
        Ok(())
    }

    /// Every value in the arguments, flattened, cells absent from a range
    /// skipped. `direct` tells whether the value was typed as an argument.
    pub fn each_value(&mut self, args: &[Expr], f: &mut dyn FnMut(&Value, bool) -> Result<(), CellError>) -> Result<(), CellError> {
        for a in args {
            match self.eval(a) {
                V::Ref(s, r) => {
                    for (_, cell) in self.sheets[s].cells_in_columns(r) {
                        f(&cell.value, false)?;
                    }
                }
                V::Arr(arr) => {
                    for v in &arr.data {
                        f(v, false)?;
                    }
                }
                V::Val(v) => f(&v, true)?,
            }
        }
        Ok(())
    }

    /// The next pseudo-random number in [0, 1).
    pub fn random(&mut self) -> f64 {
        // xorshift64*, plenty for RAND and nothing that needs to be secret.
        let mut x = *self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        *self.rng = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A value as a number, the way arithmetic sees it.
pub(crate) fn to_num(v: &Value) -> Result<f64, CellError> {
    match v {
        Value::Number(n) => Ok(*n),
        Value::Bool(b) => Ok(*b as u8 as f64),
        Value::Empty => Ok(0.0),
        Value::Text(t) => input::text_to_number(t).ok_or(CellError::Value),
        Value::Error(e) => Err(*e),
    }
}

/// A value as text, the way `&` sees it: numbers to 15 significant digits.
pub(crate) fn to_text(v: &Value) -> Result<String, CellError> {
    match v {
        Value::Number(n) => Ok(number_text(*n)),
        Value::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.into()),
        Value::Empty => Ok(String::new()),
        Value::Text(t) => Ok(t.clone()),
        Value::Error(e) => Err(*e),
    }
}

pub(crate) fn to_bool(v: &Value) -> Result<bool, CellError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(*n != 0.0),
        Value::Empty => Ok(false),
        Value::Text(t) => {
            if t.eq_ignore_ascii_case("true") {
                Ok(true)
            } else if t.eq_ignore_ascii_case("false") {
                Ok(false)
            } else {
                Err(CellError::Value)
            }
        }
        Value::Error(e) => Err(*e),
    }
}

/// A number as text with up to 15 significant digits, as Excel converts
/// numbers in `&`, CONCAT and the formula bar.
pub(crate) fn number_text(n: f64) -> String {
    let n = round15(n);
    if n == 0.0 {
        return "0".into();
    }
    let e = n.abs().log10().floor() as i32;
    if !(-10..21).contains(&e) {
        let s = format!("{:.14e}", n);
        let (m, ex) = s.split_once('e').unwrap_or((&s, "0"));
        let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
        let ex: i32 = ex.parse().unwrap_or(0);
        return format!("{m}E{}{:02}", if ex < 0 { '-' } else { '+' }, ex.abs());
    }
    format!("{n}")
}

/// Ordering between two values as Excel's comparison operators see it:
/// numbers before text before TRUE/FALSE, text without regard to case, and an
/// empty cell taking the type of what it is compared with.
pub(crate) fn compare(a: &Value, b: &Value) -> Ordering {
    fn rank(v: &Value) -> u8 {
        match v {
            Value::Number(_) | Value::Empty => 0,
            Value::Text(_) => 1,
            Value::Bool(_) => 2,
            Value::Error(_) => 3,
        }
    }
    let (a, b) = match (a, b) {
        (Value::Empty, Value::Text(_)) => (&Value::Text(String::new()), b),
        (Value::Text(_), Value::Empty) => (a, &Value::Text(String::new())),
        (Value::Empty, Value::Bool(_)) => (&Value::Bool(false), b),
        (Value::Bool(_), Value::Empty) => (a, &Value::Bool(false)),
        _ => (a, b),
    };
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => round15(*x).partial_cmp(&round15(*y)).unwrap_or(Ordering::Equal),
        (Value::Empty, Value::Number(y)) => 0f64.partial_cmp(&round15(*y)).unwrap_or(Ordering::Equal),
        (Value::Number(x), Value::Empty) => round15(*x).partial_cmp(&0.0).unwrap_or(Ordering::Equal),
        (Value::Empty, Value::Empty) => Ordering::Equal,
        (Value::Text(x), Value::Text(y)) => cmp_text(x, y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => rank(a).cmp(&rank(b)),
    }
}

/// Case-insensitive text order.
pub(crate) fn cmp_text(a: &str, b: &str) -> Ordering {
    let la = a.to_lowercase();
    let lb = b.to_lowercase();
    la.cmp(&lb)
}

fn scalar_op(op: BinOp, x: &Value, y: &Value) -> Value {
    if let Value::Error(e) = x {
        return Value::Error(*e);
    }
    if let Value::Error(e) = y {
        return Value::Error(*e);
    }
    let arith = |f: &dyn Fn(f64, f64) -> Value| match (to_num(x), to_num(y)) {
        (Ok(a), Ok(b)) => f(a, b),
        (Err(e), _) | (_, Err(e)) => Value::Error(e),
    };
    match op {
        BinOp::Add => arith(&|a, b| Value::num(a + b)),
        BinOp::Sub => arith(&|a, b| Value::num(a - b)),
        BinOp::Mul => arith(&|a, b| Value::num(a * b)),
        BinOp::Div => arith(&|a, b| if b == 0.0 { Value::Error(CellError::Div0) } else { Value::num(a / b) }),
        BinOp::Pow => arith(&power),
        BinOp::Concat => match (to_text(x), to_text(y)) {
            (Ok(a), Ok(b)) => Value::Text(a + &b),
            (Err(e), _) | (_, Err(e)) => Value::Error(e),
        },
        BinOp::Eq => Value::Bool(compare(x, y) == Ordering::Equal),
        BinOp::Ne => Value::Bool(compare(x, y) != Ordering::Equal),
        BinOp::Lt => Value::Bool(compare(x, y) == Ordering::Less),
        BinOp::Le => Value::Bool(compare(x, y) != Ordering::Greater),
        BinOp::Gt => Value::Bool(compare(x, y) == Ordering::Greater),
        BinOp::Ge => Value::Bool(compare(x, y) != Ordering::Less),
        BinOp::Range => Value::Error(CellError::Value),
    }
}

/// `^` and POWER: 0^0 and a negative base to a fractional power are #NUM!,
/// 0 to a negative power is #DIV/0!.
pub(crate) fn power(a: f64, b: f64) -> Value {
    if a == 0.0 && b == 0.0 {
        return Value::Error(CellError::Num);
    }
    if a == 0.0 && b < 0.0 {
        return Value::Error(CellError::Div0);
    }
    if a < 0.0 && b.fract() != 0.0 {
        // An odd root of a negative number is real: (-8)^(1/3) is -2.
        let inv = 1.0 / b;
        if (inv.round() - inv).abs() < 1e-9 && inv.round() as i64 % 2 != 0 {
            return Value::num(-(-a).powf(b));
        }
        return Value::Error(CellError::Num);
    }
    Value::num(a.powf(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coercion_and_comparison() {
        assert_eq!(to_num(&Value::Text(" 3 ".into())), Ok(3.0));
        assert_eq!(to_num(&Value::Text("abc".into())), Err(CellError::Value));
        assert_eq!(to_num(&Value::Bool(true)), Ok(1.0));
        assert_eq!(number_text(1.0 / 3.0), "0.333333333333333");
        assert_eq!(number_text(1e21), "1E+21");
        assert_eq!(number_text(-2.5), "-2.5");
        assert_eq!(compare(&Value::Number(1.0), &Value::Text("a".into())), Ordering::Less);
        assert_eq!(compare(&Value::Text("B".into()), &Value::Text("a".into())), Ordering::Greater);
        assert_eq!(compare(&Value::Text("A".into()), &Value::Text("a".into())), Ordering::Equal);
        assert_eq!(compare(&Value::Bool(false), &Value::Text("z".into())), Ordering::Greater);
        assert_eq!(compare(&Value::Empty, &Value::Text(String::new())), Ordering::Equal);
        assert_eq!(compare(&Value::Number(0.1 + 0.2), &Value::Number(0.3)), Ordering::Equal);
        assert_eq!(power(-8.0, 1.0 / 3.0), Value::Number(-2.0));
        assert_eq!(power(0.0, 0.0), Value::Error(CellError::Num));
    }
}
