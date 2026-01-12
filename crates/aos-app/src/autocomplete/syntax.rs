//! Reading a formula while it is typed: where the caret is, what it is
//! inside, and what it sits after. Lenient throughout, since the formula is
//! usually half written.
//!
//! References are found by the engine's own lexer
//! (`aos_core::formula::references`), so what counts as a reference here is
//! exactly what the engine will read as one. Everything else is split up
//! here.

use std::ops::Range;

/// What a piece of formula text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A cell or range reference, with its sheet.
    Ref,
    /// A function name; its `(` follows.
    Func,
    /// Any other word: a defined name, a table name.
    Name,
    /// A table and its columns: `Sales[Amount]`.
    Structured,
    Number,
    Str,
    Bool,
    Error,
    Op,
    Open,
    Close,
    /// An argument separator, `,` or `;`.
    Sep,
    BraceOpen,
    BraceClose,
    Space,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tok {
    pub kind: Kind,
    /// Bytes of the whole text, the `=` included.
    pub span: Range<usize>,
}

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '\\'
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.' || c == '\\'
}

/// The pieces of a formula. `text` starts with `=`; anything else has none.
pub fn lex(text: &str) -> Vec<Tok> {
    let Some(body) = text.strip_prefix('=') else { return Vec::new() };
    let refs: Vec<Range<usize>> = aos_core::formula::references(body).into_iter().map(|(span, _, _)| span).collect();
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    let push = |out: &mut Vec<Tok>, kind, from: usize, to: usize| out.push(Tok { kind, span: from + 1..to + 1 });
    while i < body.len() {
        if let Some(r) = refs.iter().find(|r| r.start == i) {
            push(&mut out, Kind::Ref, i, r.end);
            i = r.end;
            continue;
        }
        let rest = &body[i..];
        let c = rest.chars().next().unwrap_or(' ');
        let (kind, len) = match c {
            '"' => (Kind::Str, quoted(rest, '"')),
            '\'' => (Kind::Other, quoted(rest, '\'')),
            '(' => (Kind::Open, 1),
            ')' => (Kind::Close, 1),
            ',' | ';' => (Kind::Sep, 1),
            '{' => (Kind::BraceOpen, 1),
            '}' => (Kind::BraceClose, 1),
            '#' => {
                let len = rest
                    .char_indices()
                    .skip(1)
                    .find(|&(_, ch)| !(ch.is_alphanumeric() || ch == '/'))
                    .map(|(at, ch)| if ch == '!' || ch == '?' { at + 1 } else { at })
                    .unwrap_or(rest.len());
                (Kind::Error, len)
            }
            c if c.is_whitespace() => (Kind::Space, rest.find(|ch: char| !ch.is_whitespace()).unwrap_or(rest.len())),
            c if c.is_ascii_digit() || (c == '.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) => {
                (Kind::Number, number(rest))
            }
            c if is_word_start(c) => {
                let len = rest.find(|ch: char| !is_word(ch)).unwrap_or(rest.len());
                let after = &rest[len..];
                let word = &rest[..len];
                if after.starts_with('[') {
                    (Kind::Structured, len + brackets(after))
                } else if after.starts_with('(') {
                    (Kind::Func, len)
                } else if word.eq_ignore_ascii_case("TRUE") || word.eq_ignore_ascii_case("FALSE") {
                    (Kind::Bool, len)
                } else {
                    (Kind::Name, len)
                }
            }
            _ => {
                let two = rest.get(..2).unwrap_or("");
                if matches!(two, "<=" | ">=" | "<>") {
                    (Kind::Op, 2)
                } else if "+-*/^&=<>%:".contains(c) {
                    (Kind::Op, 1)
                } else {
                    (Kind::Other, c.len_utf8())
                }
            }
        };
        let len = len.max(1);
        push(&mut out, kind, i, (i + len).min(body.len()));
        i += len;
    }
    out
}

/// The length of a quoted run, the doubled quote inside it included; to the
/// end when it is not closed.
fn quoted(rest: &str, q: char) -> usize {
    let mut chars = rest.char_indices().skip(1).peekable();
    while let Some((at, c)) = chars.next() {
        if c == q {
            if chars.peek().is_some_and(|&(_, next)| next == q) {
                chars.next();
            } else {
                return at + 1;
            }
        }
    }
    rest.len()
}

fn number(rest: &str) -> usize {
    let mut len = 0;
    let mut seen_e = false;
    let bytes = rest.as_bytes();
    while len < bytes.len() {
        let b = bytes[len];
        if b.is_ascii_digit() || b == b'.' {
            len += 1;
        } else if (b == b'e' || b == b'E') && !seen_e {
            seen_e = true;
            len += 1;
            if matches!(bytes.get(len), Some(b'+' | b'-')) {
                len += 1;
            }
        } else {
            break;
        }
    }
    len
}

/// A run of brackets, nested ones included: `[Amount]`, `[[#This Row],[A]]`.
fn brackets(rest: &str) -> usize {
    let mut depth = 0;
    for (at, c) in rest.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            _ => {}
        }
    }
    rest.len()
}

/// The word being typed at the caret, when it is where an operand goes and
/// so could be a function or a name: its span in `text`.
pub fn completion_span(text: &str, caret: usize) -> Option<Range<usize>> {
    if !text.starts_with('=') || caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let before = &text[..caret];
    let start = before.char_indices().rev().take_while(|&(_, c)| is_word(c)).last().map(|(at, _)| at)?;
    // A word starts with a letter; "1.5" or ".5" is a number.
    if !before[start..].chars().next().is_some_and(is_word_start) {
        return None;
    }
    // Not inside a string or a quoted sheet name.
    if lex(text).iter().any(|t| matches!(t.kind, Kind::Str | Kind::Other) && t.span.start < start && t.span.end > start) {
        return None;
    }
    let lead = before[..start].trim_end();
    let wants = lead.chars().last().is_some_and(|c| "=(,;+-*/^&<>{".contains(c));
    wants.then_some(start..caret)
}

/// The innermost function call the caret is inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    /// Which argument the caret is in, from 0.
    pub index: usize,
    /// The name's bytes in the text.
    pub name_span: Range<usize>,
}

/// The call the caret is inside, and which of its arguments it is in.
/// Brackets that are not a call, array constants and strings are stepped
/// over: `=SUM((1,2)` is still in SUM's first argument.
pub fn call_at(text: &str, caret: usize) -> Option<Call> {
    enum Frame {
        Call(Call),
        Plain,
        Brace,
    }
    let toks = lex(text);
    let mut stack: Vec<Frame> = Vec::new();
    let mut pending: Option<Range<usize>> = None;
    // A piece the caret is in the middle of (a string, a word) is not over
    // yet, so it changes nothing.
    for t in toks.iter().take_while(|t| t.span.end <= caret) {
        match t.kind {
            Kind::Func => pending = Some(t.span.clone()),
            Kind::Open => {
                let frame = match pending.take() {
                    Some(span) => Frame::Call(Call { name: text[span.clone()].to_ascii_uppercase(), index: 0, name_span: span }),
                    None => Frame::Plain,
                };
                stack.push(frame);
            }
            Kind::Close => {
                stack.pop();
            }
            Kind::BraceOpen => stack.push(Frame::Brace),
            Kind::BraceClose => {
                if matches!(stack.last(), Some(Frame::Brace)) {
                    stack.pop();
                }
            }
            Kind::Sep => {
                if let Some(Frame::Call(call)) = stack.last_mut() {
                    call.index += 1;
                }
            }
            Kind::Space => {}
            _ => pending = None,
        }
    }
    stack.into_iter().rev().find_map(|f| match f {
        Frame::Call(call) => Some(call),
        _ => None,
    })
}

/// The arguments of the call whose `(` is at `open`: each one's bytes, and
/// where the call closes (`None` while it is still open).
pub fn call_args(text: &str, open: usize) -> (Vec<Range<usize>>, Option<usize>) {
    let toks = lex(text);
    let mut depth = 0usize;
    let mut args = Vec::new();
    let mut from = open + 1;
    for t in toks.iter().filter(|t| t.span.start > open) {
        match t.kind {
            Kind::Open | Kind::BraceOpen => depth += 1,
            Kind::Close | Kind::BraceClose if depth > 0 => depth -= 1,
            Kind::Close => {
                args.push(from..t.span.start);
                return (args, Some(t.span.start));
            }
            Kind::Sep if depth == 0 => {
                args.push(from..t.span.start);
                from = t.span.end;
            }
            _ => {}
        }
    }
    args.push(from..text.len());
    (args, None)
}

/// F4: the reference at the caret with its `$` anchors moved on one step,
/// `A1`, `$A$1`, `A$1`, `$A1`, then `A1` again. A range's two ends move
/// together, as Excel moves them. The span to replace and its new text.
pub fn cycle_reference(text: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let tok = lex(text).into_iter().find(|t| t.kind == Kind::Ref && t.span.start <= caret && caret <= t.span.end)?;
    let written = &text[tok.span.clone()];
    let (sheet, area) = match written.rfind('!') {
        Some(bang) => written.split_at(bang + 1),
        None => ("", written),
    };
    let parts: Vec<Part> = area.split(':').map(Part::read).collect::<Option<_>>()?;
    let (col, row) = parts.first().map(|p| (p.col_abs, p.row_abs))?;
    // A whole column or row has one anchor to move.
    let next = match (parts[0].col.is_empty(), parts[0].row.is_empty()) {
        (false, true) => (!col, false),
        (true, false) => (false, !row),
        _ => match (col, row) {
            (false, false) => (true, true),
            (true, true) => (false, true),
            (false, true) => (true, false),
            (true, false) => (false, false),
        },
    };
    let area: Vec<String> = parts.iter().map(|p| p.write(next)).collect();
    Some((tok.span, format!("{sheet}{}", area.join(":"))))
}

/// Every reference in a formula rewritten by `f`, which is handed each end's
/// column and row (from 0, `None` for a whole row's or column's missing
/// half) with their anchors, and gives back the new ones; `None` from it
/// turns the reference into `#REF!`.
fn map_refs(text: &str, f: impl Fn(Option<u32>, bool, Option<u32>, bool) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for tok in lex(text).into_iter().filter(|t| t.kind == Kind::Ref) {
        out.push_str(&text[at..tok.span.start]);
        let written = &text[tok.span.clone()];
        let (sheet, area) = match written.rfind('!') {
            Some(bang) => written.split_at(bang + 1),
            None => ("", written),
        };
        let parts: Option<Vec<String>> = area
            .split(':')
            .map(|p| {
                let part = Part::read(p)?;
                let col = (!part.col.is_empty()).then(|| col_index(part.col)).flatten();
                let row = part.row.parse::<u32>().ok().and_then(|r| r.checked_sub(1));
                f(col, part.col_abs, row, part.row_abs)
            })
            .collect();
        match parts {
            Some(parts) => out.push_str(&format!("{sheet}{}", parts.join(":"))),
            None => out.push_str("#REF!"),
        }
        at = tok.span.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The formula as it would read moved by `dr` rows and `dc` columns, as a
/// copy moves it: relative references follow, anchored ones stay.
pub fn shift(text: &str, dr: i64, dc: i64) -> String {
    map_refs(text, |col, col_abs, row, row_abs| {
        let col = match col {
            Some(c) if !col_abs => Some(u32::try_from(i64::from(c) + dc).ok().filter(|&c| c < aos_core::MAX_COLS)?),
            other => other,
        };
        let row = match row {
            Some(r) if !row_abs => Some(u32::try_from(i64::from(r) + dr).ok().filter(|&r| r < aos_core::MAX_ROWS)?),
            other => other,
        };
        Some(write_part(col, col_abs, row, row_abs))
    })
}

/// The formula with each reference written relative to `home`, the way
/// R1C1 writes it, so formulas copied along a row or column compare equal.
pub fn relative_key(text: &str, home: aos_core::CellRef) -> String {
    map_refs(text, |col, col_abs, row, row_abs| {
        let c = col.map(|c| if col_abs { format!("C{c}") } else { format!("C[{}]", i64::from(c) - i64::from(home.col)) });
        let r = row.map(|r| if row_abs { format!("R{r}") } else { format!("R[{}]", i64::from(r) - i64::from(home.row)) });
        Some(format!("{}{}", r.unwrap_or_default(), c.unwrap_or_default()))
    })
}

/// The reference written at `span` made to cover `to` instead, keeping its
/// sheet and its anchors.
pub fn widen(text: &str, span: Range<usize>, to: aos_core::Range) -> Option<String> {
    let written = text.get(span.clone())?;
    let (sheet, area) = match written.rfind('!') {
        Some(bang) => written.split_at(bang + 1),
        None => ("", written),
    };
    let parts: Vec<Part> = area.split(':').map(Part::read).collect::<Option<_>>()?;
    let first = parts.first()?;
    let last = parts.last()?;
    let area = format!(
        "{}:{}",
        write_part(Some(to.start.col), first.col_abs, Some(to.start.row), first.row_abs),
        write_part(Some(to.end.col), last.col_abs, Some(to.end.row), last.row_abs),
    );
    Some(format!("{}{sheet}{area}{}", &text[..span.start], &text[span.end..]))
}

/// Column letters to an index from 0: `A` is 0, `AA` is 26.
fn col_index(letters: &str) -> Option<u32> {
    letters.chars().try_fold(0u32, |n, c| {
        let d = (c.to_ascii_uppercase() as u32).checked_sub('A' as u32).filter(|&d| d < 26)?;
        n.checked_mul(26)?.checked_add(d + 1)
    })?.checked_sub(1)
}

fn write_part(col: Option<u32>, col_abs: bool, row: Option<u32>, row_abs: bool) -> String {
    let mut out = String::new();
    if let Some(col) = col {
        if col_abs {
            out.push('$');
        }
        out.push_str(&aos_core::col_name(col));
    }
    if let Some(row) = row {
        if row_abs {
            out.push('$');
        }
        out.push_str(&(row + 1).to_string());
    }
    out
}

/// One end of a reference: its column letters and row digits, each with its
/// anchor.
struct Part<'a> {
    col: &'a str,
    row: &'a str,
    col_abs: bool,
    row_abs: bool,
}

impl<'a> Part<'a> {
    fn read(s: &'a str) -> Option<Self> {
        let (col_abs, s) = match s.strip_prefix('$') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let letters = s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len());
        let (col, s) = s.split_at(letters);
        let (row_abs, row) = match s.strip_prefix('$') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        if !row.chars().all(|c| c.is_ascii_digit()) || (col.is_empty() && row.is_empty()) {
            return None;
        }
        // "$1" alone is a row anchor, not a column one.
        let (col_abs, row_abs) = if col.is_empty() { (false, col_abs || row_abs) } else { (col_abs, row_abs) };
        Some(Part { col, row, col_abs, row_abs })
    }

    fn write(&self, (col_abs, row_abs): (bool, bool)) -> String {
        let anchor = |on: bool, part: &str| if on && !part.is_empty() { "$" } else { "" };
        format!("{}{}{}{}", anchor(col_abs, self.col), self.col, anchor(row_abs, self.row), self.row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(Kind, &str)> {
        lex(text).into_iter().map(|t| (t.kind, &text[t.span])).filter(|(k, _)| *k != Kind::Space).collect()
    }

    #[test]
    fn a_formula_comes_apart_into_its_pieces() {
        assert_eq!(
            kinds("=SUM(A1:B2, \"a,b\", Rate)*2"),
            vec![
                (Kind::Func, "SUM"),
                (Kind::Open, "("),
                (Kind::Ref, "A1:B2"),
                (Kind::Sep, ","),
                (Kind::Str, "\"a,b\""),
                (Kind::Sep, ","),
                (Kind::Name, "Rate"),
                (Kind::Close, ")"),
                (Kind::Op, "*"),
                (Kind::Number, "2"),
            ]
        );
        assert_eq!(kinds("=Sales[Amount]+#N/A")[0], (Kind::Structured, "Sales[Amount]"));
        assert_eq!(kinds("=Sales[Amount]+#N/A")[2], (Kind::Error, "#N/A"));
        assert!(lex("A1").is_empty());
    }

    #[test]
    fn a_word_is_completed_only_where_an_operand_goes() {
        assert_eq!(completion_span("=SU", 3), Some(1..3));
        assert_eq!(completion_span("=A1+vl", 6), Some(4..6));
        assert_eq!(completion_span("=SUM(A1, co", 11), Some(9..11));
        assert_eq!(completion_span("=LOG1", 5), Some(1..5), "a word that is also a cell reference");
        assert_eq!(completion_span("=\"su", 4), None, "inside a string");
        assert_eq!(completion_span("=A1 su", 6), None, "after a value");
        assert_eq!(completion_span("=1.5", 4), None);
        assert_eq!(completion_span("SU", 2), None, "not a formula");
        assert_eq!(completion_span("=SUM(", 5), None, "nothing typed yet");
    }

    #[test]
    fn the_argument_is_counted_at_the_caret() {
        let at = |text: &str| call_at(text, text.len()).map(|c| (c.name, c.index));
        assert_eq!(at("=SUM("), Some(("SUM".into(), 0)));
        assert_eq!(at("=IF(A1>0, "), Some(("IF".into(), 1)));
        assert_eq!(at("=IF(A1>0, SUM(1, 2"), Some(("SUM".into(), 1)), "the inner call");
        assert_eq!(at("=IF(A1>0, SUM(1, 2), "), Some(("IF".into(), 2)), "back out of it");
        assert_eq!(at("=IF(\"a,b\", "), Some(("IF".into(), 1)), "a comma in a string does not count");
        assert_eq!(at("=IF(\"a,b"), Some(("IF".into(), 0)), "inside an unfinished string");
        assert_eq!(at("=SUM((1+2), {1,2,3}, "), Some(("SUM".into(), 2)), "brackets and arrays");
        assert_eq!(at("=SUM(1)"), None, "closed");
        assert_eq!(at("=A1+2"), None);
        // In the middle of the text, by the caret rather than the end.
        let text = "=ROUND(A1, 2)";
        assert_eq!(call_at(text, 8).map(|c| c.index), Some(0));
        assert_eq!(call_at(text, 11).map(|c| c.index), Some(1));
    }

    #[test]
    fn a_call_splits_into_its_arguments() {
        let text = "=IF(A1>0, SUM(1,2), \"x,y\")+1";
        let (args, close) = call_args(text, 3);
        let args: Vec<&str> = args.into_iter().map(|r| text[r].trim()).collect();
        assert_eq!(args, vec!["A1>0", "SUM(1,2)", "\"x,y\""]);
        assert_eq!(close, Some(25));
        let (args, close) = call_args("=SUM(1,", 4);
        assert_eq!((args.len(), close), (2, None));
    }

    #[test]
    fn f4_moves_the_anchors_round() {
        let step = |text: &str, caret: usize| {
            let (span, new) = cycle_reference(text, caret).unwrap();
            format!("{}{new}{}", &text[..span.start], &text[span.end..])
        };
        let mut text = "=A1+1".to_string();
        let mut seen = Vec::new();
        for _ in 0..4 {
            text = step(&text, 2);
            seen.push(text.clone());
        }
        assert_eq!(seen, vec!["=$A$1+1", "=A$1+1", "=$A1+1", "=A1+1"]);
        assert_eq!(step("=SUM(B2:C3)", 7), "=SUM($B$2:$C$3)");
        assert_eq!(step("=SUM($B$2:$C$3)", 14), "=SUM(B$2:C$3)", "at the end of it");
        assert_eq!(step("=Sheet2!A1", 9), "=Sheet2!$A$1");
        assert_eq!(step("='Q 1'!B2", 8), "='Q 1'!$B$2");
        assert_eq!(step("=SUM(A:A)", 6), "=SUM($A:$A)");
        assert_eq!(step("=SUM($A:$A)", 6), "=SUM(A:A)");
        assert_eq!(step("=SUM(3:3)", 6), "=SUM($3:$3)");
        assert!(cycle_reference("=SUM(1)", 5).is_none());
    }

    #[test]
    fn a_moved_formula_moves_its_relative_references() {
        assert_eq!(shift("=A1+$B$2+C$3+$D4", 1, 1), "=B2+$B$2+D$3+$D5");
        assert_eq!(shift("=SUM(Sheet2!A1:A3)", 0, 2), "=SUM(Sheet2!C1:C3)");
        assert_eq!(shift("=A1", -1, 0), "=#REF!");
        assert_eq!(shift("=SUM(A:A)", 5, 1), "=SUM(B:B)");
    }

    #[test]
    fn copied_formulas_have_the_same_key() {
        let home = |r, c| aos_core::CellRef::new(r, c);
        assert_eq!(relative_key("=A1*2", home(0, 1)), relative_key("=A2*2", home(1, 1)));
        assert_ne!(relative_key("=A1*2", home(0, 1)), relative_key("=A1*2", home(1, 1)));
        assert_eq!(relative_key("=$A$1", home(0, 1)), relative_key("=$A$1", home(5, 5)));
    }

    #[test]
    fn a_range_widens_keeping_its_anchors() {
        let to = aos_core::Range::parse("A1:A4").unwrap();
        assert_eq!(widen("=SUM($A$1:$A3)", 5..13, to).as_deref(), Some("=SUM($A$1:$A4)"));
        assert_eq!(col_index("AA"), Some(26));
        assert_eq!(col_index("A"), Some(0));
    }
}
