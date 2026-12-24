//! A GUI application that exercises cargo-bundle's whole
//! `[package.metadata.bundle.macos]` table.  Build a `.app` with
//! `cargo bundle --format osx` or a disk image with
//! `cargo bundle --format dmg` on macOS; both then also sign the output
//! when `[package.metadata.bundle.apple_signing]` is configured
//! (see `examples/signing`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    println!("MacOS Demo: hello from a bundled .app");
}
