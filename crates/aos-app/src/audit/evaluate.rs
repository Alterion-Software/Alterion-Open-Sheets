//! Evaluate Formula: a formula worked out one part at a time, the part to be
//! worked out next underlined, as Excel's dialog does it.
//!
//! ```text
//!   =SUM(A1:A2)*B1      the first part due is a reference
//!       ^^^^^
//!   =SUM({1;2})*B1      then the next one
//!               ^^
//!   =SUM({1;2})*4       then the call, its arguments done
//!    ^^^^^^^^^^
//!   =3*4  ->  12
//! ```
//!
//! The formula is read into a tree of parts with their place in the text;
//! parts are due innermost first, left to right, and each is worked out by
//! an [`Evaluate`] from its own source text, so the stepping needs nothing
//! from the engine but values.

use std::ops::Range;

use aos_core::{Book, CellRef, Value};

use crate::autocomplete::syntax::{Kind, Tok, lex};

/// Works out a piece of formula source (without `=`) where the formula is.
pub trait Evaluate {
    /// The value of `src`, written as a formula would write it (a number,
    /// `"text"`, `TRUE`, `{1;2}`, `#N/A`), or `None` when it cannot say.
    fn eval(&self, src: &str) -> Option<String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Nothing to work out: a number, a string, an array constant.
    Literal,
    /// A reference or a name: its value.
    Value,
    /// A call or an operator: worked out once its operands are.
    Compute,
    /// Brackets: their content's value, with no step of their own.
    Paren,
}

#[derive(Debug, Clone)]
struct Node {
    part: Part,
    /// Bytes of the formula text, `=` included.
    span: Range<usize>,
    children: Vec<usize>,
}

/// One formula being stepped through.
#[derive(Debug, Clone)]
pub struct Evaluation {
    text: String,
    nodes: Vec<Node>,
    root: Option<usize>,
    /// Each part's value, once worked out.
    values: Vec<Option<String>>,
    /// Parts the evaluator could not work out: their parent is tried instead.
    gave_up: Vec<bool>,
}

impl Evaluation {
    /// Read `text` (with its `=`) into parts. Text that does not read as a
    /// formula is one part, the whole of it.
    pub fn new(text: &str) -> Self {
        let toks: Vec<Tok> = lex(text).into_iter().filter(|t| t.kind != Kind::Space).collect();
        let mut p = Parser { text, toks: &toks, at: 0, nodes: Vec::new() };
        let mut root = p.expr();
        if p.at < toks.len() || root.is_none() {
            p.nodes.clear();
            p.nodes.push(Node { part: Part::Compute, span: 1..text.len(), children: Vec::new() });
            root = Some(0);
        }
        let n = p.nodes.len();
        Evaluation { text: text.to_string(), nodes: p.nodes, root, values: vec![None; n], gave_up: vec![false; n] }
    }

    /// The part due next, innermost and leftmost first.
    fn next(&self) -> Option<usize> {
        let root = self.root?;
        self.due(root)
    }

    fn due(&self, id: usize) -> Option<usize> {
        if self.values[id].is_some() || self.gave_up[id] {
            return None;
        }
        let node = &self.nodes[id];
        if let Some(child) = node.children.iter().find_map(|&c| self.due(c)) {
            return Some(child);
        }
        match node.part {
            Part::Literal | Part::Paren => None,
            _ => Some(id),
        }
    }

    /// Whether the whole formula has been worked out.
    pub fn done(&self) -> bool {
        self.root.is_none_or(|root| self.values[root].is_some()) || self.next().is_none()
    }

    /// The final value, once there is one.
    pub fn result(&self) -> Option<&str> {
        self.root.and_then(|root| self.values[root].as_deref())
    }

    /// The source of the part due next, for Step In.
    pub fn next_source(&self) -> Option<&str> {
        self.next().map(|id| self.text[self.nodes[id].span.clone()].trim())
    }

    /// Work out the part due next. A part the evaluator cannot do is left
    /// for its parent; the last resort is the whole formula.
    pub fn step(&mut self, eval: &dyn Evaluate) {
        let Some(id) = self.next() else { return };
        let src = self.text[self.nodes[id].span.clone()].trim().to_string();
        match eval.eval(&src) {
            Some(value) => self.values[id] = Some(value),
            None => self.gave_up[id] = true,
        }
        self.settle();
    }

    /// Put a worked-out value in for the part due next, as Step Out does with
    /// the value it came back with.
    pub fn supply(&mut self, value: String) {
        if let Some(id) = self.next() {
            self.values[id] = Some(value);
            self.settle();
        }
    }

    /// Brackets take their content's value as soon as it has one.
    fn settle(&mut self) {
        for id in (0..self.nodes.len()).rev() {
            let node = &self.nodes[id];
            if node.part == Part::Paren
                && self.values[id].is_none()
                && let Some(&child) = node.children.first()
                && let Some(value) = self.values[child].clone()
            {
                self.values[id] = Some(value);
            }
        }
    }

    /// The formula as it stands, with the span of the part due next to
    /// underline.
    pub fn shown(&self) -> (String, Option<Range<usize>>) {
        let next = self.next();
        let mut out = String::from("=");
        let mut mark = None;
        if let Some(root) = self.root {
            self.render(root, next, &mut out, &mut mark);
        }
        (out, mark)
    }

    fn render(&self, id: usize, next: Option<usize>, out: &mut String, mark: &mut Option<Range<usize>>) {
        let start = out.len();
        let node = &self.nodes[id];
        if let Some(value) = &self.values[id] {
            out.push_str(value);
        } else {
            let mut at = node.span.start;
            for &child in &node.children {
                let span = &self.nodes[child].span;
                out.push_str(&self.text[at..span.start]);
                self.render(child, next, out, mark);
                at = span.end;
            }
            out.push_str(&self.text[at..node.span.end]);
        }
        if next == Some(id) {
            // Trimmed of the spaces round it, so only the part is underlined.
            let shown = &out[start..];
            let lead = shown.len() - shown.trim_start().len();
            let tail = shown.len() - shown.trim_end().len();
            *mark = Some(start + lead..out.len() - tail);
        }
    }
}


struct Parser<'a> {
    text: &'a str,
    toks: &'a [Tok],
    at: usize,
    nodes: Vec<Node>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    /// The operator at the cursor, if that is what is there.
    fn op(&self) -> Option<&str> {
        self.peek().filter(|t| t.kind == Kind::Op).map(|t| &self.text[t.span.clone()])
    }

    fn node(&mut self, part: Part, span: Range<usize>, children: Vec<usize>) -> usize {
        self.nodes.push(Node { part, span, children });
        self.nodes.len() - 1
    }

    fn expr(&mut self) -> Option<usize> {
        self.binary(0)
    }

    /// Excel's levels, loosest first: comparison, `&`, `+ -`, `* /`, `^`.
    fn binary(&mut self, level: usize) -> Option<usize> {
        const LEVELS: [&[&str]; 5] = [&["=", "<>", "<", ">", "<=", ">="], &["&"], &["+", "-"], &["*", "/"], &["^"]];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        while self.op().is_some_and(|op| LEVELS[level].contains(&op)) {
            self.at += 1;
            let right = self.binary(level + 1)?;
            let span = self.nodes[left].span.start..self.nodes[right].span.end;
            left = self.node(Part::Compute, span, vec![left, right]);
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<usize> {
        if let Some(start) = self.op().filter(|op| *op == "-" || *op == "+").and(self.peek().map(|t| t.span.start)) {
            self.at += 1;
            let inner = self.unary()?;
            let span = start..self.nodes[inner].span.end;
            return Some(self.node(Part::Compute, span, vec![inner]));
        }
        let mut inner = self.primary()?;
        while self.op() == Some("%") {
            let end = self.toks[self.at].span.end;
            self.at += 1;
            let span = self.nodes[inner].span.start..end;
            inner = self.node(Part::Compute, span, vec![inner]);
        }
        Some(inner)
    }

    fn primary(&mut self) -> Option<usize> {
        let t = self.peek()?.clone();
        self.at += 1;
        match t.kind {
            Kind::Number | Kind::Str | Kind::Bool | Kind::Error => Some(self.node(Part::Literal, t.span, Vec::new())),
            Kind::Ref | Kind::Name | Kind::Structured => Some(self.node(Part::Value, t.span, Vec::new())),
            Kind::Func => {
                if self.peek()?.kind != Kind::Open {
                    return None;
                }
                self.at += 1;
                let mut args = Vec::new();
                let mut first = true;
                loop {
                    let kind = self.peek()?.kind;
                    if kind == Kind::Close && first && args.is_empty() {
                        self.at += 1;
                        break;
                    }
                    first = false;
                    // An empty argument, `IF(A1,,2)`, is nothing to work out.
                    if !matches!(kind, Kind::Sep | Kind::Close) {
                        args.push(self.expr()?);
                    }
                    match self.peek()?.kind {
                        Kind::Sep => self.at += 1,
                        Kind::Close => {
                            self.at += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
                let end = self.toks[self.at - 1].span.end;
                Some(self.node(Part::Compute, t.span.start..end, args))
            }
            Kind::Open => {
                let inner = self.expr()?;
                if self.peek()?.kind != Kind::Close {
                    return None;
                }
                let end = self.toks[self.at].span.end;
                self.at += 1;
                Some(self.node(Part::Paren, t.span.start..end, vec![inner]))
            }
            Kind::BraceOpen => {
                while self.peek()?.kind != Kind::BraceClose {
                    self.at += 1;
                }
                let end = self.toks[self.at].span.end;
                self.at += 1;
                Some(self.node(Part::Literal, t.span.start..end, Vec::new()))
            }
            _ => None,
        }
    }
}

/// A value as a formula writes it.
pub fn literal(value: &Value, date1904: bool) -> String {
    match value {
        Value::Empty => "0".into(),
        Value::Number(_) => aos_core::numfmt::format_value(value, "General", date1904).text,
        Value::Text(t) => format!("\"{}\"", t.replace('"', "\"\"")),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Error(e) => e.as_str().into(),
    }
}

/// What the workbook can work out today: values of references, names and
/// constants, and the whole formula of a cell (its calculated value). Other
/// parts give up and are worked out with their parent.
pub struct BookEval<'a> {
    pub book: &'a Book,
    pub sheet: usize,
    pub cell: CellRef,
}

impl Evaluate for BookEval<'_> {
    fn eval(&self, src: &str) -> Option<String> {
        self.value_of(src, 0)
    }
}

impl BookEval<'_> {
    fn value_of(&self, src: &str, depth: u8) -> Option<String> {
        let src = src.trim();
        let date1904 = self.book.date1904();
        let own = self.book.sheets().get(self.sheet)?.get(self.cell).and_then(|c| c.formula.as_deref());
        if own.is_some_and(|f| f.trim() == src) {
            return Some(literal(self.book.value(self.sheet, self.cell), date1904));
        }
        let text = format!("={src}");
        let toks: Vec<Tok> = lex(&text).into_iter().filter(|t| t.kind != Kind::Space).collect();
        let [tok] = toks.as_slice() else { return None };
        match tok.kind {
            Kind::Number | Kind::Str | Kind::Bool | Kind::Error => Some(src.to_string()),
            Kind::Ref => {
                let (_, sheet, range) = aos_core::formula::references(src).into_iter().next()?;
                let sheet = match sheet {
                    Some(name) => self.book.sheet_index(&name)?,
                    None => self.sheet,
                };
                Some(self.range_literal(sheet, range))
            }
            Kind::Name if depth < 8 => {
                let name = self
                    .book
                    .names()
                    .iter()
                    .filter(|n| n.name.eq_ignore_ascii_case(src) && n.scope.is_none_or(|s| s == self.sheet))
                    .min_by_key(|n| n.scope.is_none())?;
                self.value_of(&name.refers_to, depth + 1)
            }
            _ => None,
        }
    }

    /// One cell's value, or an array constant of a range's: `{1,2;3,4}`.
    fn range_literal(&self, sheet: usize, range: aos_core::Range) -> String {
        let date1904 = self.book.date1904();
        if range.start == range.end {
            return literal(self.book.value(sheet, range.start), date1904);
        }
        if range.area() > 400 {
            return range.a1();
        }
        let rows: Vec<String> = (range.start.row..=range.end.row)
            .map(|r| {
                (range.start.col..=range.end.col)
                    .map(|c| literal(self.book.value(sheet, CellRef::new(r, c)), date1904))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect();
        format!("{{{}}}", rows.join(";"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Values for the parts the tests step through, by their source.
    struct Table(HashMap<&'static str, &'static str>);

    impl Evaluate for Table {
        fn eval(&self, src: &str) -> Option<String> {
            self.0.get(src).map(|v| v.to_string())
        }
    }

    fn run(text: &str, table: &[(&'static str, &'static str)]) -> Vec<String> {
        let eval = Table(table.iter().copied().collect());
        let mut e = Evaluation::new(text);
        let mut seen = Vec::new();
        while !e.done() {
            let (shown, mark) = e.shown();
            let mark = mark.unwrap();
            seen.push(format!("{}[{}]{}", &shown[..mark.start], &shown[mark.clone()], &shown[mark.end..]));
            e.step(&eval);
        }
        seen.push(e.result().unwrap_or("?").to_string());
        seen
    }

    #[test]
    fn a_formula_is_worked_out_innermost_first() {
        let steps = run(
            "=SUM(A1:A2)*B1",
            &[("A1:A2", "{1;2}"), ("B1", "4"), ("SUM(A1:A2)", "3"), ("SUM(A1:A2)*B1", "12")],
        );
        assert_eq!(steps, vec!["=SUM([A1:A2])*B1", "=[SUM({1;2})]*B1", "=3*[B1]", "=[3*4]", "12"]);
    }

    #[test]
    fn operators_keep_excel_precedence_and_brackets_take_no_step() {
        let steps = run("=(1+2)*3^2", &[("1+2", "3"), ("3^2", "9"), ("(1+2)*3^2", "27")]);
        assert_eq!(steps, vec!["=([1+2])*3^2", "=3*[3^2]", "=[3*9]", "27"]);
        let steps = run("=1+2*3", &[("2*3", "6"), ("1+2*3", "7")]);
        assert_eq!(steps, vec!["=1+[2*3]", "=[1+6]", "7"]);
    }

    #[test]
    fn a_part_that_cannot_be_worked_out_goes_with_its_parent() {
        let steps = run("=IF(A1>0, \"yes\", \"no\")", &[("A1", "5"), ("IF(A1>0, \"yes\", \"no\")", "\"yes\"")]);
        assert_eq!(steps, vec!["=IF([A1]>0, \"yes\", \"no\")", "=IF([5>0], \"yes\", \"no\")", "=[IF(5>0, \"yes\", \"no\")]", "\"yes\""]);
    }

    #[test]
    fn calls_without_arguments_and_with_empty_ones_read() {
        let steps = run("=TODAY()+IF(A1,,2)", &[("TODAY()", "45000"), ("A1", "TRUE")]);
        assert_eq!(steps[0], "=[TODAY()]+IF(A1,,2)");
        assert_eq!(steps[1], "=45000+IF([A1],,2)");
    }

    #[test]
    fn the_workbook_supplies_values_and_the_cell_its_result() {
        let mut book = Book::new();
        let at = |a: &str| CellRef::parse(a).unwrap();
        book.set_input(0, at("A1"), "2").unwrap();
        book.set_input(0, at("A2"), "hi").unwrap();
        book.set_input(0, at("B1"), "=A1*10+LEN(A2)").unwrap();
        book.define_name("Two", "Sheet1!$A$1").unwrap();
        let eval = BookEval { book: &book, sheet: 0, cell: at("B1") };
        assert_eq!(eval.eval("A1").as_deref(), Some("2"));
        assert_eq!(eval.eval("A2").as_deref(), Some("\"hi\""));
        assert_eq!(eval.eval("A1:A2").as_deref(), Some("{2;\"hi\"}"));
        assert_eq!(eval.eval("Two").as_deref(), Some("2"));
        assert_eq!(eval.eval("A1*10+LEN(A2)").as_deref(), Some("22"));
        assert_eq!(eval.eval("LEN(A2)"), None, "a part on its own needs the engine");
        let mut e = Evaluation::new("=A1*10+LEN(A2)");
        while !e.done() {
            e.step(&eval);
        }
        assert_eq!(e.result(), Some("22"));
    }
}
