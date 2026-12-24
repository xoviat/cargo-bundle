//! The daemon that hosts the `acmed` service.
//!
//! Service registration is configured explicitly in
//! `[package.metadata.bundle.services.acmed]`; it is never inferred from
//! `gui`, and `binary = "acmed"` must name this executable.
//!
//! This is a plain program on purpose: it demonstrates the manifest side of
//! services.  Under systemd (`deb`) the unit is `Type=simple`, so a process
//! like this runs fine as a service; on Windows the installer would need a
//! host that speaks the service control protocol, which `examples/service`
//! shows - so this manifest sets `start_on_install = false`.

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    println!("acmed starting; arguments: {arguments:?}");

    // Stay alive like a daemon would.  `acmed --service` is what the
    // installer passes through the service table's `arguments` key.
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}
