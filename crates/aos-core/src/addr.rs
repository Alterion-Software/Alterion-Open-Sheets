//! Cell addresses and rectangular ranges, in A1 notation and as numbers.
//!
//! Everything inside the crate is 0-based; A1 text is only produced and read at
//! the edges (formula text, the name box, files).

use serde::{Deserialize, Serialize};

/// Rows in an Excel 2007+ worksheet.
pub const MAX_ROWS: u32 = 1_048_576;
/// Columns in an Excel 2007+ worksheet (A to XFD).
pub const MAX_COLS: u32 = 16_384;

/// One cell position, 0-based.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct CellRef {
    pub row: u32,
    pub col: u32,
}

impl CellRef {
    pub fn new(row: u32, col: u32) -> Self {
        CellRef { row, col }
    }

    /// The address as Excel writes it, "B3" for row 2 column 1.
    pub fn a1(self) -> String {
        format!("{}{}", col_name(self.col), self.row + 1)
    }

    /// Read "B3" or "$B$3" (the dollar signs are accepted and ignored).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let (col, rest) = parse_col_part(s)?;
        let (row, rest) = parse_row_part(rest)?;
        rest.is_empty().then_some(CellRef { row, col })
    }

    /// Move by a signed offset, or None when that falls off the sheet.
    pub fn offset(self, dr: i64, dc: i64) -> Option<Self> {
        let row = self.row as i64 + dr;
        let col = self.col as i64 + dc;
        if (0..MAX_ROWS as i64).contains(&row) && (0..MAX_COLS as i64).contains(&col) {
            Some(CellRef::new(row as u32, col as u32))
        } else {
            None
        }
    }
}

/// A rectangle of cells, inclusive at both ends and always normalised so that
/// `start` is the top-left corner.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Range {
    pub start: CellRef,
    pub end: CellRef,
}

impl Range {
    pub fn new(a: CellRef, b: CellRef) -> Self {
        Range {
            start: CellRef::new(a.row.min(b.row), a.col.min(b.col)),
            end: CellRef::new(a.row.max(b.row), a.col.max(b.col)),
        }
    }

    pub fn cell(c: CellRef) -> Self {
        Range { start: c, end: c }
    }

    /// Whole columns `first..=last`.
    pub fn cols_span(first: u32, last: u32) -> Self {
        Range::new(CellRef::new(0, first), CellRef::new(MAX_ROWS - 1, last))
    }

    /// Whole rows `first..=last`.
    pub fn rows_span(first: u32, last: u32) -> Self {
        Range::new(CellRef::new(first, 0), CellRef::new(last, MAX_COLS - 1))
    }

    pub fn contains(&self, c: CellRef) -> bool {
        c.row >= self.start.row && c.row <= self.end.row && c.col >= self.start.col && c.col <= self.end.col
    }

    pub fn contains_range(&self, o: &Range) -> bool {
        self.contains(o.start) && self.contains(o.end)
    }

    pub fn rows(&self) -> u32 {
        self.end.row - self.start.row + 1
    }

    pub fn cols(&self) -> u32 {
        self.end.col - self.start.col + 1
    }

    /// Number of cells, as u64 because a whole sheet overflows u32.
    pub fn area(&self) -> u64 {
        self.rows() as u64 * self.cols() as u64
    }

    pub fn is_whole_cols(&self) -> bool {
        self.start.row == 0 && self.end.row == MAX_ROWS - 1
    }

    pub fn is_whole_rows(&self) -> bool {
        self.start.col == 0 && self.end.col == MAX_COLS - 1
    }

    /// "A1" for a single cell, "A1:C3" otherwise; whole columns and rows are
    /// written the way Excel writes them, "A:C" and "2:4".
    pub fn a1(&self) -> String {
        if self.start == self.end {
            return self.start.a1();
        }
        if self.is_whole_cols() && !self.is_whole_rows() {
            return format!("{}:{}", col_name(self.start.col), col_name(self.end.col));
        }
        if self.is_whole_rows() && !self.is_whole_cols() {
            return format!("{}:{}", self.start.row + 1, self.end.row + 1);
        }
        format!("{}:{}", self.start.a1(), self.end.a1())
    }

    /// Read "A1", "A1:C3", "A:A" or "3:3".
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let Some((a, b)) = s.split_once(':') else {
            return CellRef::parse(s).map(Range::cell);
        };
        if let (Some(a), Some(b)) = (CellRef::parse(a), CellRef::parse(b)) {
            return Some(Range::new(a, b));
        }
        let col_only = |t: &str| parse_col_part(t.trim()).filter(|(_, rest)| rest.is_empty()).map(|(c, _)| c);
        if let (Some(a), Some(b)) = (col_only(a), col_only(b)) {
            return Some(Range::cols_span(a.min(b), a.max(b)));
        }
        let row_only = |t: &str| parse_row_part(t.trim()).filter(|(_, rest)| rest.is_empty()).map(|(r, _)| r);
        if let (Some(a), Some(b)) = (row_only(a), row_only(b)) {
            return Some(Range::rows_span(a.min(b), a.max(b)));
        }
        None
    }

    pub fn intersects(&self, o: &Range) -> bool {
        self.start.row <= o.end.row && o.start.row <= self.end.row && self.start.col <= o.end.col && o.start.col <= self.end.col
    }

    pub fn intersection(&self, o: &Range) -> Option<Range> {
        self.intersects(o).then(|| Range {
            start: CellRef::new(self.start.row.max(o.start.row), self.start.col.max(o.start.col)),
            end: CellRef::new(self.end.row.min(o.end.row), self.end.col.min(o.end.col)),
        })
    }

    /// The smallest range covering both.
    pub fn union(&self, o: &Range) -> Range {
        Range {
            start: CellRef::new(self.start.row.min(o.start.row), self.start.col.min(o.start.col)),
            end: CellRef::new(self.end.row.max(o.end.row), self.end.col.max(o.end.col)),
        }
    }
}

/// Column letters for a 0-based index: 0 is "A", 25 is "Z", 26 is "AA".
pub fn col_name(col: u32) -> String {
    let mut n = col as u64 + 1;
    let mut out = Vec::new();
    while n > 0 {
        let rem = ((n - 1) % 26) as u8;
        out.push(b'A' + rem);
        n = (n - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// Column index from letters, case-insensitive, None when past XFD.
pub fn col_index(letters: &str) -> Option<u32> {
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let mut n: u32 = 0;
    for b in letters.bytes() {
        if !b.is_ascii_alphabetic() {
            return None;
        }
        n = n * 26 + (b.to_ascii_uppercase() - b'A' + 1) as u32;
    }
    (1..=MAX_COLS).contains(&n).then(|| n - 1)
}

/// Leading "$AB" of an address: the column and what follows it.
fn parse_col_part(s: &str) -> Option<(u32, &str)> {
    let s = s.strip_prefix('$').unwrap_or(s);
    let end = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
    let col = col_index(&s[..end])?;
    Some((col, &s[end..]))
}

/// Leading "$12" of what is left: the 0-based row and what follows it.
fn parse_row_part(s: &str) -> Option<(u32, &str)> {
    let s = s.strip_prefix('$').unwrap_or(s);
    let end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if end == 0 || end > 7 {
        return None;
    }
    let n: u32 = s[..end].parse().ok()?;
    (1..=MAX_ROWS).contains(&n).then(|| (n - 1, &s[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_names_round_trip() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(col_name(701), "ZZ");
        assert_eq!(col_name(702), "AAA");
        assert_eq!(col_name(MAX_COLS - 1), "XFD");
        for c in [0, 1, 25, 26, 27, 700, 701, 702, 16383] {
            assert_eq!(col_index(&col_name(c)), Some(c));
        }
        assert_eq!(col_index("XFE"), None);
    }

    #[test]
    fn parse_cells_and_ranges() {
        assert_eq!(CellRef::parse("B3"), Some(CellRef::new(2, 1)));
        assert_eq!(CellRef::parse("$b$3"), Some(CellRef::new(2, 1)));
        assert_eq!(CellRef::parse("A0"), None);
        assert_eq!(CellRef::parse("A1048577"), None);
        assert_eq!(Range::parse("C3:A1").map(|r| r.a1()), Some("A1:C3".to_string()));
        assert_eq!(Range::parse("A:B").map(|r| r.a1()), Some("A:B".to_string()));
        assert_eq!(Range::parse("3:3").map(|r| r.rows()), Some(1));
        assert_eq!(Range::parse("A1").map(|r| r.a1()), Some("A1".to_string()));
        assert!(Range::parse("A1:").is_none());
        let r = Range::parse("B2:D4").unwrap();
        assert!(r.contains(CellRef::new(3, 3)));
        assert!(!r.contains(CellRef::new(4, 3)));
        assert!(r.intersects(&Range::parse("D4:F9").unwrap()));
        assert!(!r.intersects(&Range::parse("E1:F9").unwrap()));
    }
}
