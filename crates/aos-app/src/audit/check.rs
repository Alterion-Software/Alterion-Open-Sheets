//! Error Checking: the rules behind the green triangle in a cell's corner
//! and the menu that offers to put it right.
//!
//! The rules Excel has on by default that need nothing but the cells:
//! a formula that results in an error, a number stored as text, a formula
//! unlike the ones on both sides of it, and a formula whose range stops
//! short of more numbers.

use aos_core::{Book, CellRef, Range, Value};

use crate::autocomplete::syntax::{Kind, lex, relative_key, shift, widen};

/// What is wrong with a cell, and what would put it right.
#[derive(Debug, Clone, PartialEq)]
pub enum Issue {
    /// The formula results in an error.
    ErrorValue(String),
    /// Text that reads as a number; the fix is the number.
    NumberAsText(String),
    /// The formula differs from those on both sides; the fix is theirs,
    /// moved here, and `from` says which side it was taken from.
    Inconsistent { fix: String, from: &'static str },
    /// A range in the formula stops just short of more numbers; the fix
    /// takes them in.
    OmitsAdjacent { fix: String },
}

impl Issue {
    /// The heading of the menu, Excel's words.
    pub fn title(&self) -> String {
        match self {
            Issue::ErrorValue(e) => format!("Error in Value ({e})"),
            Issue::NumberAsText(_) => "Number Stored as Text".into(),
            Issue::Inconsistent { .. } => "Inconsistent Formula".into(),
            Issue::OmitsAdjacent { .. } => "Formula Omits Adjacent Cells".into(),
        }
    }

    /// The fix's command and what it writes into the cell, if it has one.
    pub fn fix(&self) -> Option<(String, String)> {
        match self {
            Issue::ErrorValue(_) => None,
            Issue::NumberAsText(n) => Some(("Convert to Number".into(), n.clone())),
            Issue::Inconsistent { fix, from } => Some((format!("Copy Formula from {from}"), fix.clone())),
            Issue::OmitsAdjacent { fix } => Some(("Update Formula to Include Cells".into(), fix.clone())),
        }
    }
}

fn formula(book: &Book, sheet: usize, c: CellRef) -> Option<String> {
    book.sheets().get(sheet)?.get(c)?.formula.as_ref().map(|f| format!("={f}"))
}

/// What is wrong with one cell, if anything.
pub fn check(book: &Book, sheet: usize, c: CellRef) -> Option<Issue> {
    let Some(text) = formula(book, sheet, c) else {
        return match book.value(sheet, c) {
            Value::Text(t) => {
                let trimmed = t.trim();
                (!trimmed.is_empty() && trimmed.parse::<f64>().is_ok_and(f64::is_finite))
                    .then(|| Issue::NumberAsText(trimmed.to_string()))
            }
            _ => None,
        };
    };
    if let Value::Error(e) = book.value(sheet, c) {
        return Some(Issue::ErrorValue(e.as_str().to_string()));
    }
    inconsistent(book, sheet, c, &text).or_else(|| omits_adjacent(book, sheet, c, &text))
}

/// Unlike both neighbours on one axis, which agree with each other.
fn inconsistent(book: &Book, sheet: usize, c: CellRef, text: &str) -> Option<Issue> {
    let own = relative_key(text, c);
    let pairs = [((0, -1), (0, 1), "Left"), ((-1, 0), (1, 0), "Above")];
    pairs.into_iter().find_map(|(before, after, from)| {
        let a = c.offset(before.0, before.1)?;
        let b = c.offset(after.0, after.1)?;
        let (fa, fb) = (formula(book, sheet, a)?, formula(book, sheet, b)?);
        let key = relative_key(&fa, a);
        (key == relative_key(&fb, b) && key != own).then(|| Issue::Inconsistent {
            fix: shift(&fa, i64::from(c.row) - i64::from(a.row), i64::from(c.col) - i64::from(a.col)),
            from,
        })
    })
}

/// A row or column range whose next cell along holds a number.
fn omits_adjacent(book: &Book, sheet: usize, c: CellRef, text: &str) -> Option<Issue> {
    let is_number = |at: CellRef| at != c && matches!(book.value(sheet, at), Value::Number(_));
    for tok in lex(text).into_iter().filter(|t| t.kind == Kind::Ref) {
        let written = &text[tok.span.clone()];
        if written.contains('!') {
            continue;
        }
        let Some(range) = Range::parse(&written.replace('$', "")) else { continue };
        if range.area() < 2 || range.is_whole_cols() || range.is_whole_rows() {
            continue;
        }
        let (dr, dc) = match (range.rows(), range.cols()) {
            (_, 1) => (1, 0),
            (1, _) => (0, 1),
            _ => continue,
        };
        // Grow the range over the run of numbers that carries on from it.
        let mut end = range.end;
        while let Some(next) = end.offset(dr, dc).filter(|&n| is_number(n)) {
            end = next;
        }
        let mut start = range.start;
        while let Some(prev) = start.offset(-dr, -dc).filter(|&p| is_number(p)) {
            start = prev;
        }
        if start != range.start || end != range.end {
            let fix = widen(text, tok.span, Range::new(start, end))?;
            return Some(Issue::OmitsAdjacent { fix });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(a1: &str) -> CellRef {
        CellRef::parse(a1).unwrap()
    }

    fn book(cells: &[(&str, &str)]) -> Book {
        let mut b = Book::new();
        for (c, v) in cells {
            b.set_input(0, at(c), v).unwrap();
        }
        b
    }

    #[test]
    fn a_number_kept_as_text_is_offered_as_a_number() {
        let b = book(&[("A1", "'42"), ("A2", "hello"), ("A3", "42")]);
        assert_eq!(check(&b, 0, at("A1")), Some(Issue::NumberAsText("42".into())));
        assert_eq!(check(&b, 0, at("A2")), None);
        assert_eq!(check(&b, 0, at("A3")), None);
    }

    #[test]
    fn a_formula_unlike_its_neighbours_is_flagged() {
        let b = book(&[
            ("A1", "1"), ("A2", "2"), ("A3", "3"),
            ("B1", "=A1*2"), ("B2", "=A2*3"), ("B3", "=A3*2"),
        ]);
        assert_eq!(check(&b, 0, at("B2")), Some(Issue::Inconsistent { fix: "=A2*2".into(), from: "Above" }));
        assert_eq!(check(&b, 0, at("B1")), None, "only one neighbour");
        assert_eq!(check(&b, 0, at("B3")), None);
    }

    #[test]
    fn a_range_that_stops_short_of_numbers_is_flagged() {
        let b = book(&[("A1", "1"), ("A2", "2"), ("A3", "3"), ("A5", "=SUM(A1:A2)"), ("C1", "=SUM(A1:A3)")]);
        assert_eq!(check(&b, 0, at("A5")), Some(Issue::OmitsAdjacent { fix: "=SUM(A1:A3)".into() }));
        assert_eq!(check(&b, 0, at("C1")), None);
        let b = book(&[("A1", "1"), ("A2", "2"), ("A3", "=SUM(A1:A2)")]);
        assert_eq!(check(&b, 0, at("A3")), None, "the formula's own cell is not more data");
    }

    #[test]
    fn an_error_result_is_flagged_without_a_fix() {
        let b = book(&[("A1", "=1/0")]);
        let issue = check(&b, 0, at("A1")).unwrap();
        assert_eq!(issue.title(), "Error in Value (#DIV/0!)");
        assert!(issue.fix().is_none());
    }
}
