//! Cell formatting, and the table that interns it.
//!
//! A workbook typically has a million cells and a few dozen distinct looks, so
//! a cell carries a `StyleId` and the styles themselves live once in the book.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

/// A colour as 0xRRGGBB.
pub type Rgb = u32;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum HAlign {
    #[default]
    General,
    Left,
    Center,
    Right,
    Fill,
    Justify,
    CenterAcross,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum VAlign {
    Top,
    Center,
    #[default]
    Bottom,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum BorderStyle {
    #[default]
    None,
    Thin,
    Medium,
    Thick,
    Dashed,
    Dotted,
    Double,
    Hair,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Border {
    pub style: BorderStyle,
    pub color: Option<Rgb>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Borders {
    pub left: Border,
    pub right: Border,
    pub top: Border,
    pub bottom: Border,
}

/// The font a new workbook is set in, as the application gives it at start up.
static DEFAULT_FONT: OnceLock<String> = OnceLock::new();

/// Name the font new workbooks are set in. The application calls this once,
/// before any workbook is made, with the machine's own sans serif; the first
/// call wins.
///
/// Settable rather than named here, because this crate cannot ask the machine
/// what it has and must not guess: Calibri was the guess, and most machines
/// that are not running Windows do not have it.
pub fn set_default_font(name: &str) {
    let _ = DEFAULT_FONT.set(name.to_string());
}

/// The font a new workbook is set in: what [`set_default_font`] was given, or
/// `sans-serif` when nothing was, which every text system resolves and which
/// keeps this crate's own tests from depending on the machine they run on.
pub fn default_font() -> &'static str {
    DEFAULT_FONT.get().map_or("sans-serif", String::as_str)
}

/// Everything about how a cell looks. The default value is the default cell:
/// General, the workbook's default font at 11 points, black, no fill, bottom
/// aligned.
#[derive(Clone, Debug, Default)]
pub struct Style {
    /// "" and "General" both mean General.
    pub num_fmt: String,
    /// None is the workbook's default font, which [`crate::Book::default_font`] names.
    pub font: Option<String>,
    /// Points; None is 11.
    pub size: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<Rgb>,
    pub fill: Option<Rgb>,
    pub h_align: HAlign,
    pub v_align: VAlign,
    pub wrap: bool,
    pub indent: u8,
    pub borders: Borders,
    /// Format Cells > Protection > Locked, cleared. Cells are locked unless
    /// they say otherwise, which only matters once the sheet is protected.
    pub unlocked: bool,
    /// Format Cells > Protection > Hidden: on a protected sheet the formula
    /// bar does not show the cell's formula.
    pub hidden: bool,
}

/// Everything that makes two styles the same, in a form that has Eq and Hash.
type StyleKey<'a> = (&'a str, &'a Option<String>, Option<u32>, [bool; 7], Option<Rgb>, Option<Rgb>, HAlign, VAlign, u8, Borders);

impl Style {
    /// The number format with "General" folded into "".
    pub fn format_code(&self) -> &str {
        if self.num_fmt.eq_ignore_ascii_case("general") { "" } else { &self.num_fmt }
    }

    /// The size in points, with the default filled in.
    pub fn points(&self) -> f32 {
        self.size.unwrap_or(11.0)
    }

    /// The fields compared and hashed. The size is compared by its bits so
    /// that a style is always equal to itself and can key a map.
    fn key(&self) -> StyleKey<'_> {
        (
            self.format_code(),
            &self.font,
            self.size.map(f32::to_bits),
            [self.bold, self.italic, self.underline, self.strike, self.wrap, self.unlocked, self.hidden],
            self.color,
            self.fill,
            self.h_align,
            self.v_align,
            self.indent,
            self.borders,
        )
    }
}

impl PartialEq for Style {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Style {}

impl Hash for Style {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

/// An interned style. 0 is always the default style.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct StyleId(pub u32);

/// Every distinct style in a workbook, each stored once.
///
/// Styles are only ever added. An id therefore stays valid for the life of
/// the book, which is what lets undo records keep ids instead of styles.
#[derive(Clone, Debug)]
pub struct StyleTable {
    styles: Vec<Style>,
    index: HashMap<Style, StyleId>,
}

impl Default for StyleTable {
    fn default() -> Self {
        let mut index = HashMap::new();
        index.insert(Style::default(), StyleId(0));
        StyleTable { styles: vec![Style::default()], index }
    }
}

impl StyleTable {
    pub fn get(&self, id: StyleId) -> &Style {
        self.styles.get(id.0 as usize).unwrap_or(&self.styles[0])
    }

    pub fn intern(&mut self, style: Style) -> StyleId {
        if let Some(id) = self.index.get(&style) {
            return *id;
        }
        let id = StyleId(self.styles.len() as u32);
        self.styles.push(style.clone());
        self.index.insert(style, id);
        id
    }

    /// The style `id` changed by `f`, interned.
    pub fn derive(&mut self, id: StyleId, f: &dyn Fn(&mut Style)) -> StyleId {
        let mut s = self.get(id).clone();
        f(&mut s);
        self.intern(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interning_reuses_equal_styles() {
        let mut t = StyleTable::default();
        assert_eq!(t.intern(Style::default()), StyleId(0));
        let bold = Style { bold: true, ..Style::default() };
        let a = t.intern(bold.clone());
        let b = t.intern(bold);
        assert_eq!(a, b);
        assert_eq!(t.styles.len(), 2);
        let general = Style { num_fmt: "General".into(), ..Style::default() };
        assert_eq!(t.intern(general), StyleId(0));
        assert!(t.get(a).bold);
        let c = t.derive(a, &|s| s.italic = true);
        assert!(t.get(c).bold && t.get(c).italic);
        assert!(!t.styles.is_empty());
    }
}
