//! The single GUI executable of the iOS example.
//!
//! `gui = true` is what makes the `ios`/`ipa` formats accept the selection:
//! they require exactly one executable and it must be a GUI application.
//! Bundle with `cargo bundle --format ipa --target aarch64-apple-ios`;
//! `examples/signing` shows the `apple_signing` table a device-signed IPA
//! needs.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    println!("iOS Demo: hello from a bundled iOS application");
}
