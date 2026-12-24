//! One of the headless package's peer executables.  It sets no `gui`, so it
//! ships without a launcher; the bundle's `macos.entrypoint` and
//! `appimage.entrypoint` name it as the launch target.

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.is_empty() {
        println!("acme-cli: try `acme-cli --help`");
    } else {
        println!("acme-cli: {arguments:?}");
    }
}
