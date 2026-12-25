mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture_dir() -> PathBuf {
    common::project_root().join("tests/fixtures/go-app")
}

#[test]
fn go_binaries_are_built_run_and_bundled() {
    let _lock = common::lock_shared_dir("go-app");
    if Command::new("go").arg("version").output().is_err() {
        eprintln!("skipping Go integration test: the Go compiler is not installed");
        return;
    }

    let fixture = fixture_dir();
    // Exercise the original issue from a clean target root: metadata loading
    // must not leave a new Rust compiler probe behind for a Go-only bundle.
    let _ = fs::remove_file(fixture.join("target/.rustc_info.json"));
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-bundle"))
        .args(["bundle", "--release", "--format", "deb"])
        .current_dir(&fixture)
        .output()
        .expect("Failed to execute cargo-bundle");
    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    for (name, expected_stdout) in [
        ("go-app", "hello from Go\n"),
        ("go-helper", "hello from the Go helper\n"),
    ] {
        // A deb targets Linux naming conventions on every host, so these Go
        // outputs deliberately have no `.exe` suffix even on Windows.
        let binary = fixture.join("target/release").join(name);
        assert!(binary.is_file(), "Go binary not built at {binary:?}");
        let run = Command::new(&binary)
            .output()
            .unwrap_or_else(|error| panic!("failed to run {binary:?}: {error}"));
        assert!(run.status.success(), "{binary:?} failed: {run:?}");
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected_stdout);
    }

    assert!(
        !fixture.join("target/.rustc_info.json").exists(),
        "Go-only packaging must not create Cargo's probe metadata in the target root"
    );

    let bundle_paths = common::parse_bundle_paths(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    assert!(
        bundle_paths[0].is_file(),
        "bundle was not created at {:?}",
        bundle_paths[0]
    );
}

/// The PE `Subsystem` of a built Windows executable: `2` is a GUI
/// application (`IMAGE_SUBSYSTEM_WINDOWS_GUI`), `3` a console application.
fn pe_subsystem(path: &Path) -> u16 {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("failed to read {path:?}: {error}"));
    assert!(bytes.len() > 0x40, "{path:?} is too small to be a PE file");
    let pe = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
    assert_eq!(&bytes[pe..pe + 4], b"PE\0\0", "{path:?} is not a PE file");
    // `Subsystem` sits at offset 68 of the optional header, which starts
    // after the 4-byte signature and the 20-byte COFF header.
    let subsystem = pe + 4 + 20 + 68;
    u16::from_le_bytes(bytes[subsystem..subsystem + 2].try_into().unwrap())
}

/// Go links a GUI executable for Windows with `-H=windowsgui`.  Without it
/// the program is a console application: it still runs, but it flashes a
/// console window next to the application's own window.
#[test]
fn go_gui_executables_targeting_windows_use_the_gui_subsystem() {
    let _lock = common::lock_shared_dir("go-app");
    if Command::new("go").arg("version").output().is_err() {
        eprintln!("skipping Go integration test: the Go compiler is not installed");
        return;
    }

    let fixture = fixture_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-bundle"))
        .args([
            "bundle",
            "--release",
            "--target",
            "x86_64-pc-windows-msvc",
            "--format",
            "msi",
        ])
        .current_dir(&fixture)
        .output()
        .expect("Failed to execute cargo-bundle");
    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let target_dir = fixture
        .join("target")
        .join("x86_64-pc-windows-msvc")
        .join("release");
    assert_eq!(
        pe_subsystem(&target_dir.join("go-app.exe")),
        2,
        "the main executable is a GUI application, so it must get the GUI subsystem"
    );
    assert_eq!(
        pe_subsystem(&target_dir.join("go-helper.exe")),
        3,
        "an executable that does not set `gui` stays a console application"
    );
}
