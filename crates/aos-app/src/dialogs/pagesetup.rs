//! Page Setup, with its Page, Margins, Header/Footer and Sheet pages.
//!
//! Owned by WP8. P0 stub: registered under `KEY`, it shows only its title
//! and Cancel until WP8 builds it. Open one with
//! `s.dialog = Some(Dialog::Panel { key: KEY, arg })`; `arg` is this file's
//! to give meaning to (which of its dialogs, which object). See
//! `dialogs/sort.rs` for a whole one.

use gpui::{Context, Window};

use super::{DialogHost, Panel, Unbuilt};

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "pagesetup";

/// The dialog `arg` names, as it opens.
pub fn build(_arg: usize, _host: &mut DialogHost, _window: &mut Window, _cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    Box::new(Unbuilt("Page Setup"))
}
