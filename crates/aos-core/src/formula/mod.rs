//! The formula engine: lexing, parsing, evaluation, the functions, and the
//! rewriting of references when the workbook changes shape.
//!
//! The dependency graph that decides what to recalculate lives in
//! `crate::calc`; this module only knows how to read and run one formula.

pub(crate) mod array;
pub(crate) mod criteria;
pub(crate) mod eval;
pub(crate) mod functions;
pub(crate) mod lexer;
pub(crate) mod parser;
pub(crate) mod rewrite;
pub(crate) mod stats;
pub(crate) mod structured;
pub(crate) mod text_more;

pub use functions::FUNCTIONS;

use crate::addr::Range;
use lexer::{Tok, tokenize_partial};

/// The references in formula source (without '='), for colouring them in the
/// editor and outlining them on the grid: the byte span of each, the sheet it
/// names if any, and the range. Works on a formula still being typed.
pub fn references(src: &str) -> Vec<(std::ops::Range<usize>, Option<String>, Range)> {
    tokenize_partial(src)
        .into_iter()
        .filter_map(|t| match t.tok {
            Tok::Ref(sheet, area) => Some((t.span, sheet, area.range())),
            _ => None,
        })
        .collect()
}

/// Whether formula source parses, and the message when it does not. Sheet
/// and defined names are not checked here; they evaluate to #REF! and #NAME?.
pub fn check(src: &str) -> Result<(), String> {
    struct Lenient;
    impl parser::Resolver for Lenient {
        fn sheet_index(&self, _: &str) -> Option<usize> {
            Some(0)
        }
        fn name(&self, _: &str, _: usize, _: u32) -> Option<parser::Expr> {
            Some(parser::Expr::Num(0.0))
        }
    }
    parser::parse(src, 0, &Lenient, 0).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_for_the_editor() {
        let refs = references("SUM(A1:B2, 'Q 1'!C3) + D");
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].0, 4..9);
        assert_eq!(refs[0].2.a1(), "A1:B2");
        assert_eq!(refs[1].1.as_deref(), Some("Q 1"));
        assert_eq!(references("SUM(A1, \"unterminated").len(), 1);
        assert!(check("SUM(1,2)").is_ok());
        assert!(check("SUM(1,").is_err());
    }
}
