//! What a cell looks like beyond its own style: conditional formatting
//! colours, data bars and icons (WP1), table banding (WP6), and the corner
//! mark of a note or comment (WP7).
//!
//! Owned by the lead. The grid asks [`Book::decoration`] for every visible
//! cell and paints what comes back over the cell's style, so a work package
//! only fills in a `Decoration` from its own `decorate` function and never
//! touches the painter.

use crate::addr::CellRef;
use crate::book::Book;
use crate::style::Rgb;

/// A data bar: how much of the cell's width it covers, 0.0 to 1.0, and its
/// colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DataBar {
    pub fraction: f32,
    pub color: Rgb,
}

/// Everything drawn over a cell's own style. `None` leaves the style alone.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Decoration {
    /// Background, over the cell's fill.
    pub fill: Option<Rgb>,
    /// Text colour, over the style's and the number format's.
    pub color: Option<Rgb>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub bar: Option<DataBar>,
    /// An icon set's mark, drawn as a dot of this colour at the cell's left.
    pub icon: Option<Rgb>,
    /// A triangle in the top right corner: red for a note, purple for a
    /// threaded comment.
    pub corner: Option<Rgb>,
}

impl Decoration {
    /// Whether anything changes the font the text is drawn in.
    pub fn changes_font(&self) -> bool {
        self.bold.is_some() || self.italic.is_some() || self.underline.is_some() || self.strike.is_some()
    }
}

impl Book {
    /// What to draw over the style of one cell. Tables band first, rules
    /// paint over the bands, and notes mark the corner.
    pub fn decoration(&self, sheet: usize, c: CellRef) -> Decoration {
        let mut d = Decoration::default();
        crate::table::decorate(self, sheet, c, &mut d);
        crate::rules::decorate(self, sheet, c, &mut d);
        crate::notes::decorate(self, sheet, c, &mut d);
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_cell_has_nothing_drawn_over_it() {
        let book = Book::new();
        let d = book.decoration(0, CellRef::new(0, 0));
        assert_eq!(d, Decoration::default());
        assert!(!d.changes_font());
        assert!(Decoration { bold: Some(true), ..d }.changes_font());
    }
}
