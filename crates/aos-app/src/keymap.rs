//! The commands the keyboard can run in Open Sheets.
//!
//! The mechanism (bindings held as data, written to the settings file,
//! installed with gpui) is the shell's; this is the list.

use alterion_shell::keymap::Command;

/// Something the keyboard can be pointed at.
///
/// Everything the application can do from a key press is here, including the
/// things that have no binding by default: the settings list is generated from
/// this, and an action missing from it is an action nobody can bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    // File
    New,
    Open,
    Save,
    SaveAs,
    Print,
    Export,
    CloseWorkbook,
    // Edit
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    FillDown,
    FillRight,
    Find,
    Replace,
    GoTo,
    // Format
    Bold,
    Italic,
    Underline,
    FormatCells,
    // Formulas
    AutoSum,
    InsertFunction,
    Recalculate,
    // View
    ZoomIn,
    ZoomOut,
    // The Excel parity work packages. Each is offered (listed on the
    // Keyboard page and bound) only once its package is ready; see
    // `available`. Until then nothing reaches them.
    ToggleFilter,
    InsertChart,
    InsertPivotTable,
    InsertTable,
    NewNote,
    InsertLink,
    Spelling,
    NameManager,
    PasteSpecial,
}

impl Action {
    pub const ALL: [Action; 36] = [
        Action::New,
        Action::Open,
        Action::Save,
        Action::SaveAs,
        Action::Print,
        Action::Export,
        Action::CloseWorkbook,
        Action::Undo,
        Action::Redo,
        Action::Cut,
        Action::Copy,
        Action::Paste,
        Action::Delete,
        Action::FillDown,
        Action::FillRight,
        Action::Find,
        Action::Replace,
        Action::GoTo,
        Action::Bold,
        Action::Italic,
        Action::Underline,
        Action::FormatCells,
        Action::AutoSum,
        Action::InsertFunction,
        Action::Recalculate,
        Action::ZoomIn,
        Action::ZoomOut,
        Action::ToggleFilter,
        Action::InsertChart,
        Action::InsertPivotTable,
        Action::InsertTable,
        Action::NewNote,
        Action::InsertLink,
        Action::Spelling,
        Action::NameManager,
        Action::PasteSpecial,
    ];

    /// Whether the action does anything yet. The work packages' actions wait
    /// for their package's `READY`; everything else always does.
    pub fn available(self) -> bool {
        match self {
            Action::ToggleFilter => crate::filter::READY,
            Action::InsertChart => crate::chart::READY,
            Action::InsertPivotTable => crate::pivotpane::READY,
            Action::InsertTable => crate::tables::READY,
            Action::NewNote | Action::InsertLink => crate::notes::READY,
            Action::Spelling => crate::review::READY,
            Action::NameManager => crate::audit::READY,
            Action::PasteSpecial => crate::clipboard::READY,
            _ => true,
        }
    }

    /// The part of the settings list the action belongs under.
    pub fn group(self) -> &'static str {
        match self {
            Action::New
            | Action::Open
            | Action::Save
            | Action::SaveAs
            | Action::Print
            | Action::Export
            | Action::CloseWorkbook => "File",
            Action::Undo
            | Action::Redo
            | Action::Cut
            | Action::Copy
            | Action::Paste
            | Action::Delete
            | Action::FillDown
            | Action::FillRight
            | Action::Find
            | Action::Replace
            | Action::GoTo => "Edit",
            Action::Bold
            | Action::Italic
            | Action::Underline
            | Action::FormatCells => "Format",
            Action::AutoSum
            | Action::InsertFunction
            | Action::Recalculate => "Formulas",
            Action::ZoomIn
            | Action::ZoomOut => "View",
            Action::InsertChart
            | Action::InsertPivotTable
            | Action::InsertTable
            | Action::InsertLink => "Insert",
            Action::ToggleFilter => "Data",
            Action::NewNote
            | Action::Spelling => "Review",
            Action::NameManager => "Formulas",
            Action::PasteSpecial => "Edit",
        }
    }

    /// What the settings list calls it.
    pub fn label(self) -> &'static str {
        match self {
            Action::New => "New workbook",
            Action::Open => "Open",
            Action::Save => "Save",
            Action::SaveAs => "Save As",
            Action::Print => "Print",
            Action::Export => "Export",
            Action::CloseWorkbook => "Close workbook",
            Action::Undo => "Undo",
            Action::Redo => "Redo",
            Action::Cut => "Cut",
            Action::Copy => "Copy",
            Action::Paste => "Paste",
            Action::Delete => "Clear contents",
            Action::FillDown => "Fill down",
            Action::FillRight => "Fill right",
            Action::Find => "Find",
            Action::Replace => "Replace",
            Action::GoTo => "Go to",
            Action::Bold => "Bold",
            Action::Italic => "Italic",
            Action::Underline => "Underline",
            Action::FormatCells => "Format cells",
            Action::AutoSum => "AutoSum",
            Action::InsertFunction => "Insert function",
            Action::Recalculate => "Calculate now",
            Action::ZoomIn => "Zoom in",
            Action::ZoomOut => "Zoom out",
            Action::ToggleFilter => "Filter on or off",
            Action::InsertChart => "Insert chart",
            Action::InsertPivotTable => "Insert PivotTable",
            Action::InsertTable => "Create table",
            Action::NewNote => "New note",
            Action::InsertLink => "Insert link",
            Action::Spelling => "Spelling",
            Action::NameManager => "Name Manager",
            Action::PasteSpecial => "Paste special",
        }
    }

    /// The name used in the config file. Stable: renaming one loses a user's
    /// binding for it, so it does not follow the label.
    pub fn key(self) -> &'static str {
        match self {
            Action::New => "new",
            Action::Open => "open",
            Action::Save => "save",
            Action::SaveAs => "save_as",
            Action::Print => "print",
            Action::Export => "export",
            Action::CloseWorkbook => "close_workbook",
            Action::Undo => "undo",
            Action::Redo => "redo",
            Action::Cut => "cut",
            Action::Copy => "copy",
            Action::Paste => "paste",
            Action::Delete => "delete",
            Action::FillDown => "fill_down",
            Action::FillRight => "fill_right",
            Action::Find => "find",
            Action::Replace => "replace",
            Action::GoTo => "go_to",
            Action::Bold => "bold",
            Action::Italic => "italic",
            Action::Underline => "underline",
            Action::FormatCells => "format_cells",
            Action::AutoSum => "auto_sum",
            Action::InsertFunction => "insert_function",
            Action::Recalculate => "recalculate",
            Action::ZoomIn => "zoom_in",
            Action::ZoomOut => "zoom_out",
            Action::ToggleFilter => "toggle_filter",
            Action::InsertChart => "insert_chart",
            Action::InsertPivotTable => "insert_pivot_table",
            Action::InsertTable => "insert_table",
            Action::NewNote => "new_note",
            Action::InsertLink => "insert_link",
            Action::Spelling => "spelling",
            Action::NameManager => "name_manager",
            Action::PasteSpecial => "paste_special",
        }
    }

    /// What the action is bound to out of the box, if anything. The chords
    /// are Excel's, so muscle memory carries over.
    pub fn default_binding(self) -> Option<&'static str> {
        if !self.available() {
            return None;
        }
        Some(match self {
            Action::New => "Ctrl+N",
            Action::Open => "Ctrl+O",
            Action::Save => "Ctrl+S",
            Action::SaveAs => "F12",
            Action::Print => "Ctrl+P",
            Action::CloseWorkbook => "Ctrl+W",
            Action::Undo => "Ctrl+Z",
            Action::Redo => "Ctrl+Y",
            Action::Cut => "Ctrl+X",
            Action::Copy => "Ctrl+C",
            Action::Paste => "Ctrl+V",
            Action::Delete => "Delete",
            Action::FillDown => "Ctrl+D",
            Action::FillRight => "Ctrl+R",
            Action::Find => "Ctrl+F",
            Action::Replace => "Ctrl+H",
            Action::GoTo => "Ctrl+G",
            Action::Bold => "Ctrl+B",
            Action::Italic => "Ctrl+I",
            Action::Underline => "Ctrl+U",
            Action::FormatCells => "Ctrl+1",
            Action::AutoSum => "Alt+=",
            Action::InsertFunction => "Shift+F3",
            Action::Recalculate => "F9",
            Action::ToggleFilter => "Ctrl+Shift+L",
            Action::InsertChart => "Alt+F1",
            Action::InsertTable => "Ctrl+T",
            Action::NewNote => "Shift+F2",
            Action::InsertLink => "Ctrl+K",
            Action::Spelling => "F7",
            Action::NameManager => "Ctrl+F3",
            Action::PasteSpecial => "Ctrl+Alt+V",
            _ => return None,
        })
    }
}

impl Command for Action {
    const ALL: &'static [Action] = &Action::ALL;

    fn key(self) -> &'static str {
        Action::key(self)
    }

    fn default_binding(self) -> Option<&'static str> {
        Action::default_binding(self)
    }
}

/// Run one keymap action. The single gpui action every shortcut dispatches,
/// carrying which one it was, so the keymap stays data and rebinding is a
/// matter of reinstalling the bindings rather than of new types.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = aos, no_json)]
pub struct Run(pub Action);

/// Which key press runs which command.
pub type Keymap = alterion_shell::keymap::Keymap<Action>;

#[cfg(test)]
mod tests {
    use super::*;
    use alterion_shell::keymap::to_gpui;
    use gpui::Keystroke;

    #[test]
    fn every_action_has_a_stable_key_and_survives_a_round_trip() {
        for action in Action::ALL {
            assert_eq!(Action::from_key(action.key()), Some(action));
        }
    }

    #[test]
    fn no_two_actions_share_a_config_key() {
        let mut keys: Vec<&str> = Action::ALL.iter().map(|a| a.key()).collect();
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), before, "a shared key would overwrite a binding");
    }

    #[test]
    fn an_action_that_does_nothing_yet_has_no_key() {
        for action in Action::ALL {
            if !action.available() {
                assert_eq!(action.default_binding(), None, "{action:?}");
            }
        }
    }

    #[test]
    fn no_two_actions_start_on_the_same_key_press() {
        let mut seen: Vec<String> = Action::ALL
            .iter()
            .filter_map(|a| a.default_binding().map(str::to_string))
            .collect();
        seen.sort();
        let before = seen.len();
        seen.dedup();
        assert_eq!(before, seen.len(), "one of them would never run");
    }

    #[test]
    fn every_default_binding_can_be_spelled_for_gpui() {
        for action in Action::ALL {
            if let Some(binding) = action.default_binding() {
                let spelled = to_gpui(binding).unwrap_or_else(|| panic!("{binding}"));
                // And gpui reads the spelling back as a keystroke.
                let spelled: &'static str = spelled.replace("secondary-", "ctrl-").leak();
                Keystroke::parse(spelled)
                    .unwrap_or_else(|_| panic!("{spelled}"));
            }
        }
        assert_eq!(to_gpui("Ctrl+Shift+S").as_deref(), Some("secondary-shift-s"));
        assert_eq!(to_gpui("Alt+Shift+Right").as_deref(), Some("alt-shift-right"));
        assert_eq!(to_gpui("PageDown").as_deref(), Some("pagedown"));
    }

    #[test]
    fn the_defaults_are_what_the_map_reports_before_anything_changes() {
        let map = Keymap::default();
        assert_eq!(map.binding(Action::Save).as_deref(), Some("Ctrl+S"));
        assert_eq!(map.action_for("Ctrl+S"), Some(Action::Save));
        assert!(map.binding(Action::ZoomIn).is_none(), "unbound by default");
    }

    #[test]
    fn binding_a_key_press_takes_it_off_whatever_had_it() {
        // Two actions on one key means one of them silently never runs.
        let mut map = Keymap::default();
        let displaced = map.bind(Action::ZoomIn, "Ctrl+S");

        assert_eq!(displaced, Some(Action::Save));
        assert_eq!(map.action_for("Ctrl+S"), Some(Action::ZoomIn));
        assert!(map.binding(Action::Save).is_none(), "Save gave the key up");
    }

    #[test]
    fn rebinding_an_action_to_the_key_it_already_has_displaces_nothing() {
        let mut map = Keymap::default();
        assert_eq!(map.bind(Action::Save, "Ctrl+S"), None);
        assert_eq!(map.action_for("Ctrl+S"), Some(Action::Save));
    }

    #[test]
    fn an_action_can_be_left_with_no_binding() {
        let mut map = Keymap::default();
        map.clear(Action::Save);
        assert!(map.binding(Action::Save).is_none());
        assert_eq!(map.action_for("Ctrl+S"), None);
    }

    #[test]
    fn resetting_puts_the_default_back() {
        let mut map = Keymap::default();
        map.bind(Action::Save, "Ctrl+Shift+S");
        assert!(map.is_customised(Action::Save));
        map.reset(Action::Save);
        assert!(!map.is_customised(Action::Save));
        assert_eq!(map.binding(Action::Save).as_deref(), Some("Ctrl+S"));
    }

    #[test]
    fn only_the_changed_bindings_are_written_out() {
        // So that changing a default in a later release still reaches anyone
        // who never touched that one.
        let mut map = Keymap::default();
        map.bind(Action::ZoomIn, "Ctrl+Shift+B");
        let written: Vec<_> = map.customised().collect();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, Action::ZoomIn);
    }

    #[test]
    fn an_empty_value_in_the_file_means_deliberately_unbound() {
        let mut map = Keymap::default();
        map.set_from_config("save", "");
        assert!(map.binding(Action::Save).is_none());
        assert!(map.is_customised(Action::Save));
    }

    #[test]
    fn an_unknown_action_in_the_file_is_ignored() {
        let mut map = Keymap::default();
        map.set_from_config("summon_the_moon", "Ctrl+M");
        assert_eq!(map, Keymap::default());
    }
}
