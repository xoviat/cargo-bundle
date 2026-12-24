//! A non-GUI peer executable.  Its empty
//! `[package.metadata.bundle.executables.acme-cli]` table ships it with
//! defaults: no launcher, no Desktop shortcut, no `.desktop` file.

fn main() {
    println!("Acme Suite: command-line tool");
    for argument in std::env::args().skip(1) {
        println!("  argument: {argument}");
    }
}
