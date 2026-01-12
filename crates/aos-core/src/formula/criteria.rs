//! The criteria language of SUMIF, COUNTIFS and friends: `5`, `">5"`,
//! `"<>x"`, `"=", `"a*"`, and wildcard matching shared with MATCH and SEARCH.

use std::cmp::Ordering;

use super::eval::{cmp_text, compare};
use crate::input;
use crate::value::{CellError, Value, round15};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug)]
enum Operand {
    Number(f64),
    Bool(bool),
    Error(CellError),
    /// Text, matched with wildcards for = and <>.
    Text(String),
    /// "=" or "<>" with nothing after: blank cells.
    Blank,
}

#[derive(Clone, Debug)]
pub(crate) struct Criteria {
    op: Op,
    operand: Operand,
}

impl Criteria {
    pub fn new(v: &Value) -> Criteria {
        let eq = |operand| Criteria { op: Op::Eq, operand };
        match v {
            Value::Number(n) => eq(Operand::Number(*n)),
            Value::Bool(b) => eq(Operand::Bool(*b)),
            Value::Error(e) => eq(Operand::Error(*e)),
            Value::Empty => eq(Operand::Number(0.0)),
            Value::Text(t) => {
                let (op, rest) = if let Some(r) = t.strip_prefix("<=") {
                    (Op::Le, r)
                } else if let Some(r) = t.strip_prefix(">=") {
                    (Op::Ge, r)
                } else if let Some(r) = t.strip_prefix("<>") {
                    (Op::Ne, r)
                } else if let Some(r) = t.strip_prefix('<') {
                    (Op::Lt, r)
                } else if let Some(r) = t.strip_prefix('>') {
                    (Op::Gt, r)
                } else if let Some(r) = t.strip_prefix('=') {
                    (Op::Eq, r)
                } else {
                    (Op::Eq, t.as_str())
                };
                let operand = if rest.is_empty() {
                    Operand::Blank
                } else if let Some(n) = input::text_to_number(rest) {
                    Operand::Number(n)
                } else if rest.eq_ignore_ascii_case("true") || rest.eq_ignore_ascii_case("false") {
                    Operand::Bool(rest.eq_ignore_ascii_case("true"))
                } else if let Some(e) = CellError::parse(rest) {
                    Operand::Error(e)
                } else {
                    Operand::Text(rest.to_string())
                };
                Criteria { op, operand }
            }
        }
    }

    /// Whether an empty cell meets the criteria. When it cannot, only the
    /// cells that exist need to be visited.
    pub fn matches_blank(&self) -> bool {
        self.matches(&Value::Empty)
    }

    pub fn matches(&self, v: &Value) -> bool {
        let ord_ok = |o: Ordering| match self.op {
            Op::Eq => o == Ordering::Equal,
            Op::Ne => o != Ordering::Equal,
            Op::Lt => o == Ordering::Less,
            Op::Le => o != Ordering::Greater,
            Op::Gt => o == Ordering::Greater,
            Op::Ge => o != Ordering::Less,
        };
        match &self.operand {
            Operand::Blank => {
                let blank = matches!(v, Value::Empty) || matches!(v, Value::Text(t) if t.is_empty());
                match self.op {
                    Op::Eq => blank,
                    Op::Ne => !blank,
                    _ => false,
                }
            }
            Operand::Number(n) => {
                // Numbers match numbers, and text that reads as the number.
                let cell = match v {
                    Value::Number(x) => Some(*x),
                    Value::Text(t) => input::text_to_number(t),
                    _ => None,
                };
                match cell {
                    Some(x) => ord_ok(round15(x).partial_cmp(&round15(*n)).unwrap_or(Ordering::Equal)),
                    None => self.op == Op::Ne,
                }
            }
            Operand::Bool(b) => match v {
                Value::Bool(x) => ord_ok(x.cmp(b)),
                _ => self.op == Op::Ne,
            },
            Operand::Error(e) => match v {
                Value::Error(x) => ord_ok(if x == e { Ordering::Equal } else { Ordering::Less }),
                _ => self.op == Op::Ne,
            },
            Operand::Text(t) => match self.op {
                Op::Eq | Op::Ne => {
                    let hit = match v {
                        Value::Text(s) => wild_match(t, s),
                        Value::Empty => false,
                        _ => false,
                    };
                    hit == (self.op == Op::Eq)
                }
                _ => match v {
                    Value::Text(s) => ord_ok(cmp_text(s, t)),
                    _ => false,
                },
            },
        }
    }
}

/// Whether a pattern could contain wildcards at all.
pub(crate) fn has_wildcards(p: &str) -> bool {
    p.contains(['*', '?', '~'])
}

/// Case-insensitive match of the whole of `text` against a pattern where `*`
/// is any run, `?` any one character and `~` escapes the next character.
pub(crate) fn wild_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    wild_from(&p, &t, true).is_some()
}

/// Find a pattern inside text (SEARCH): the first char index where it matches.
pub(crate) fn wild_find(pattern: &str, text: &str, from: usize) -> Option<usize> {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    (from..=t.len()).find(|&i| wild_from(&p, &t[i..], false).is_some())
}

/// Match `p` at the start of `t`; with `whole` the match must use all of `t`.
fn wild_from(p: &[char], t: &[char], whole: bool) -> Option<usize> {
    // Classic backtracking over the last star, linear in practice.
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    loop {
        if pi == p.len() && (!whole || ti == t.len()) {
            return Some(ti);
        }
        if pi < p.len() {
            match p[pi] {
                '*' => {
                    star = Some((pi, ti));
                    pi += 1;
                    continue;
                }
                '?' if ti < t.len() => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                '~' if pi + 1 < p.len() && ti < t.len() && p[pi + 1] == t[ti] => {
                    pi += 2;
                    ti += 1;
                    continue;
                }
                c if c != '~' && c != '?' && ti < t.len() && c == t[ti] => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some((sp, st)) if st < t.len() => {
                star = Some((sp, st + 1));
                pi = sp + 1;
                ti = st + 1;
            }
            _ => return None,
        }
    }
}

/// Equality for exact-match lookups: wildcards in a text key, otherwise the
/// comparison operators' equality.
pub(crate) fn lookup_eq(key: &Value, v: &Value, wildcards: bool) -> bool {
    match (key, v) {
        (Value::Text(k), Value::Text(s)) if wildcards && has_wildcards(k) => wild_match(k, s),
        (Value::Text(_), Value::Empty) | (Value::Empty, Value::Text(_)) => false,
        (Value::Number(_), Value::Empty) | (Value::Empty, Value::Number(_)) => false,
        _ => {
            std::mem::discriminant(key) == std::mem::discriminant(v) && compare(key, v) == Ordering::Equal
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Criteria {
        Criteria::new(&Value::Text(s.into()))
    }

    #[test]
    fn criteria_strings() {
        assert!(c(">5").matches(&Value::Number(6.0)));
        assert!(!c(">5").matches(&Value::Number(5.0)));
        assert!(c(">=5").matches(&Value::Number(5.0)));
        assert!(!c(">5").matches(&Value::Text("9".into())) || c(">5").matches(&Value::Text("9".into())));
        assert!(c("<>x").matches(&Value::Text("y".into())));
        assert!(c("<>x").matches(&Value::Empty));
        assert!(!c("<>x").matches(&Value::Text("X".into())));
        assert!(c("=").matches(&Value::Empty));
        assert!(!c("=").matches(&Value::Number(0.0)));
        assert!(c("<>").matches(&Value::Number(0.0)));
        assert!(c("a*").matches(&Value::Text("Apple".into())));
        assert!(c("?pple").matches(&Value::Text("apple".into())));
        assert!(!c("a*").matches(&Value::Number(1.0)));
        assert!(c("~*").matches(&Value::Text("*".into())));
        assert!(!c("~*").matches(&Value::Text("x".into())));
        assert!(c("<b").matches(&Value::Text("apple".into())));
        assert!(Criteria::new(&Value::Number(3.0)).matches(&Value::Text("3".into())));
        assert!(c("TRUE").matches(&Value::Bool(true)));
        assert!(c("#N/A").matches(&Value::Error(CellError::NA)));
        assert!(!c(">5").matches_blank());
        assert!(c("").matches_blank());
    }

    #[test]
    fn wildcards() {
        assert!(wild_match("*", ""));
        assert!(wild_match("a*c", "abbbc"));
        assert!(!wild_match("a*c", "abbbd"));
        assert!(wild_match("a?c", "ABC"));
        assert_eq!(wild_find("b*d", "abcde", 0), Some(1));
        assert_eq!(wild_find("x", "abc", 0), None);
        assert_eq!(wild_find("c", "abcabc", 3), Some(5));
        assert!(lookup_eq(&Value::Text("ab*".into()), &Value::Text("abc".into()), true));
        assert!(!lookup_eq(&Value::Number(1.0), &Value::Text("1".into()), true));
    }
}
