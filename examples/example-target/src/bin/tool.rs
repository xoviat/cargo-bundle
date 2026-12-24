//! A binary target that the bundle does *not* select: it has no
//! `[package.metadata.bundle.executables.host-tool]` table, and the
//! manifest's executable map opts targets in by presence, so `cargo bundle`
//! never builds or packages this file.

fn main() {
    println!("host-tool: never shipped by `cargo bundle`");
}
