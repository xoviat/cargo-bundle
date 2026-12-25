mod common;

use std::process::Command;

/// The standalone `examples/hello` crate that gets bundled here.
fn example_dir() -> std::path::PathBuf {
    common::project_root().join("examples/hello")
}

#[test]
#[cfg(target_os = "macos")]
fn osx() {
    use std::fs;
    let _lock = common::lock_shared_dir("hello");
    common::setup_example_binary("hello");

    let example = example_dir();
    let output = Command::new(common::cargo_bundle_bin())
        .args(["bundle", "--format", "osx"])
        .current_dir(&example)
        .env("CARGO_BUNDLE_SKIP_BUILD", "1")
        .output()
        .expect("Failed to execute cargo-bundle");

    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let app_path = example.join("target/debug/bundle/osx/hello.app");
    assert!(app_path.exists(), "App bundle not found at {:?}", app_path);

    // SVG icon should have been converted to ICNS.
    let icns_path = app_path.join("Contents/Resources/hello.icns");
    assert!(icns_path.exists(), "ICNS not found at {:?}", icns_path);
    assert!(
        fs::metadata(&icns_path).unwrap().len() > 0,
        "ICNS file is empty"
    );
}

#[test]
fn deb() {
    let _lock = common::lock_shared_dir("hello");
    common::setup_example_binary("hello");

    let example = example_dir();
    let output = Command::new(common::cargo_bundle_bin())
        .args(["bundle", "--format", "deb"])
        .current_dir(&example)
        .env("CARGO_BUNDLE_SKIP_BUILD", "1")
        .output()
        .expect("Failed to execute cargo-bundle");

    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let bundle_paths = common::parse_bundle_paths(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(bundle_paths.len(), 1, "Expected exactly one bundle path");
    let deb_path = &bundle_paths[0];
    assert!(
        deb_path.exists(),
        "Debian package not found at {:?}",
        deb_path
    );

    // SVG should be copied to the scalable hicolor directory.
    let package_dir = deb_path
        .parent()
        .unwrap()
        .join(deb_path.file_stem().unwrap());
    let svg_path = package_dir.join("data/usr/share/icons/hicolor/scalable/apps/hello.svg");
    assert!(
        svg_path.exists(),
        "SVG icon not found in deb data at {:?}",
        svg_path
    );
}

#[test]
fn deb_uses_prebuilt_binary_without_running_cargo_build() {
    let _lock = common::lock_shared_dir("hello");
    common::setup_example_binary("hello");

    let example = example_dir();
    let binary = common::executable_path(&example.join("target/debug"), "hello");
    let output = Command::new(common::cargo_bundle_bin())
        .args([
            "bundle",
            "--format",
            "deb",
            // This target is valid package metadata, but is not installed on
            // the test host. A cargo build would fail before packaging.
            "--target",
            "aarch64-unknown-linux-gnu",
            "--binary-path",
        ])
        .arg(&binary)
        .current_dir(&example)
        .output()
        .expect("Failed to execute cargo-bundle");

    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let bundle_paths = common::parse_bundle_paths(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(bundle_paths.len(), 1, "Expected exactly one bundle path");
    assert!(bundle_paths[0].exists(), "Debian package was not created");
}
