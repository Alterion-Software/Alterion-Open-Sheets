//! Structured references into tables: `Table1[Amount]`, `[@Amount]`,
//! `Table1[[#Headers],[Amount]]`, `Table1[#Totals]`.
//!
//! Owned by WP6.
//!
//! The lexer calls [`scan`] where an identifier is followed by `[` (and, for
//! a reference with no table name, where a `[` starts a token) and turns what
//! it measures into one name token. The parser resolves names through
//! `BookResolver::name`, which falls back to [`resolve`] when no defined name
//! matches. A reference is resolved against the table as it is now, so a
//! table that grows, shrinks or moves is followed by reparsing, which every
//! structural edit does.
//!
//! A reference to the formula's own row (`[@Amount]`, `[#This Row]`), and a
//! reference with no table name (which means the table the formula is in),
//! depend on the cell being calculated, which the parser does not know. They
//! become a call to [`pick`], which chooses at evaluation time.

use super::eval::{Ctx, V};
use super::lexer::{Tok, sheet_prefix, tokenize};
use super::parser::Expr;
use crate::addr::{CellRef, Range, col_name};
use crate::sheet::Sheet;
use crate::table::Table;
use crate::value::CellError;

/// How many bytes of `after` (text starting with `[`, right after a table
/// name or at the start of a reference with none) belong to a structured
/// reference, or None when the brackets do not close.
pub(crate) fn scan(after: &str) -> Option<usize> {
    if !after.starts_with('[') {
        return None;
    }
    let mut depth = 0u32;
    let mut chars = after.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            // An apostrophe takes the next character literally.
            '\'' => {
                chars.next();
            }
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Which rows of a table a reference takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rows {
    All,
    Data,
    Headers,
    Totals,
    HeadersData,
    DataTotals,
    /// The formula's own row, `@` or `[#This Row]`.
    ThisRow,
}

/// First and last column of a reference, by name; None for every column.
type Cols = Option<(String, String)>;

/// A structured reference read apart.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spec {
    /// The table named, or None for the table the formula is in.
    pub table: Option<String>,
    pub rows: Rows,
    /// First and last column, by name; None for every column.
    pub cols: Cols,
}

/// Read a reference apart: `Table1[...]`, `[...]`, or a table name alone
/// (`Table1`, its data).
pub(crate) fn parse_spec(text: &str) -> Option<Spec> {
    let Some(open) = text.find('[') else {
        return Some(Spec { table: Some(text.to_string()), rows: Rows::Data, cols: None });
    };
    let table = (open > 0).then(|| text[..open].to_string());
    let inner = text[open..].strip_prefix('[')?.strip_suffix(']')?.trim();
    let (rows, cols) = if let Some(rest) = inner.strip_prefix('@') {
        let rest = rest.trim();
        let cols = if rest.is_empty() {
            None
        } else if rest.starts_with('[') {
            let (specials, cols) = items(rest)?;
            if !specials.is_empty() {
                return None;
            }
            cols
        } else {
            let name = unescape(rest);
            Some((name.clone(), name))
        };
        (Rows::ThisRow, cols)
    } else if inner.starts_with('#') {
        (rows_of_specials(&[unescape(inner)])?, None)
    } else if inner.starts_with('[') {
        let (specials, cols) = items(inner)?;
        (rows_of_specials(&specials)?, cols)
    } else if inner.is_empty() {
        (Rows::Data, None)
    } else {
        let name = unescape(inner);
        (Rows::Data, Some((name.clone(), name)))
    };
    Some(Spec { table, rows, cols })
}

/// The bracketed items of `[#Headers],[A]:[B]`: the special items, and the
/// column or column range.
fn items(s: &str) -> Option<(Vec<String>, Cols)> {
    let mut specials = Vec::new();
    let mut cols: Vec<String> = Vec::new();
    let mut range = false;
    let mut rest = s.trim_start();
    loop {
        let len = scan(rest)?;
        let item = unescape(&rest[1..len - 1]);
        if item.starts_with('#') {
            specials.push(item);
        } else {
            cols.push(item);
        }
        rest = rest[len..].trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(r) = rest.strip_prefix(':') {
            range = true;
            rest = r.trim_start();
        } else {
            rest = rest.strip_prefix(',')?.trim_start();
        }
    }
    let cols = match (cols.as_slice(), range) {
        ([], false) => None,
        ([one], false) => Some((one.clone(), one.clone())),
        ([a, b], true) => Some((a.clone(), b.clone())),
        _ => return None,
    };
    Some((specials, cols))
}

fn rows_of_specials(specials: &[String]) -> Option<Rows> {
    let mut set = [false; 5];
    for s in specials {
        let k = match s.to_ascii_lowercase().as_str() {
            "#all" => 0,
            "#data" => 1,
            "#headers" => 2,
            "#totals" => 3,
            "#this row" => 4,
            _ => return None,
        };
        set[k] = true;
    }
    Some(match set {
        [false, false, false, false, false] | [false, true, false, false, false] => Rows::Data,
        [true, false, false, false, false] => Rows::All,
        [false, false, true, false, false] => Rows::Headers,
        [false, false, false, true, false] => Rows::Totals,
        [false, true, true, false, false] => Rows::HeadersData,
        [false, true, false, true, false] => Rows::DataTotals,
        [false, false, false, false, true] => Rows::ThisRow,
        _ => return None,
    })
}

/// A column name as written inside brackets: `'` takes the next character
/// literally.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '[' | ']' | '#' | '\'') {
            out.push('\'');
        }
        out.push(c);
    }
    out
}

/// Whether a column name needs its own brackets after `@`.
fn needs_brackets(name: &str) -> bool {
    name.is_empty() || name.chars().any(|c| " \t\r\n,:.[]#'\"{}$^&*+=-><()!%~`@;/\\|?".contains(c))
}

/// Whether a column name can stand alone in one pair of brackets,
/// `Table1[Col With Space]`.
fn plain_ok(name: &str) -> bool {
    !name.is_empty() && !name.contains([',', ':']) && name.trim() == name
}

impl Spec {
    /// The reference as Excel writes it. `long` spells the formula's own row
    /// as `[#This Row]`, the way the file format keeps it.
    pub fn text(&self, long: bool) -> String {
        let table = self.table.as_deref().unwrap_or("");
        let one = self.cols.as_ref().filter(|(a, b)| a.eq_ignore_ascii_case(b)).map(|(a, _)| a.as_str());
        let bracketed = self.cols.as_ref().map(|(a, b)| match one {
            Some(a) => format!("[{}]", escape(a)),
            None => format!("[{}]:[{}]", escape(a), escape(b)),
        });
        if self.rows == Rows::ThisRow && !long {
            let inner = match (one, bracketed) {
                (Some(a), _) if !needs_brackets(a) => a.to_string(),
                (_, Some(b)) => b,
                _ => String::new(),
            };
            return format!("{table}[@{inner}]");
        }
        let special: &[&str] = match self.rows {
            Rows::Data => &[],
            Rows::All => &["#All"],
            Rows::Headers => &["#Headers"],
            Rows::Totals => &["#Totals"],
            Rows::HeadersData => &["#Headers", "#Data"],
            Rows::DataTotals => &["#Data", "#Totals"],
            Rows::ThisRow => &["#This Row"],
        };
        if let (&[], Some(a)) = (special, one.filter(|a| plain_ok(a))) {
            return format!("{table}[{}]", escape(a));
        }
        match (special, bracketed) {
            (&[], None) => format!("{table}[]"),
            (&[s], None) => format!("{table}[{s}]"),
            (s, b) => {
                let parts: Vec<String> = s.iter().map(|x| format!("[{x}]")).chain(b).collect();
                format!("{table}[{}]", parts.join(","))
            }
        }
    }
}

/// The rows a reference takes in a table, or the error it evaluates to.
fn row_span(t: &Table, rows: Rows) -> Result<(u32, u32), CellError> {
    let (start, end) = (t.range.start.row, t.range.end.row);
    let header = t.header_row.then_some(start).ok_or(CellError::Ref);
    let totals = t.totals_row.then_some(end).ok_or(CellError::Ref);
    let data = (start + u32::from(t.header_row), end.saturating_sub(u32::from(t.totals_row)));
    let span = match rows {
        Rows::All | Rows::ThisRow => (start, end),
        Rows::Data => data,
        Rows::Headers => (header?, header?),
        Rows::Totals => (totals?, totals?),
        Rows::HeadersData => (header?, data.1),
        Rows::DataTotals => (data.0, totals?),
    };
    if span.0 > span.1 { Err(CellError::Ref) } else { Ok(span) }
}

/// The cells a reference takes in a table (every row for `ThisRow`, which
/// [`pick`] narrows), or the error it evaluates to.
pub(crate) fn area(t: &Table, spec: &Spec) -> Result<Range, CellError> {
    let (r0, r1) = row_span(t, spec.rows)?;
    let (c0, c1) = match &spec.cols {
        None => (t.range.start.col, t.range.end.col),
        Some((a, b)) => {
            let a = t.column_index(a).ok_or(CellError::Ref)? as u32;
            let b = t.column_index(b).ok_or(CellError::Ref)? as u32;
            (t.range.start.col + a.min(b), t.range.start.col + a.max(b))
        }
    };
    Ok(Range::new(CellRef::new(r0, c0), CellRef::new(r1, c1)))
}

/// The table called `name` in any sheet, with the sheet's index.
pub(crate) fn find_table<'a>(sheets: &'a [Sheet], name: &str) -> Option<(usize, &'a Table)> {
    sheets.iter().enumerate().find_map(|(i, s)| s.tables.tables.iter().find(|t| t.name.eq_ignore_ascii_case(name)).map(|t| (i, t)))
}

/// `pick` flags: cut to the formula's row; choose the table holding it.
const THIS_ROW: u32 = 1;
const BOUNDED: u32 = 2;

fn target(sheet: usize, t: &Table, spec: &Spec) -> Expr {
    match area(t, spec) {
        Ok(r) => Expr::Ref(sheet, r),
        Err(e) => Expr::Err(e),
    }
}

/// The expression a structured reference stands for, seen from a cell on
/// `sheet`.
pub(crate) fn resolve(name: &str, sheet: usize, sheets: &[Sheet]) -> Option<Expr> {
    let spec = parse_spec(name)?;
    let this_row = if spec.rows == Rows::ThisRow { THIS_ROW } else { 0 };
    if let Some(table) = &spec.table {
        let (ts, t) = find_table(sheets, table)?;
        let target = target(ts, t, &spec);
        if this_row == 0 {
            return Some(target);
        }
        let mut args = vec![Expr::Num(f64::from(this_row))];
        args.extend([0.0; 4].map(Expr::Num));
        args.push(target);
        return Some(Expr::Call(pick, args));
    }
    // No table name: the table on this sheet the formula sits in.
    let mut args = vec![Expr::Num(f64::from(this_row | BOUNDED))];
    for t in &sheets.get(sheet)?.tables.tables {
        let r = t.range;
        args.extend([r.start.row, r.start.col, r.end.row, r.end.col].map(|n| Expr::Num(f64::from(n))));
        args.push(target(sheet, t, &spec));
    }
    let any = args.len() > 1;
    any.then_some(Expr::Call(pick, args))
}

/// Chooses at evaluation time: `args[0]` holds the flags, then each table
/// gives its corners and its target. With `BOUNDED` the first table holding
/// the cell being calculated is taken; with `THIS_ROW` the target is cut to
/// that cell's row, which must be one of its rows.
fn pick(cx: &mut Ctx, args: &[Expr]) -> V {
    let n = |e: &Expr| if let Expr::Num(n) = e { *n as u32 } else { 0 };
    let flags = args.first().map_or(0, n);
    for [r0, c0, r1, c1, target] in args[1..].as_chunks::<5>().0 {
        if flags & BOUNDED != 0 {
            let corners = Range::new(CellRef::new(n(r0), n(c0)), CellRef::new(n(r1), n(c1)));
            if !corners.contains(cx.cell) {
                continue;
            }
        }
        return match (flags & THIS_ROW != 0, cx.eval(target)) {
            (true, V::Ref(s, r)) => {
                let row = cx.cell.row;
                if (r.start.row..=r.end.row).contains(&row) {
                    V::Ref(s, Range::new(CellRef::new(row, r.start.col), CellRef::new(row, r.end.col)))
                } else {
                    V::err(CellError::Value)
                }
            }
            (_, v) => v,
        };
    }
    V::err(CellError::Ref)
}

// ---------------------------------------------------------------- rewriting

/// Replace structured references in formula source: `f` gets each one's
/// text and gives its new text, or None to keep it. Returns None when
/// nothing changed or the source does not lex.
pub(crate) fn map_refs(src: &str, mut f: impl FnMut(&str) -> Option<String>) -> Option<String> {
    let tokens = tokenize(src).ok()?;
    let mut out = String::with_capacity(src.len() + 8);
    let mut last = 0;
    for t in &tokens {
        let Tok::Name(n) = &t.tok else { continue };
        let Some(new) = f(n).filter(|new| new != n) else { continue };
        out.push_str(&src[last..t.span.start]);
        out.push_str(&new);
        last = t.span.end;
    }
    if last == 0 {
        return None;
    }
    out.push_str(&src[last..]);
    Some(out)
}

/// The table name a reference starts with, if it names one.
fn named_table(text: &str) -> Option<&str> {
    let end = text.find('[').unwrap_or(text.len());
    (end > 0).then(|| &text[..end])
}

/// `old` renamed `new` in every reference that names the table.
pub(crate) fn rename_table(src: &str, old: &str, new: &str) -> Option<String> {
    map_refs(src, |text| {
        let t = named_table(text)?;
        t.eq_ignore_ascii_case(old).then(|| format!("{new}{}", &text[t.len()..]))
    })
}

/// Column `old` of table `table` renamed `new`. References with no table
/// name count as the table's when `inside` (the formula is in it).
pub(crate) fn rename_column(src: &str, table: &str, inside: bool, old: &str, new: &str) -> Option<String> {
    map_refs(src, |text| {
        if !text.contains('[') {
            return None;
        }
        let mut spec = parse_spec(text)?;
        let ours = match &spec.table {
            Some(t) => t.eq_ignore_ascii_case(table),
            None => inside,
        };
        let (a, b) = spec.cols.as_mut().filter(|_| ours)?;
        let mut hit = false;
        for n in [a, b] {
            if n.eq_ignore_ascii_case(old) {
                *n = new.to_string();
                hit = true;
            }
        }
        hit.then(|| spec.text(false))
    })
}

/// References into table `t` (on sheet `ts`, called `ts_name`) written as plain A1
/// references, for a formula at `cell` on sheet `home`: what Convert to
/// Range does.
pub(crate) fn to_a1(src: &str, home: usize, cell: CellRef, ts: usize, ts_name: &str, t: &Table) -> Option<String> {
    map_refs(src, |text| {
        let spec = parse_spec(text)?;
        let ours = match &spec.table {
            Some(n) => n.eq_ignore_ascii_case(&t.name),
            None => home == ts && t.range.contains(cell),
        };
        if !ours {
            return None;
        }
        let prefix = if home == ts { String::new() } else { sheet_prefix(ts_name) };
        Some(match area(t, &spec) {
            Err(e) => e.as_str().to_string(),
            Ok(r) if spec.rows == Rows::ThisRow => {
                let row = cell.row + 1;
                if r.start.col == r.end.col {
                    format!("{prefix}${}{row}", col_name(r.start.col))
                } else {
                    format!("{prefix}${}{row}:${}{row}", col_name(r.start.col), col_name(r.end.col))
                }
            }
            Ok(r) => {
                let abs = |c: CellRef| format!("${}${}", col_name(c.col), c.row + 1);
                if r.start == r.end { format!("{prefix}{}", abs(r.start)) } else { format!("{prefix}{}:{}", abs(r.start), abs(r.end)) }
            }
        })
    })
}

/// Formula source as the file format keeps it: every reference names its
/// table and the formula's own row is `[#This Row]`. `home` is the table
/// the formula is in, if any.
pub(crate) fn file_form(src: &str, home: Option<&str>) -> Option<String> {
    map_refs(src, |text| {
        if !text.contains('[') {
            return None;
        }
        let mut spec = parse_spec(text)?;
        if spec.table.is_none() {
            spec.table = Some(home?.to_string());
        } else if spec.rows != Rows::ThisRow {
            return None;
        }
        Some(spec.text(true))
    })
}

/// Formula source as Excel shows it: references to a table's own row are
/// written `Table1[@Column]`. (Excel leaves out the table's name inside
/// the table; that form needs the lexer to read a reference starting with
/// `[`.)
pub(crate) fn short_form(src: &str) -> Option<String> {
    map_refs(src, |text| {
        let spec = parse_spec(text).filter(|s| s.rows == Rows::ThisRow && s.table.is_some() && text.contains('['))?;
        Some(spec.text(false))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(t: Option<&str>, rows: Rows, cols: Option<(&str, &str)>) -> Spec {
        Spec { table: t.map(str::to_string), rows, cols: cols.map(|(a, b)| (a.to_string(), b.to_string())) }
    }

    #[test]
    fn scan_measures_balanced_brackets_with_escapes() {
        assert_eq!(scan("[Amount]+1"), Some(8));
        assert_eq!(scan("[[#Headers],[A]]"), Some(16));
        assert_eq!(scan("[@[Col X]]*2"), Some(10));
        assert_eq!(scan("[a']b]"), Some(6));
        assert_eq!(scan("[open"), None);
        assert_eq!(scan("A1"), None);
    }

    #[test]
    fn every_form_reads_apart() {
        let t = Some("T");
        assert_eq!(parse_spec("T[Amount]"), Some(spec(t, Rows::Data, Some(("Amount", "Amount")))));
        assert_eq!(parse_spec("T[Col With Space]"), Some(spec(t, Rows::Data, Some(("Col With Space", "Col With Space")))));
        assert_eq!(parse_spec("T[[#Headers],[A]]"), Some(spec(t, Rows::Headers, Some(("A", "A")))));
        assert_eq!(parse_spec("T[#All]"), Some(spec(t, Rows::All, None)));
        assert_eq!(parse_spec("T[#Data]"), Some(spec(t, Rows::Data, None)));
        assert_eq!(parse_spec("T[#Totals]"), Some(spec(t, Rows::Totals, None)));
        assert_eq!(parse_spec("T[#This Row]"), Some(spec(t, Rows::ThisRow, None)));
        assert_eq!(parse_spec("T[]"), Some(spec(t, Rows::Data, None)));
        assert_eq!(parse_spec("T"), Some(spec(t, Rows::Data, None)));
        assert_eq!(parse_spec("[@A]"), Some(spec(None, Rows::ThisRow, Some(("A", "A")))));
        assert_eq!(parse_spec("[@[Col X]]"), Some(spec(None, Rows::ThisRow, Some(("Col X", "Col X")))));
        assert_eq!(parse_spec("T[[#This Row],[A]]"), Some(spec(t, Rows::ThisRow, Some(("A", "A")))));
        assert_eq!(parse_spec("T[[A]:[C]]"), Some(spec(t, Rows::Data, Some(("A", "C")))));
        assert_eq!(parse_spec("T[[#Headers],[#Data],[A]:[C]]"), Some(spec(t, Rows::HeadersData, Some(("A", "C")))));
        assert_eq!(parse_spec("T[[#Data],[#Totals],[A]]"), Some(spec(t, Rows::DataTotals, Some(("A", "A")))));
        assert_eq!(parse_spec("T[a']b]"), Some(spec(t, Rows::Data, Some(("a]b", "a]b")))));
        assert_eq!(parse_spec("T[#Nope]"), None);
        assert_eq!(parse_spec("T[[#All],[#Totals]]"), None);
    }

    #[test]
    fn written_back_as_excel_writes_them() {
        for text in [
            "T[Amount]",
            "T[Col With Space]",
            "T[[#Headers],[A]]",
            "T[#All]",
            "T[#Totals]",
            "[@A]",
            "[@[Col X]]",
            "T[@A]",
            "T[[A]:[C]]",
            "T[[#Headers],[#Data],[A]:[C]]",
            "T[a']b]",
            "T[]",
        ] {
            assert_eq!(parse_spec(text).unwrap().text(false), text);
        }
        let mut s = parse_spec("[@A]").unwrap();
        s.table = Some("T".into());
        assert_eq!(s.text(true), "T[[#This Row],[A]]");
        assert_eq!(parse_spec("T[[#This Row],[A]]").unwrap().text(false), "T[@A]");
    }

    #[test]
    fn rewrites_touch_only_the_references_they_mean() {
        assert_eq!(
            rename_table("SUM(Sales[Amount])+Sales[@Qty]+Sales", "sales", "Deals").as_deref(),
            Some("SUM(Deals[Amount])+Deals[@Qty]+Deals")
        );
        assert_eq!(rename_table("SUM(Other[Amount])", "Sales", "Deals"), None);
        assert_eq!(rename_column("Sales[Amount]*2", "Sales", false, "amount", "Net Amount").as_deref(), Some("Sales[Net Amount]*2"));
        assert_eq!(rename_column("Sales[@Amount]*2", "Sales", false, "Amount", "Net Amount").as_deref(), Some("Sales[@[Net Amount]]*2"));
        assert_eq!(rename_column("Other[Amount]", "Sales", true, "Amount", "Net"), None);
        assert_eq!(file_form("Sales[@Amount]", None).as_deref(), Some("Sales[[#This Row],[Amount]]"));
        assert_eq!(short_form("Sales[[#This Row],[Amount]]*2").as_deref(), Some("Sales[@Amount]*2"));
        assert_eq!(short_form("Sales[@Amount]+Sales[Amount]"), None);
    }
}
