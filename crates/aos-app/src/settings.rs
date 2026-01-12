//! Settings that outlive a session, in a file a person can read and edit.
//!
//! These are preferences about the application rather than anything belonging
//! to a workbook: who you are, which palette to paint, how the grid looks. They are
//! deliberately kept out of the `.xlsx` file, since a workbook sent to someone else
//! should not carry the author's palette or their name over the top of theirs.
//!
//! The file, its folder and every section the Alterion applications share
//! (who you are, the theme, the account, the licence, updates, fonts) are the
//! shell's, in `alterion_shell::settings`. What is Open Sheets' own is here:
//! the `[view]` section and the keyboard bindings.

use std::ops::{Deref, DerefMut};

use alterion_shell::settings::{CoreSettings, Values};
pub use alterion_shell::settings::{config_root, is_skipped};

/// Which way Enter moves the selection after a cell is committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnterMoves {
    #[default]
    Down,
    Right,
    Stay,
}

impl EnterMoves {
    pub const ORDER: [EnterMoves; 3] = [EnterMoves::Down, EnterMoves::Right, EnterMoves::Stay];

    pub fn label(self) -> &'static str {
        match self {
            EnterMoves::Down => "Down",
            EnterMoves::Right => "Right",
            EnterMoves::Stay => "Stay",
        }
    }
}

/// Everything remembered between sessions: the shared settings, and the
/// grid's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub core: CoreSettings,
    /// The formula bar over the grid. On by default, as in Excel.
    pub show_formula_bar: bool,
    /// The row numbers and column letters around the grid.
    pub show_headings: bool,
    /// Where the selection goes when Enter commits a cell.
    pub enter_moves: EnterMoves,
    /// Only the bindings the user changed. Defaults are left out so a later
    /// release can improve one and reach anyone who never touched it.
    pub keys: crate::keymap::Keymap,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            core: CoreSettings::default(),
            show_formula_bar: true,
            show_headings: true,
            enter_moves: EnterMoves::Down,
            keys: crate::keymap::Keymap::default(),
        }
    }
}

impl Deref for Settings {
    type Target = CoreSettings;

    fn deref(&self) -> &CoreSettings {
        &self.core
    }
}

impl DerefMut for Settings {
    fn deref_mut(&mut self) -> &mut CoreSettings {
        &mut self.core
    }
}

impl Settings {
    /// Render the file, comments and all.
    pub fn to_text(&self) -> String {
        let view = format!(
            "\n[view]\n\
             formula_bar = {}\n\
             headings = {}\n\
             # down, right or stay: where Enter moves the selection.\n\
             enter_moves = {}\n",
            self.show_formula_bar,
            self.show_headings,
            self.enter_moves.label().to_ascii_lowercase(),
        );
        self.core.to_text(&view, &self.keyboard_section())
    }

    /// The keyboard section, listing only what has been changed.
    ///
    /// An action written with nothing after the equals sign is one the user
    /// deliberately unbound, which is different from one they never touched.
    fn keyboard_section(&self) -> String {
        let mut out = String::from(
            "\n[keyboard]\n\
             # Only bindings you have changed. Delete a line to go back to the\n\
             # default. An empty value means the command has no shortcut.\n\
             # Written as Ctrl+S, Alt+Shift+Right, F2.\n",
        );
        for (action, binding) in self.keys.customised() {
            out.push_str(&format!(
                "{} = {}\n",
                action.key(),
                binding.map(String::as_str).unwrap_or("")
            ));
        }
        out
    }

    /// Read the file, keeping the defaults for anything absent or unreadable.
    ///
    /// A malformed line is skipped rather than failing the parse. Refusing to
    /// start over one bad line in a preferences file would be a poor trade.
    pub fn from_text(text: &str) -> Self {
        let values = Values::parse(text);
        let mut settings = Settings { core: CoreSettings::read(&values), ..Settings::default() };
        if let Some(value) = values.text("enter_moves") {
            settings.enter_moves = EnterMoves::ORDER
                .into_iter()
                .find(|way| way.label().eq_ignore_ascii_case(&value))
                .unwrap_or_default();
        }
        // Anything named after an action is a binding; everything else has
        // already been taken above.
        for (key, value) in values.iter() {
            settings.keys.set_from_config(key, value);
        }
        settings.show_formula_bar = values.flag("formula_bar", settings.show_formula_bar);
        settings.show_headings = values.flag("headings", settings.show_headings);
        settings
    }

    /// Read the settings, or the defaults if there are none yet.
    ///
    /// A first run writes the defaults out rather than waiting for something to
    /// change. The file is meant to be editable by hand, and a file that does
    /// not exist until you happen to change a setting is not discoverable.
    pub fn load() -> Self {
        match alterion_shell::settings::read_file() {
            Some(text) => Settings::from_text(&text),
            None => {
                let settings = Settings::default();
                settings.save();
                settings
            }
        }
    }

    /// Write the settings out. Quiet on failure, as the shell's writer is.
    pub fn save(&self) {
        alterion_shell::settings::write_file(&self.to_text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alterion_shell::theme::ThemeChoice;

    #[test]
    fn settings_survive_a_round_trip() {
        crate::named();
        let settings = Settings {
            core: CoreSettings {
                user_name: "Chace Berry".into(),
                user_initials: "CB".into(),
                company: "Alterion".into(),
                theme: ThemeChoice::Light,
                idp_issuer: "https://auth.example.test".into(),
                idp_client_id: "a-client".into(),
                idp_account_url: "https://auth.example.test/account".into(),
                sign_in: true,
                licence_acknowledged: "1.0.0-beta".into(),
                licence_acknowledged_at: "2026-08-18T09:14:00Z".into(),
                last_version: "1.0.0-beta".into(),
                patch_notes: false,
                support_page: false,
                update_check: false,
                skip_version: "1.0.2".into(),
                recent_fonts: vec!["Noto Sans".into(), "DejaVu Serif".into()],
            },
            // Each set away from its default, so the round trip has to carry
            // the value rather than land on it by luck.
            show_formula_bar: false,
            show_headings: false,
            enter_moves: EnterMoves::Right,
            keys: {
                let mut keys = crate::keymap::Keymap::default();
                keys.bind(crate::keymap::Action::ZoomIn, "Ctrl+Shift+B");
                keys.clear(crate::keymap::Action::Print);
                keys
            },
        };
        assert_eq!(Settings::from_text(&settings.to_text()), settings);
    }

    #[test]
    fn an_absent_file_reads_as_the_defaults() {
        assert_eq!(Settings::from_text(""), Settings::default());
    }

    #[test]
    fn flags_accept_the_spellings_a_person_would_actually_write() {
        for value in ["true", "yes", "1", "on"] {
            assert!(Settings::from_text(&format!("sign_in = {value}")).sign_in);
        }
        assert!(!Settings::from_text("formula_bar = false").show_formula_bar);
    }
}
