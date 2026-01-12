//! What a formula reads and what reads a cell: the sets behind Trace
//! Precedents and Trace Dependents.
//!
//! Read from the formula text with the same lexer the editor uses, so a
//! reference through a defined name or a table counts as the ranges they
//! stand for.

use aos_core::{Book, CellRef, Range};

use crate::autocomplete::syntax::{Kind, lex};

/// A range one formula reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub sheet: usize,
    pub range: Range,
}

/// The ranges the formula in a cell reads, in the order it names them.
/// Nothing for a cell without a formula.
pub fn precedents(book: &Book, sheet: usize, cell: CellRef) -> Vec<Source> {
    let Some(formula) = book.sheets().get(sheet).and_then(|s| s.get(cell)).and_then(|c| c.formula.clone()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    read(book, sheet, &formula, 0, &mut out);
    out.dedup();
    out
}

/// The ranges formula source (without `=`) on `sheet` names. `depth` stops
/// a name that refers to itself.
fn read(book: &Book, sheet: usize, src: &str, depth: u8, out: &mut Vec<Source>) {
    for (_, named, range) in aos_core::formula::references(src) {
        let on = match named {
            Some(name) => match book.sheet_index(&name) {
                Some(i) => i,
                None => continue,
            },
            None => sheet,
        };
        out.push(Source { sheet: on, range });
    }
    if depth > 8 {
        return;
    }
    let text = format!("={src}");
    for tok in lex(&text) {
        let word = &text[tok.span.clone()];
        match tok.kind {
            Kind::Name => {
                let found = book
                    .names()
                    .iter()
                    .filter(|n| n.name.eq_ignore_ascii_case(word))
                    .min_by_key(|n| if n.scope == Some(sheet) { 0 } else if n.scope.is_none() { 1 } else { 2 })
                    .filter(|n| n.scope.is_none_or(|scope| scope == sheet));
                if let Some(name) = found {
                    read(book, sheet, &name.refers_to, depth + 1, out);
                }
            }
            Kind::Structured => {
                let table_name = word.split('[').next().unwrap_or(word);
                if let Some(source) = table_source(book, table_name, word) {
                    out.push(source);
                }
            }
            _ => {}
        }
    }
}

/// The cells a structured reference reads: one column's data when it names
/// a single column, otherwise the table's data.
fn table_source(book: &Book, table_name: &str, written: &str) -> Option<Source> {
    book.sheets().iter().enumerate().find_map(|(sheet, s)| {
        let table = s.tables.tables.iter().find(|t| t.name.eq_ignore_ascii_case(table_name))?;
        let data = table.data_range();
        let inner = written[table_name.len()..].trim_start_matches('[').trim_end_matches(']');
        let column = table.columns.iter().position(|c| c.name.eq_ignore_ascii_case(inner));
        let range = match column {
            Some(i) => {
                let col = data.start.col + i as u32;
                Range::new(CellRef::new(data.start.row, col), CellRef::new(data.end.row, col))
            }
            None => data,
        };
        Some(Source { sheet, range })
    })
}

/// Every formula cell that reads `cell`, sheets in order and each by rows.
pub fn dependents(book: &Book, sheet: usize, cell: CellRef) -> Vec<(usize, CellRef)> {
    let mut out = Vec::new();
    for (i, s) in book.sheets().iter().enumerate() {
        let mut here: Vec<CellRef> = s
            .all_cells()
            .filter(|(_, c)| c.formula.is_some())
            .map(|(c, _)| c)
            .filter(|&c| precedents(book, i, c).iter().any(|p| p.sheet == sheet && p.range.contains(cell)))
            .collect();
        here.sort_by_key(|c| (c.row, c.col));
        out.extend(here.into_iter().map(|c| (i, c)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(a1: &str) -> CellRef {
        CellRef::parse(a1).unwrap()
    }

    fn book() -> Book {
        let mut b = Book::new();
        b.set_input(0, at("A1"), "1").unwrap();
        b.set_input(0, at("A2"), "2").unwrap();
        b.set_input(0, at("B1"), "=A1+A2").unwrap();
        b.set_input(0, at("C1"), "=SUM(A1:A2)*B1").unwrap();
        b.define_name("Rate", "Sheet1!$D$1").unwrap();
        b.set_input(0, at("C2"), "=B1*Rate").unwrap();
        b
    }

    #[test]
    fn precedents_are_what_the_formula_names() {
        let b = book();
        let ranges = |c: &str| precedents(&b, 0, at(c)).into_iter().map(|s| s.range.a1()).collect::<Vec<_>>();
        assert_eq!(ranges("B1"), vec!["A1", "A2"]);
        assert_eq!(ranges("C1"), vec!["A1:A2", "B1"]);
        assert_eq!(ranges("C2"), vec!["B1", "D1"], "through the defined name");
        assert!(ranges("A1").is_empty(), "a constant reads nothing");
    }

    #[test]
    fn dependents_are_what_reads_the_cell() {
        let b = book();
        let cells = |c: &str| dependents(&b, 0, at(c)).into_iter().map(|(_, c)| c.a1()).collect::<Vec<_>>();
        assert_eq!(cells("A1"), vec!["B1", "C1"]);
        assert_eq!(cells("A2"), vec!["B1", "C1"], "inside a range counts");
        assert_eq!(cells("B1"), vec!["C1", "C2"]);
        assert_eq!(cells("D1"), vec!["C2"]);
        assert!(cells("C1").is_empty());
    }
}
