//! Rich text: runs of differently formatted text inside one cell.
//!
//! An .xlsx keeps them as `<r>` runs in a shared string or an inline string;
//! each run either has a font of its own (`<rPr>`) or is in the cell's font.
//! They are read and written back; the grid paints them run by run.

use serde::{Deserialize, Serialize};

use crate::style::{Rgb, Style};

/// The runs of one cell's text, in order. Their texts joined are the cell's
/// text value.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct RichText {
    pub runs: Vec<Run>,
}

impl RichText {
    /// Whether these runs are still the text a cell holds. A value edited
    /// after it was read no longer matches, and its runs no longer apply.
    pub fn matches(&self, text: &str) -> bool {
        let mut rest = text;
        for r in &self.runs {
            match rest.strip_prefix(r.text.as_str()) {
                Some(tail) => rest = tail,
                None => return false,
            }
        }
        rest.is_empty()
    }
}

/// One run: its text, and its font when it has one of its own.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Run {
    pub text: String,
    /// None: the run is in the cell's own font.
    pub font: Option<RunFont>,
}

/// Raised or lowered text.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Script {
    #[default]
    Baseline,
    Superscript,
    Subscript,
}

/// A run's own font. In the file a run's font is complete: what it does not
/// name is the workbook's default, not the cell's.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct RunFont {
    /// None is the workbook's default font.
    pub name: Option<String>,
    /// Points; None is 11.
    pub size: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<Rgb>,
    pub script: Script,
}

impl RunFont {
    /// The cell style `base` with this run's font in place of its own, for
    /// painting a run and for writing it.
    pub fn over(&self, base: &Style) -> Style {
        Style {
            font: self.name.clone(),
            size: self.size,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            strike: self.strike,
            color: self.color,
            ..base.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_match_their_text_and_lay_a_font_over_the_cell() {
        let r = RichText {
            runs: vec![
                Run { text: "ab".into(), font: None },
                Run { text: "cd".into(), font: Some(RunFont { bold: true, ..RunFont::default() }) },
            ],
        };
        assert!(r.matches("abcd"));
        assert!(!r.matches("abc"));
        assert!(!r.matches("abcde"));
        let base = Style { italic: true, fill: Some(1), ..Style::default() };
        let st = r.runs[1].font.as_ref().map(|f| f.over(&base)).unwrap_or_default();
        assert!(st.bold && !st.italic);
        assert_eq!(st.fill, Some(1));
    }
}
