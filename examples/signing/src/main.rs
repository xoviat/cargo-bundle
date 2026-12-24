//! A GUI application that carries cargo-bundle's three code-signing
//! tables.  It builds like any other example; only the formats listed in
//! the manifest's comments need the secrets configured there.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    println!("Signed Demo: check the signature of the artifact you received");
}
