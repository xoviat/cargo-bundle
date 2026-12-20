// Integration test binaries each pull in a different subset of these helpers,
// and most are platform specific, so not every binary uses all of them.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

pub fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The path cargo-bundle resolves for the built binary `name` in `dir`,
/// including the platform's executable suffix (`.exe` on Windows).
pub fn executable_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

pub fn cargo_bundle_bin() -> PathBuf {
    project_root().join("target/debug/cargo-bundle")
}

#[cfg(test)]
#[allow(dead_code)] // Used in tests
pub fn parse_bundle_paths(stdout: &str) -> Vec<PathBuf> {
    stdout
        .lines()
        .filter(|line| line.starts_with("        "))
        .map(|line| PathBuf::from(line.trim()))
        .collect()
}

/// Places a valid-enough binary where `cargo bundle` expects the build
/// artifact of the standalone example crate, so the bundle can be produced
/// with `CARGO_BUNDLE_SKIP_BUILD=1`.
pub fn setup_example_binary(name: &str) {
    let bin_dir = project_root()
        .join("examples")
        .join(name)
        .join("target/debug");
    fs::create_dir_all(&bin_dir).unwrap();
    let bin_path = executable_path(&bin_dir, name);

    #[cfg(target_os = "macos")]
    // macOS copies the binary into the .app; use a for realsies Mach-O so the copy runs.
    let contents = fs::read(cargo_bundle_bin()).unwrap();
    #[cfg(not(target_os = "macos"))]
    let contents = b"dummy binary content".to_vec();

    fs::write(&bin_path, &contents).unwrap();

    // `cargo bundle` names the artifact after the OS the bundle format targets
    // rather than the host's, so a `deb` bundle produced on Windows looks for
    // `name` instead of `name.exe`.  Seed that name as well so the fixture
    // satisfies both lookups: `--binary-path` resolves the host-suffixed name
    // explicitly, while a plain bundle resolves the format-suffixed one.
    let format_expected = bin_dir.join(name);
    if format_expected != bin_path {
        fs::write(&format_expected, &contents).unwrap();
    }
}
