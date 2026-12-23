mod common;

use std::path::PathBuf;
use std::process::Command;

fn fixture_dir() -> PathBuf {
    common::project_root().join("tests/fixtures/mixed-app")
}

#[test]
fn rust_and_go_binaries_are_built_run_and_bundled_together() {
    if Command::new("go").arg("version").output().is_err() {
        eprintln!("skipping mixed Go/Rust integration test: Go is not installed");
        return;
    }

    let fixture = fixture_dir();
    // On Windows, MSI selects .exe names for both compilers. Elsewhere, deb
    // selects extensionless names and exercises the same per-target build.
    let format = if cfg!(windows) { "msi" } else { "deb" };
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-bundle"))
        .args(["bundle", "--release", "--format", format])
        .current_dir(&fixture)
        .output()
        .expect("Failed to execute cargo-bundle");
    assert!(
        output.status.success(),
        "mixed build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let suffix = if cfg!(windows) { ".exe" } else { "" };
    for (name, expected_stdout) in [
        ("mixed-rust", "hello from Rust in a mixed bundle\n"),
        ("mixed-go", "hello from Go in a mixed bundle\n"),
    ] {
        let binary = fixture
            .join("target/release")
            .join(format!("{name}{suffix}"));
        assert!(binary.is_file(), "mixed binary not built at {binary:?}");
        let run = Command::new(&binary)
            .output()
            .unwrap_or_else(|error| panic!("failed to run {binary:?}: {error}"));
        assert!(run.status.success(), "{binary:?} failed: {run:?}");
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected_stdout);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    assert!(
        bundle_paths[0].is_file(),
        "bundle missing at {:?}",
        bundle_paths[0]
    );
    if cfg!(windows) {
        for line in stdout.lines().filter(|line| line.starts_with("        ")) {
            assert!(!line.contains('/'), "path mixes slash styles: {line}");
        }
    }
}
