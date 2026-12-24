//! A Cargo *example* target (`cargo run --example demo`), selected for the
//! bundle with `kind = "example"`.  It is built into
//! `target/<profile>/examples/demo`, not next to the package's binaries.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    println!("Demo: hello from an example target");
}
