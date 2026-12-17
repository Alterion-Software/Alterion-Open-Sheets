//! Data > What-If Analysis > Goal Seek: find the input that makes a
//! formula give a wanted result.

use crate::addr::CellRef;
use crate::book::Book;
use crate::value::Value;

/// What Goal Seek found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seek {
    /// The input it left in the changing cell.
    pub input: f64,
    /// What the formula gives with it.
    pub result: f64,
    /// Whether the result is within the tolerance of the target.
    pub found: bool,
}

impl Book {
    /// Change the number in `changing` until the formula in `set` gives
    /// `target`, as one undo step, the way Excel's Goal Seek does: at most
    /// 100 tries, stopping within 0.001. The changing cell must hold a
    /// number (or nothing) and `set` a formula that depends on it.
    pub fn goal_seek(&mut self, sheet: usize, set: CellRef, target: f64, changing: CellRef) -> Result<Seek, String> {
        if self.sheet(sheet).get(set).and_then(|c| c.formula.as_ref()).is_none() {
            return Err("The cell to set must hold a formula.".into());
        }
        if let Some(c) = self.sheet(sheet).get(changing) {
            if c.formula.is_some() {
                return Err("The cell to change must hold a value, not a formula.".into());
            }
            if !matches!(c.value, Value::Number(_) | Value::Empty) {
                return Err("The cell to change must hold a number.".into());
            }
        }
        let start = match self.value(sheet, changing) {
            Value::Number(n) => *n,
            _ => 0.0,
        };
        const TOLERANCE: f64 = 0.001;
        const TRIES: usize = 100;
        self.transaction(|b| {
            let f = |b: &mut Book, x: f64| -> Option<f64> {
                let mut cell = b.cell_or_blank(sheet, changing);
                cell.value = Value::Number(x);
                b.edit_cells(sheet, vec![(changing, Some(cell))]);
                match b.value(sheet, set) {
                    Value::Number(n) if n.is_finite() => Some(n - target),
                    _ => None,
                }
            };
            let mut x0 = start;
            let Some(mut y0) = f(b, x0) else {
                f(b, start);
                return Err("The formula does not give a number.".into());
            };
            let mut best = (x0, y0);
            let mut x1 = if x0 == 0.0 { 1.0 } else { x0 * 1.01 + 0.01 };
            for _ in 0..TRIES {
                if y0.abs() <= TOLERANCE {
                    break;
                }
                let Some(y1) = f(b, x1) else {
                    // Out of the formula's domain: step back halfway.
                    x1 = (x0 + x1) / 2.0;
                    continue;
                };
                if y1.abs() < best.1.abs() {
                    best = (x1, y1);
                }
                if y1.abs() <= TOLERANCE {
                    break;
                }
                let slope = (y1 - y0) / (x1 - x0);
                let next = if slope.is_finite() && slope != 0.0 { x1 - y1 / slope } else { x1 * 2.0 + 1.0 };
                (x0, y0, x1) = (x1, y1, next);
                if !x1.is_finite() {
                    break;
                }
            }
            let y = f(b, best.0).unwrap_or(best.1);
            Ok(Seek { input: best.0, result: y + target, found: y.abs() <= TOLERANCE })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(a1: &str) -> CellRef {
        CellRef::parse(a1).unwrap()
    }

    #[test]
    fn finds_the_input_for_a_payment() {
        let mut b = Book::new();
        b.set_input(0, at("A1"), "10").unwrap();
        b.set_input(0, at("B1"), "=A1*A1+3").unwrap();
        let s = b.goal_seek(0, at("B1"), 28.0, at("A1")).unwrap();
        assert!(s.found);
        assert!((s.input - 5.0).abs() < 0.001, "{s:?}");
        assert!((b.value(0, at("A1")).clone() == Value::Number(s.input)));
        b.undo();
        assert_eq!(*b.value(0, at("A1")), Value::Number(10.0), "one undo step");
    }

    #[test]
    fn refuses_what_it_cannot_change() {
        let mut b = Book::new();
        b.set_input(0, at("A1"), "=1").unwrap();
        b.set_input(0, at("B1"), "=A1*2").unwrap();
        assert!(b.goal_seek(0, at("B1"), 4.0, at("A1")).is_err());
        assert!(b.goal_seek(0, at("C1"), 4.0, at("D1")).is_err());
        // No input reaches the target: the closest is left.
        b.set_input(0, at("A2"), "1").unwrap();
        b.set_input(0, at("B2"), "=A2*A2").unwrap();
        let s = b.goal_seek(0, at("B2"), -4.0, at("A2")).unwrap();
        assert!(!s.found);
    }
}
