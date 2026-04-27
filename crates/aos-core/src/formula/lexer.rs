//! Formula text into tokens, each with its byte span in the source.
//!
//! The spans matter as much as the tokens: structural edits rewrite only the
//! reference tokens and copy every other byte through, so a formula keeps the
//! spacing and casing its author typed.

use std::ops::Range as Span;

use crate::addr::{MAX_COLS, MAX_ROWS, col_index, col_name};
use crate::value::CellError;

/// One end of a reference: a position and whether each half is absolute.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pt {
    pub row: u32,
    pub col: u32,
    pub row_abs: bool,
    pub col_abs: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum AreaKind {
    Cell,
    Range,
    /// Whole columns, "A:C".
    Cols,
    /// Whole rows, "2:5".
    Rows,
}

/// A reference as written. For whole columns the rows of `a` and `b` are the
/// first and last row of the sheet, and the other way round for whole rows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Area {
    pub kind: AreaKind,
    pub a: Pt,
    pub b: Pt,
}

impl Area {
    pub fn range(&self) -> crate::addr::Range {
        use crate::addr::{CellRef, Range};
        Range::new(CellRef::new(self.a.row, self.a.col), CellRef::new(self.b.row, self.b.col))
    }

    /// The reference as A1 text, with its dollar signs.
    pub fn text(&self) -> String {
        let col = |p: &Pt| format!("{}{}", if p.col_abs { "$" } else { "" }, col_name(p.col));
        let row = |p: &Pt| format!("{}{}", if p.row_abs { "$" } else { "" }, p.row + 1);
        match self.kind {
            AreaKind::Cell => format!("{}{}", col(&self.a), row(&self.a)),
            AreaKind::Range => format!("{}{}:{}{}", col(&self.a), row(&self.a), col(&self.b), row(&self.b)),
            AreaKind::Cols => format!("{}:{}", col(&self.a), col(&self.b)),
            AreaKind::Rows => format!("{}:{}", row(&self.a), row(&self.b)),
        }
    }

    /// Put the corners in order, keeping each corner's absolute flags with
    /// its coordinate.
    pub fn normalised(mut self) -> Area {
        if self.a.row > self.b.row {
            std::mem::swap(&mut self.a.row, &mut self.b.row);
            std::mem::swap(&mut self.a.row_abs, &mut self.b.row_abs);
        }
        if self.a.col > self.b.col {
            std::mem::swap(&mut self.a.col, &mut self.b.col);
            std::mem::swap(&mut self.a.col_abs, &mut self.b.col_abs);
        }
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Number(f64),
    Str(String),
    Bool(bool),
    Error(CellError),
    /// A reference, with the sheet it names if any.
    Ref(Option<String>, Area),
    /// A function name; the '(' follows as its own token.
    Func(String),
    /// A defined name.
    Name(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
    Semi,
    LBrace,
    RBrace,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Token {
    pub tok: Tok,
    pub span: Span<usize>,
}

/// Whether a sheet name has to be quoted in a reference.
pub(crate) fn needs_quotes(name: &str) -> bool {
    let first_ok = name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
    !first_ok
        || !name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        || parse_cell(name).is_some()
        || name.eq_ignore_ascii_case("true")
        || name.eq_ignore_ascii_case("false")
}

/// "Sheet2!" or "'Q1 Budget'!" for a sheet name.
pub(crate) fn sheet_prefix(name: &str) -> String {
    if needs_quotes(name) { format!("'{}'!", name.replace('\'', "''")) } else { format!("{name}!") }
}

/// A cell reference with optional dollar signs, the whole of `s`.
fn parse_cell(s: &str) -> Option<Pt> {
    let (col_abs, s) = match s.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let letters = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
    let col = col_index(&s[..letters])?;
    let rest = &s[letters..];
    let (row_abs, digits) = match rest.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, rest),
    };
    if digits.is_empty() || digits.len() > 7 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let row: u32 = digits.parse().ok()?;
    (1..=MAX_ROWS).contains(&row).then_some(Pt { row: row - 1, col, row_abs, col_abs })
}

fn parse_col_only(s: &str) -> Option<(u32, bool)> {
    let (abs, s) = match s.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, s),
    };
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    Some((col_index(s)?, abs))
}

fn parse_row_only(s: &str) -> Option<(u32, bool)> {
    let (abs, s) = match s.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, s),
    };
    if s.is_empty() || s.len() > 7 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = s.parse().ok()?;
    (1..=MAX_ROWS).contains(&n).then_some((n - 1, abs))
}

/// Read an area ("A1", "A1:B2", "A:B", "1:2") from the start of `s`, returning
/// it and how many bytes it used.
pub(crate) fn lex_area(s: &str) -> Option<(Area, usize)> {
    let run = |t: &str| t.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'$').count();
    let n1 = run(s);
    let first = &s[..n1];
    let after = &s[n1..];
    let second = after.strip_prefix(':').map(|t| &t[..run(t)]);
    if let Some(a) = parse_cell(first) {
        if let Some(b) = second.and_then(parse_cell) {
            let len = n1 + 1 + second.map_or(0, str::len);
            return Some((Area { kind: AreaKind::Range, a, b }.normalised(), len));
        }
        return Some((Area { kind: AreaKind::Cell, a, b: a }, n1));
    }
    let second = second?;
    let len = n1 + 1 + second.len();
    if let (Some((c0, abs0)), Some((c1, abs1))) = (parse_col_only(first), parse_col_only(second)) {
        let a = Pt { row: 0, col: c0, row_abs: false, col_abs: abs0 };
        let b = Pt { row: MAX_ROWS - 1, col: c1, row_abs: false, col_abs: abs1 };
        return Some((Area { kind: AreaKind::Cols, a, b }.normalised(), len));
    }
    if let (Some((r0, abs0)), Some((r1, abs1))) = (parse_row_only(first), parse_row_only(second)) {
        let a = Pt { row: r0, col: 0, row_abs: abs0, col_abs: false };
        let b = Pt { row: r1, col: MAX_COLS - 1, row_abs: abs1, col_abs: false };
        return Some((Area { kind: AreaKind::Rows, a, b }.normalised(), len));
    }
    None
}

const ERRORS: [(&str, CellError); 7] = [
    ("#NULL!", CellError::Null),
    ("#DIV/0!", CellError::Div0),
    ("#VALUE!", CellError::Value),
    ("#REF!", CellError::Ref),
    ("#NAME?", CellError::Name),
    ("#NUM!", CellError::Num),
    ("#N/A", CellError::NA),
];

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '\\' || c == '$'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.' || c == '$' || c == '\\'
}

pub(crate) fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    lex(src, &mut out)?;
    Ok(out)
}

/// The tokens up to the first error, for a formula still being typed.
pub(crate) fn tokenize_partial(src: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let _ = lex(src, &mut out);
    out
}

fn lex(src: &str, out: &mut Vec<Token>) -> Result<(), String> {
    let mut i = 0;
    let bytes = src.as_bytes();
    while i < src.len() {
        let rest = &src[i..];
        let c = rest.chars().next().unwrap_or(' ');
        let start = i;
        let push = |out: &mut Vec<Token>, tok: Tok, end: usize| out.push(Token { tok, span: start..end });
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        match c {
            // A structured reference with no table name, `[@Amount]`, means
            // the table the formula sits in; the resolver finds it (WP6).
            '[' if super::structured::scan(rest).is_some() => {
                let used = super::structured::scan(rest).unwrap_or(1);
                push(out, Tok::Name(rest[..used].to_string()), i + used);
                i += used;
            }
            '"' => {
                let mut s = String::new();
                let mut j = i + 1;
                loop {
                    let Some(ch) = src[j..].chars().next() else {
                        return Err("A text value is missing its closing quote.".into());
                    };
                    if ch == '"' {
                        if src[j + 1..].starts_with('"') {
                            s.push('"');
                            j += 2;
                            continue;
                        }
                        j += 1;
                        break;
                    }
                    s.push(ch);
                    j += ch.len_utf8();
                }
                push(out, Tok::Str(s), j);
                i = j;
            }
            '\'' => {
                let mut name = String::new();
                let mut j = i + 1;
                loop {
                    let Some(ch) = src[j..].chars().next() else {
                        return Err("A sheet name is missing its closing quote.".into());
                    };
                    if ch == '\'' {
                        if src[j + 1..].starts_with('\'') {
                            name.push('\'');
                            j += 2;
                            continue;
                        }
                        j += 1;
                        break;
                    }
                    name.push(ch);
                    j += ch.len_utf8();
                }
                if !src[j..].starts_with('!') {
                    return Err(format!("Expected '!' after the sheet name '{name}'."));
                }
                j += 1;
                let (tok, used) = sheet_target(&src[j..], name)?;
                push(out, tok, j + used);
                i = j + used;
            }
            '#' => {
                let up = rest.to_ascii_uppercase();
                let Some((text, e)) = ERRORS.iter().find(|(t, _)| up.starts_with(t)) else {
                    return Err(format!("Unknown error value at \"{}\".", rest.chars().take(8).collect::<String>()));
                };
                push(out, Tok::Error(*e), i + text.len());
                i += text.len();
            }
            '0'..='9' | '.' => {
                // "1:3" is whole rows, not a number.
                if let Some((area, used)) = lex_area(rest).filter(|(a, _)| a.kind == AreaKind::Rows) {
                    push(out, Tok::Ref(None, area), i + used);
                    i += used;
                    continue;
                }
                let mut j = i;
                while j < src.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j < src.len() && bytes[j] == b'.' {
                    j += 1;
                    while j < src.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                if j < src.len() && (bytes[j] == b'e' || bytes[j] == b'E') {
                    let mut k = j + 1;
                    if k < src.len() && (bytes[k] == b'+' || bytes[k] == b'-') {
                        k += 1;
                    }
                    if k < src.len() && bytes[k].is_ascii_digit() {
                        while k < src.len() && bytes[k].is_ascii_digit() {
                            k += 1;
                        }
                        j = k;
                    }
                }
                let n: f64 = src[i..j].parse().map_err(|_| format!("\"{}\" is not a number.", &src[i..j]))?;
                push(out, Tok::Number(n), j);
                i = j;
            }
            c if is_ident_start(c) => {
                let len: usize = rest.chars().take_while(|&ch| is_ident_char(ch)).map(char::len_utf8).sum();
                let word = &rest[..len];
                let after = &rest[len..];
                if let Some(target) = after.strip_prefix('!') {
                    let (tok, used) = sheet_target(target, word.to_string())?;
                    push(out, tok, i + len + 1 + used);
                    i += len + 1 + used;
                    continue;
                }
                // A table name with a structured reference after it,
                // `Table1[Amount]`, is one name for the resolver (WP6).
                if after.starts_with('[')
                    && let Some(used) = super::structured::scan(after)
                {
                    push(out, Tok::Name(rest[..len + used].to_string()), i + len + used);
                    i += len + used;
                    continue;
                }
                let next_non_space = after.trim_start().chars().next();
                if next_non_space == Some('(') && !word.contains('$') {
                    push(out, Tok::Func(word.to_string()), i + len);
                    i += len;
                    continue;
                }
                if let Some((area, used)) = lex_area(rest)
                    && (used > len || area.kind == AreaKind::Cell && used == len)
                {
                    push(out, Tok::Ref(None, area), i + used);
                    i += used;
                    continue;
                }
                if word.eq_ignore_ascii_case("true") || word.eq_ignore_ascii_case("false") {
                    push(out, Tok::Bool(word.eq_ignore_ascii_case("true")), i + len);
                } else {
                    push(out, Tok::Name(word.to_string()), i + len);
                }
                i += len;
            }
            _ => {
                let two = rest.get(..2).unwrap_or("");
                let (tok, n) = match two {
                    "<=" => (Tok::Op("<="), 2),
                    ">=" => (Tok::Op(">="), 2),
                    "<>" => (Tok::Op("<>"), 2),
                    _ => (
                        match c {
                            '+' => Tok::Op("+"),
                            '-' => Tok::Op("-"),
                            '*' => Tok::Op("*"),
                            '/' => Tok::Op("/"),
                            '^' => Tok::Op("^"),
                            '&' => Tok::Op("&"),
                            '%' => Tok::Op("%"),
                            '=' => Tok::Op("="),
                            '<' => Tok::Op("<"),
                            '>' => Tok::Op(">"),
                            ':' => Tok::Op(":"),
                            '(' => Tok::LParen,
                            ')' => Tok::RParen,
                            ',' => Tok::Comma,
                            ';' => Tok::Semi,
                            '{' => Tok::LBrace,
                            '}' => Tok::RBrace,
                            other => return Err(format!("Unexpected character '{other}'.")),
                        },
                        1,
                    ),
                };
                push(out, tok, i + n);
                i += n;
            }
        }
    }
    Ok(())
}

/// What follows "Sheet!": an area, or "#REF!" left by a deleted reference.
fn sheet_target(s: &str, sheet: String) -> Result<(Tok, usize), String> {
    if s.to_ascii_uppercase().starts_with("#REF!") {
        return Ok((Tok::Error(CellError::Ref), 5));
    }
    match lex_area(s) {
        Some((area, used)) => Ok((Tok::Ref(Some(sheet), area), used)),
        None => Err(format!("Expected a cell reference after '{sheet}!'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Tok> {
        tokenize(src).unwrap().into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn references_of_every_shape() {
        let t = kinds("A1+$B$2+C$3:$D4+A:B+$3:5+Sheet2!A1+'My Sheet'!A1:B3");
        let refs: Vec<String> = t
            .iter()
            .filter_map(|t| if let Tok::Ref(s, a) = t { Some(format!("{}{}", s.clone().unwrap_or_default(), a.text())) } else { None })
            .collect();
        assert_eq!(refs, ["A1", "$B$2", "C$3:$D4", "A:B", "$3:5", "Sheet2A1", "My SheetA1:B3"]);
    }

    #[test]
    fn functions_names_literals() {
        assert_eq!(
            kinds("SUM(LOG10(1),x_rate,TRUE,\"a\"\"b\",#N/A,1.5e3)"),
            vec![
                Tok::Func("SUM".into()),
                Tok::LParen,
                Tok::Func("LOG10".into()),
                Tok::LParen,
                Tok::Number(1.0),
                Tok::RParen,
                Tok::Comma,
                Tok::Name("x_rate".into()),
                Tok::Comma,
                Tok::Bool(true),
                Tok::Comma,
                Tok::Str("a\"b".into()),
                Tok::Comma,
                Tok::Error(CellError::NA),
                Tok::Comma,
                Tok::Number(1500.0),
                Tok::RParen
            ]
        );
        assert!(tokenize("\"open").is_err());
        assert!(tokenize("1 ~ 2").is_err());
        assert_eq!(kinds("Sheet1!#REF!+1")[0], Tok::Error(CellError::Ref));
    }

    #[test]
    fn spans_cover_the_source() {
        let src = "SUM( A1 , 'B c'!B2 )";
        let toks = tokenize(src).unwrap();
        assert_eq!(&src[toks[2].span.clone()], "A1");
        assert_eq!(&src[toks[4].span.clone()], "'B c'!B2");
        assert!(needs_quotes("B c"));
        assert!(needs_quotes("A1"));
        assert!(!needs_quotes("Sheet2"));
        assert_eq!(sheet_prefix("it's"), "'it''s'!");
    }
}
