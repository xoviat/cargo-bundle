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

/// A file lock serializing the tests of one binary that share the on-disk
/// state named by `tag`.
///
/// Tests inside a binary run in parallel.  Where two of them use the same
/// directory, one test's seeding writes can overlap the other's
/// `cargo-bundle` child reading those files - the overlap that coincided
/// with a Windows sharing violation in `multiple_bins`.  Probing showed
/// Rust's own handles permit that concurrent access, so the conflicting
/// handle came from outside the test tree (an OS scanner invited by our
/// read/write overlap); the overlap itself is the only controllable part.
/// The same serialization also stops `go-app`'s probe-file assertion from
/// racing the other test's `cargo metadata`.  Nothing else here needs a
/// lock: `cargo build` and `cargo metadata` serialize on cargo's own locks,
/// and every bundle output directory in these tests is disjoint.
///
/// A *file* lock rather than an in-process mutex, so it still serializes if
/// cargo ever runs test binaries as separate processes at once.  It is
/// held for the whole test - children included - until the returned handle
/// is dropped, and the OS releases it if a process dies.
pub fn lock_shared_dir(tag: &str) -> fs::File {
    let directory = project_root().join("target/test-locks");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{tag}.lock"));
    let file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .unwrap_or_else(|error| panic!("failed to open {path:?}: {error}"));
    file.lock()
        .unwrap_or_else(|error| panic!("failed to lock {path:?}: {error}"));
    file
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
