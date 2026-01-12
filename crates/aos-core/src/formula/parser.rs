//! Tokens into an expression tree, with Excel's operator precedence.
//!
//! From loosest to tightest: comparisons, `&`, `+ -`, `* /`, `^`, postfix `%`,
//! prefix `-`, and the range operator `:`. Prefix minus binding tighter than
//! `^` is why Excel answers 4 for `-2^2`. Sheet names and defined names are
//! resolved while parsing, so the tree only holds sheet indices and plain
//! references, which is what the evaluator and the dependency graph want.

use std::rc::Rc;

use super::eval::Array;
use super::functions::{self, FnImpl};
use super::lexer::{Tok, Token, tokenize};
use crate::addr::Range;
use crate::value::{CellError, Value};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// The range operator, `A1:INDEX(...)`.
    Range,
}

#[derive(Clone, Debug)]
pub(crate) enum Expr {
    Num(f64),
    Str(Rc<str>),
    Bool(bool),
    Err(CellError),
    /// A reference into a sheet, by index.
    Ref(usize, Range),
    Array(Rc<Array>),
    Neg(Box<Expr>),
    Pct(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Call(FnImpl, Vec<Expr>),
    /// An argument left out, as in `IF(A1,,2)`.
    Missing,
}

impl Expr {
    /// Every reference the expression reads, for the dependency graph.
    pub fn refs(&self, out: &mut Vec<(usize, Range)>) {
        match self {
            Expr::Ref(s, r) => out.push((*s, *r)),
            Expr::Neg(e) | Expr::Pct(e) => e.refs(out),
            Expr::Bin(_, a, b) => {
                a.refs(out);
                b.refs(out);
            }
            Expr::Call(_, args) => args.iter().for_each(|a| a.refs(out)),
            _ => {}
        }
    }
}

/// What the parser needs from the workbook.
pub(crate) trait Resolver {
    fn sheet_index(&self, name: &str) -> Option<usize>;
    /// The expression a defined name stands for, seen from `sheet`.
    fn name(&self, name: &str, sheet: usize, depth: u32) -> Option<Expr>;
}

/// A parsed formula and whether it must be recalculated every time.
pub(crate) struct Parsed {
    pub expr: Expr,
    pub volatile: bool,
}

/// Parse formula source (without '=') as seen from `sheet`.
pub(crate) fn parse(src: &str, sheet: usize, res: &dyn Resolver, depth: u32) -> Result<Parsed, String> {
    let tokens = tokenize(src)?;
    if tokens.is_empty() {
        return Err("The formula is empty.".into());
    }
    let mut p = Parser { tokens, pos: 0, sheet, res, volatile: false, depth };
    let expr = p.expr(0)?;
    if p.pos < p.tokens.len() {
        return Err(format!("Unexpected \"{}\" in the formula.", p.describe(p.pos, src)));
    }
    Ok(Parsed { expr, volatile: p.volatile })
}

struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    sheet: usize,
    res: &'a dyn Resolver,
    volatile: bool,
    depth: u32,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos).map(|t| &t.tok)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.tokens.get(self.pos).map(|t| t.tok.clone());
        self.pos += 1;
        t
    }

    fn describe(&self, i: usize, src: &str) -> String {
        self.tokens.get(i).map(|t| src[t.span.clone()].to_string()).unwrap_or_default()
    }

    fn expect(&mut self, want: Tok, what: &str) -> Result<(), String> {
        match self.next() {
            Some(t) if t == want => Ok(()),
            _ => Err(format!("Expected {what}.")),
        }
    }

    fn expr(&mut self, min_bp: u8) -> Result<Expr, String> {
        let mut lhs = self.prefix()?;
        while let Some(Tok::Op(op)) = self.peek() {
            let op = *op;
            if op == "%" {
                if 6 < min_bp {
                    break;
                }
                self.pos += 1;
                lhs = Expr::Pct(Box::new(lhs));
                continue;
            }
            let (lbp, rbp, bin) = match op {
                "=" => (1, 2, BinOp::Eq),
                "<>" => (1, 2, BinOp::Ne),
                "<" => (1, 2, BinOp::Lt),
                "<=" => (1, 2, BinOp::Le),
                ">" => (1, 2, BinOp::Gt),
                ">=" => (1, 2, BinOp::Ge),
                "&" => (2, 3, BinOp::Concat),
                "+" => (3, 4, BinOp::Add),
                "-" => (3, 4, BinOp::Sub),
                "*" => (4, 5, BinOp::Mul),
                "/" => (4, 5, BinOp::Div),
                "^" => (5, 6, BinOp::Pow),
                ":" => (8, 9, BinOp::Range),
                _ => break,
            };
            if lbp < min_bp {
                break;
            }
            self.pos += 1;
            let rhs = self.expr(rbp)?;
            lhs = Expr::Bin(bin, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn prefix(&mut self) -> Result<Expr, String> {
        let Some(tok) = self.next() else {
            return Err("The formula ends too early.".into());
        };
        Ok(match tok {
            Tok::Number(n) => Expr::Num(n),
            Tok::Str(s) => Expr::Str(s.into()),
            Tok::Bool(b) => Expr::Bool(b),
            Tok::Error(e) => Expr::Err(e),
            Tok::Ref(sheet, area) => match sheet {
                None => Expr::Ref(self.sheet, area.range()),
                Some(name) => match self.res.sheet_index(&name) {
                    Some(i) => Expr::Ref(i, area.range()),
                    None => Expr::Err(CellError::Ref),
                },
            },
            Tok::Name(n) => {
                if self.depth > 8 {
                    Expr::Err(CellError::Name)
                } else {
                    self.res.name(&n, self.sheet, self.depth + 1).unwrap_or(Expr::Err(CellError::Name))
                }
            }
            Tok::Func(name) => self.call(&name)?,
            Tok::LParen => {
                let e = self.expr(0)?;
                self.expect(Tok::RParen, "a closing parenthesis")?;
                e
            }
            Tok::LBrace => self.array()?,
            Tok::Op("-") => Expr::Neg(Box::new(self.expr(7)?)),
            Tok::Op("+") => self.expr(7)?,
            Tok::RParen => return Err("A parenthesis closes with nothing inside.".into()),
            Tok::Comma | Tok::Semi => return Err("A value is missing before a comma.".into()),
            other => return Err(format!("Unexpected {}.", describe_tok(&other))),
        })
    }

    fn call(&mut self, name: &str) -> Result<Expr, String> {
        self.expect(Tok::LParen, "'(' after the function name")?;
        let mut args = Vec::new();
        if self.peek() == Some(&Tok::RParen) {
            self.pos += 1;
        } else {
            loop {
                match self.peek() {
                    Some(Tok::Comma) | Some(Tok::RParen) => args.push(Expr::Missing),
                    None => return Err(format!("{name}( is missing its closing parenthesis.")),
                    _ => args.push(self.expr(0)?),
                }
                match self.next() {
                    Some(Tok::Comma) => continue,
                    Some(Tok::RParen) => break,
                    _ => return Err(format!("{name}( is missing its closing parenthesis.")),
                }
            }
        }
        let upper = name.to_ascii_uppercase();
        let bare = upper.trim_start_matches("_XLFN.").trim_start_matches("_XLWS.");
        match functions::lookup(bare) {
            Some((f, volatile)) => {
                self.volatile |= volatile;
                if let Some(err) = functions::check_arity(bare, args.len()) {
                    return Err(err);
                }
                Ok(Expr::Call(f, args))
            }
            None => Ok(Expr::Err(CellError::Name)),
        }
    }

    fn array(&mut self) -> Result<Expr, String> {
        let mut rows: Vec<Vec<Value>> = vec![Vec::new()];
        loop {
            let neg = if self.peek() == Some(&Tok::Op("-")) {
                self.pos += 1;
                true
            } else {
                false
            };
            let v = match self.next() {
                Some(Tok::Number(n)) => Value::Number(if neg { -n } else { n }),
                Some(Tok::Str(s)) if !neg => Value::Text(s),
                Some(Tok::Bool(b)) if !neg => Value::Bool(b),
                Some(Tok::Error(e)) if !neg => Value::Error(e),
                _ => return Err("An array may only hold numbers, text, TRUE/FALSE and errors.".into()),
            };
            rows.last_mut().expect("there is always a row").push(v);
            match self.next() {
                Some(Tok::Comma) => {}
                Some(Tok::Semi) => rows.push(Vec::new()),
                Some(Tok::RBrace) => break,
                _ => return Err("An array is missing its closing brace.".into()),
            }
        }
        let cols = rows[0].len();
        if rows.iter().any(|r| r.len() != cols) {
            return Err("Every row of an array needs the same number of values.".into());
        }
        let data = rows.into_iter().flatten().collect::<Vec<_>>();
        Ok(Expr::Array(Rc::new(Array { rows: data.len() / cols.max(1), cols, data })))
    }
}

fn describe_tok(t: &Tok) -> String {
    match t {
        Tok::Op(o) => format!("'{o}'"),
        Tok::RBrace => "'}'".into(),
        _ => "token".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoNames;
    impl Resolver for NoNames {
        fn sheet_index(&self, name: &str) -> Option<usize> {
            (name == "Data").then_some(1)
        }
        fn name(&self, _: &str, _: usize, _: u32) -> Option<Expr> {
            None
        }
    }

    fn shape(e: &Expr) -> String {
        match e {
            Expr::Num(n) => n.to_string(),
            Expr::Neg(x) => format!("(-{})", shape(x)),
            Expr::Pct(x) => format!("({}%)", shape(x)),
            Expr::Bin(op, a, b) => format!("({} {:?} {})", shape(a), op, shape(b)),
            Expr::Ref(s, r) => format!("{s}!{}", r.a1()),
            Expr::Err(e) => e.as_str().to_string(),
            Expr::Call(_, a) => format!("f({})", a.iter().map(shape).collect::<Vec<_>>().join(",")),
            Expr::Missing => "_".into(),
            _ => "?".into(),
        }
    }

    fn p(src: &str) -> String {
        shape(&parse(src, 0, &NoNames, 0).unwrap().expr)
    }

    #[test]
    fn precedence() {
        assert_eq!(p("-2^2"), "((-2) Pow 2)");
        assert_eq!(p("1+2*3"), "(1 Add (2 Mul 3))");
        assert_eq!(p("2^3^2"), "((2 Pow 3) Pow 2)");
        assert_eq!(p("1+2&3"), "((1 Add 2) Concat 3)");
        assert_eq!(p("1&2=3"), "((1 Concat 2) Eq 3)");
        assert_eq!(p("50%*2"), "((50%) Mul 2)");
        assert_eq!(p("2^50%"), "(2 Pow (50%))");
        assert_eq!(p("(1+2)*3"), "((1 Add 2) Mul 3)");
        assert_eq!(p("1-2-3"), "((1 Sub 2) Sub 3)");
        assert_eq!(p("Data!A1+B2"), "(1!A1 Add 0!B2)");
        assert_eq!(p("Nope!A1"), "#REF!");
        assert_eq!(p("IF(A1,,2)"), "f(0!A1,_,2)");
        assert_eq!(p("NOSUCH(1)"), "#NAME?");
        assert_eq!(p("unknown_name+1"), "(#NAME? Add 1)");
    }

    #[test]
    fn errors() {
        for bad in ["1+", "(1", "SUM(1,2", "1)", "*2", "{1,2;3}", "SUM(1 2)", ""] {
            assert!(parse(bad, 0, &NoNames, 0).is_err(), "{bad} should not parse");
        }
        assert!(parse("PI(1)", 0, &NoNames, 0).is_err());
        assert!(parse("ROUND(1)", 0, &NoNames, 0).is_err());
        assert!(parse("RAND()", 0, &NoNames, 0).unwrap().volatile);
        assert!(!parse("SUM(1)", 0, &NoNames, 0).unwrap().volatile);
        assert!(parse("_xlfn.XLOOKUP(1,A1:A2,B1:B2)", 0, &NoNames, 0).is_ok());
    }
}
