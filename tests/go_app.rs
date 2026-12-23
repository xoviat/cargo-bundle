mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn fixture_dir() -> PathBuf {
    common::project_root().join("tests/fixtures/go-app")
}

#[test]
fn go_binaries_are_built_run_and_bundled() {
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
