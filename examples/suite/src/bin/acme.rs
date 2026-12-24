//! The Acme application: one of the package's peer executables.
//!
//! `[package.metadata.bundle.executables.acme]` marks it `gui = true`, which
//! gives it a launcher of its own: a `.desktop` file on Linux and Start Menu
//! plus Desktop shortcuts on Windows.  The `windows_subsystem` attribute
//! below is the Rust-side half of the same idea - it hides the console
//! window in release builds.  `examples/hello` opens a real window with
//! `winit`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    println!("Acme Suite: the Acme application");
    println!("try: acme --new-window");
}
