//! Keeping unsaved work through a crash, a kill, or a forgotten window.
//!
//! The mechanism (where snapshots live, whose they are, which are abandoned)
//! is the shell's, in `alterion_shell::recovery`. What is Open Sheets' own is
//! what a snapshot is: the workbook written as `.xlsx`, and read back the
//! same way to be sure it opens before it is offered.

use std::path::Path;

use aos_core::{Book, FileFormat};
use alterion_shell::recovery::Snapshot;
pub use alterion_shell::recovery::{INTERVAL_SECONDS, Recovered, clear};

/// A workbook as a snapshot: the book, and the sheet that was up.
struct Workbook<'a> {
    book: &'a Book,
    active_sheet: usize,
}

impl Snapshot for Workbook<'_> {
    const EXTENSION: &'static str = "xlsx";
    const UNTITLED: &'static str = "Untitled workbook";

    fn write_to(&self, path: &Path) -> Result<(), String> {
        aos_core::save(self.book, path, FileFormat::Xlsx, self.active_sheet)
    }

    fn opens(path: &Path) -> bool {
        aos_core::open(path).is_ok()
    }
}

/// Snapshot the workbook, remembering where it was saved if it ever was.
pub fn write(book: &Book, active_sheet: usize, origin: Option<&Path>) {
    alterion_shell::recovery::write(&Workbook { book, active_sheet }, origin);
}

/// Remove this session's snapshot: the work it held is saved or abandoned.
pub fn discard() {
    alterion_shell::recovery::discard::<Workbook<'_>>();
}

/// Snapshots left by sessions that are no longer running.
pub fn find_abandoned() -> Vec<Recovered> {
    alterion_shell::recovery::find_abandoned::<Workbook<'_>>()
}
