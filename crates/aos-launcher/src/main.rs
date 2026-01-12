//! The splash launcher for Alterion Open Sheets.
//!
//! The launcher itself is the shell's (`alterion_shell::launcher`): this
//! binary names the application, with the same identity the editor uses, and
//! starts it.

#![forbid(unsafe_code)]
// A windowed program on Windows: no console window behind it. Release only,
// so debug builds keep their log output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The editor's own identity, read from the same file so the two cannot
// disagree about the name, the version or the colour.
#[path = "../../aos-app/src/identity.rs"]
mod identity;

fn main() {
    alterion_shell::identity::init(&identity::IDENTITY);
    // A path handed to the launcher goes on to the editor unchanged.
    alterion_shell::launcher::run(std::env::args().nth(1));
}
