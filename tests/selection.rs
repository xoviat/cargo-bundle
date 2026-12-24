//! Selecting which executables ship: manifest tables, CLI flags, implicit
//! selection and the clean-sheet schema's rejection of the old keys.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

/// Writes a standalone package from `manifest` into `dir`, creating every
/// source file the manifest names.
fn write_package(dir: &Path, manifest: &str) {
    fs::create_dir_all(dir.join("src/bin")).unwrap();
    fs::create_dir_all(dir.join("examples")).unwrap();
    fs::write(dir.join("src/bin/peer.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.join("examples/demo.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.join("Cargo.toml"), manifest).unwrap();
}

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-bundle"))
        .args(args)
        .current_dir(dir)
        .env("CARGO_BUNDLE_SKIP_BUILD", "1")
        .output()
        .expect("Failed to execute cargo-bundle")
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const HEAD: &str = "\
[package]
name = \"peer\"
version = \"0.1.0\"
edition = \"2021\"

[workspace]

[[bin]]
name = \"peer\"
path = \"src/bin/peer.rs\"

[[example]]
name = \"demo\"
path = \"examples/demo.rs\"
";

/// `kind = \"example\"` packages a Cargo example target from the examples
/// output directory, next to an ordinary binary target.
#[test]
fn example_targets_are_packaged_from_the_examples_directory() {
    let dir = tempfile::tempdir().unwrap();
    write_package(
        dir.path(),
        &format!(
            "{HEAD}
[package.metadata.bundle]
identifier = \"com.example.peer\"

[package.metadata.bundle.executables.peer]

[package.metadata.bundle.executables.demo]
kind = \"example\"
"
        ),
    );

    // Where cargo would have left the two build outputs.
    let debug_dir = dir.path().join("target/debug");
    fs::create_dir_all(debug_dir.join("examples")).unwrap();
    fs::write(debug_dir.join("peer"), b"dummy binary content").unwrap();
    fs::write(debug_dir.join("examples/demo"), b"dummy binary content").unwrap();

    let output = run(dir.path(), &["bundle", "--format", "deb"]);
    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );

    let bundle_paths = common::parse_bundle_paths(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    let deb_path = &bundle_paths[0];
    let package_dir = deb_path
        .parent()
        .unwrap()
        .join(deb_path.file_stem().unwrap());
    for name in ["peer", "demo"] {
        let executable = package_dir.join(format!("data/usr/bin/{name}"));
        assert!(executable.exists(), "{executable:?} was not bundled");
    }
}

/// Selecting with `--bin` names a set: repeating a name or reordering the
/// flags changes nothing about the produced package.
#[test]
fn repeated_and_reordered_bin_flags_select_the_same_set() {
    let outputs: &[&[&str]] = &[
        &["--bin", "peer", "--bin", "demo-bin"],
        &["--bin", "demo-bin", "--bin", "peer"],
        &["--bin", "demo-bin", "--bin", "peer", "--bin", "demo-bin"],
    ];
    let mut contents = Vec::new();
    for args in outputs {
        let dir = tempfile::tempdir().unwrap();
        write_package(
            dir.path(),
            &format!(
                "{HEAD}
[[bin]]
name = \"demo-bin\"
path = \"src/bin/demo.rs\"

[package.metadata.bundle]
identifier = \"com.example.peer\"

[package.metadata.bundle.executables.peer]
gui = true

[package.metadata.bundle.executables.demo-bin]
"
            ),
        );
        fs::write(dir.path().join("src/bin/demo.rs"), "fn main() {}\n").unwrap();
        fs::create_dir_all(dir.path().join("target/debug")).unwrap();
        for name in ["peer", "demo-bin"] {
            fs::write(
                dir.path().join("target/debug").join(name),
                b"dummy binary content",
            )
            .unwrap();
        }

        let mut cli = vec!["bundle", "--format", "deb"];
        cli.extend(args.iter());
        let output = run(dir.path(), &cli);
        assert!(
            output.status.success(),
            "{args:?} failed:\n{}",
            stderr(&output)
        );

        // The GUI executable keeps its launcher wherever it appears in the
        // flag list, and the set of shipped binaries never changes.
        let stdout = String::from_utf8_lossy(&output.stdout);
        let deb_path = &common::parse_bundle_paths(&stdout)[0];
        let package_dir = deb_path
            .parent()
            .unwrap()
            .join(deb_path.file_stem().unwrap());
        let mut shipped = fs::read_dir(package_dir.join("data/usr/bin"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        shipped.sort();
        contents.push((
            shipped,
            package_dir
                .join("data/usr/share/applications/peer.desktop")
                .exists(),
        ));
    }
    assert_eq!(contents[0], contents[1], "flag order must not matter");
    assert_eq!(contents[0], contents[2], "repeating a flag must not matter");
    assert_eq!(
        contents[0],
        (vec!["demo-bin".to_string(), "peer".to_string()], true,),
        "both executables ship, and the GUI one gets its launcher"
    );
}

/// A package with several binaries and no executable tables cannot be
/// bundled implicitly, and the error names the manifest table to add.
#[test]
fn several_binaries_need_explicit_executable_tables() {
    let dir = tempfile::tempdir().unwrap();
    write_package(
        dir.path(),
        &format!(
            "{HEAD}
[[bin]]
name = \"demo-bin\"
path = \"src/bin/demo.rs\"

[package.metadata.bundle]
identifier = \"com.example.peer\"
"
        ),
    );
    fs::write(dir.path().join("src/bin/demo.rs"), "fn main() {}\n").unwrap();

    let output = run(dir.path(), &["bundle", "--format", "deb"]);
    assert!(!output.status.success(), "the package must be rejected");
    let stderr = stderr(&output);
    assert!(
        stderr.contains("executables"),
        "the error must name the table to add:\n{stderr}"
    );
    assert!(
        stderr.contains("demo-bin, peer"),
        "the binaries must be listed:\n{stderr}"
    );
}

/// The old primary-executable keys fail with an error naming the offending
/// key instead of being silently accepted.
#[test]
fn old_manifest_keys_are_rejected() {
    let cases = [
        ("bins = [\"peer\"]\n", "bins"),
        ("main = \"peer\"\n", "main"),
        ("gui = true\n", "gui"),
        ("[package.metadata.bundle.bin.peer]\ngui = true\n", "bin"),
        ("[package.metadata.bundle.osx]\nframeworks = []\n", "osx"),
        ("deb_depends = [\"libssl3\"]\n", "deb_depends"),
        ("apple_signing_p12 = \"a.p12\"\n", "apple_signing_p12"),
    ];
    for (extra, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        write_package(
            dir.path(),
            &format!(
                "{HEAD}
[package.metadata.bundle]
identifier = \"com.example.peer\"
{extra}"
            ),
        );
        let output = run(dir.path(), &["bundle", "--format", "deb"]);
        assert!(!output.status.success(), "{extra} must be rejected");
        let stderr = stderr(&output);
        assert!(stderr.contains(expected), "{extra}: {stderr}");
    }
}

/// `--binary-path` stands in for a single executable only.
#[test]
fn binary_path_is_rejected_for_a_multi_executable_selection() {
    let dir = tempfile::tempdir().unwrap();
    write_package(
        dir.path(),
        &format!(
            "{HEAD}
[[bin]]
name = \"demo-bin\"
path = \"src/bin/demo.rs\"

[package.metadata.bundle]
identifier = \"com.example.peer\"

[package.metadata.bundle.executables.peer]

[package.metadata.bundle.executables.demo-bin]
"
        ),
    );
    fs::write(dir.path().join("src/bin/demo.rs"), "fn main() {}\n").unwrap();
    let prebuilt = dir.path().join("prebuilt");
    fs::write(&prebuilt, b"dummy binary content").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cargo-bundle"))
        .arg("bundle")
        .args(["--format", "deb", "--binary-path"])
        .arg(&prebuilt)
        .current_dir(dir.path())
        .env("CARGO_BUNDLE_SKIP_BUILD", "1")
        .output()
        .unwrap();
    assert!(!output.status.success(), "two executables cannot share it");
    let stderr = stderr(&output);
    assert!(stderr.contains("--binary-path"), "{stderr}");
    assert!(stderr.contains("demo-bin, peer"), "{stderr}");
}
