//! The Acme administration tool: a second GUI peer executable with its own
//! icon, category and Linux launcher settings (`use_terminal = true`).
//!
//! Two GUI executables are fine for `deb`, `rpm`, `msi` and `wxsmsi` - each
//! gets one launcher - but the single-application container formats (`osx`,
//! `dmg`, `appimage`) allow at most one GUI executable and reject this
//! selection up front.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    println!("Acme Suite: administration tool");
}
