//! A bundle of non-GUI executables and services: no application launcher is
//! required, and none is synthesized.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn fixture_dir() -> PathBuf {
    common::project_root().join("tests/fixtures/headless-service")
}

fn setup_fixture_binaries() {
    let bin_dir = fixture_dir().join("target/debug");
    fs::create_dir_all(&bin_dir).unwrap();
    for name in ["headless-cli", "headlessd"] {
        fs::write(bin_dir.join(name), b"dummy binary content").unwrap();
    }
}

fn run_bundle(args: &[&str]) -> std::process::Output {
    setup_fixture_binaries();
    Command::new(common::cargo_bundle_bin())
        .args(args)
        .current_dir(fixture_dir())
        .env("CARGO_BUNDLE_SKIP_BUILD", "1")
        .output()
        .expect("Failed to execute cargo-bundle")
}

/// A package of non-GUI executables and a service is valid for `deb`: the
/// systemd unit and its scripts are generated, and no `.desktop` launcher
/// is required (or created).
#[test]
fn deb_packages_a_service_without_any_launcher() {
    let _lock = common::lock_shared_dir("headless-service");
    let output = run_bundle(&["bundle", "--format", "deb"]);
    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let bundle_paths = common::parse_bundle_paths(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    let deb_path = &bundle_paths[0];
    let package_dir = deb_path
        .parent()
        .unwrap()
        .join(deb_path.file_stem().unwrap());

    // Both executables ship; neither gets a `.desktop` file.
    for name in ["headless-cli", "headlessd"] {
        assert!(
            package_dir.join(format!("data/usr/bin/{name}")).exists(),
            "{name} was not bundled"
        );
        assert!(
            !package_dir
                .join(format!("data/usr/share/applications/{name}.desktop"))
                .exists(),
            "a non-GUI executable must not get a launcher"
        );
    }
    let applications = package_dir.join("data/usr/share/applications");
    assert!(
        !applications.exists() || fs::read_dir(&applications).unwrap().next().is_none(),
        "a service-only package must not contain any .desktop file"
    );

    // The service becomes a systemd unit started by the maintainer scripts.
    let unit_path = package_dir.join("data/usr/lib/systemd/system/headlessd.service");
    let unit = fs::read_to_string(&unit_path)
        .unwrap_or_else(|error| panic!("systemd unit missing at {unit_path:?}: {error}"));
    assert!(
        unit.contains("ExecStart=/usr/bin/headlessd --service\n"),
        "{unit}"
    );
    assert!(unit.contains("Restart=on-failure\n"), "{unit}");

    let postinst = fs::read_to_string(package_dir.join("control/postinst")).unwrap();
    assert!(
        postinst.contains("systemctl enable headlessd.service"),
        "{postinst}"
    );
    assert!(
        postinst.contains("systemctl start headlessd.service"),
        "{postinst}"
    );
    let postrm = fs::read_to_string(package_dir.join("control/postrm")).unwrap();
    assert!(
        postrm.contains("systemctl disable headlessd.service"),
        "{postrm}"
    );
}

/// A single-application container still needs a launch target when the
/// selection has no GUI executable: the entry point has to be named.
#[test]
fn headless_selections_never_silently_pick_a_launch_target() {
    let _lock = common::lock_shared_dir("headless-service");
    for format in ["osx", "appimage"] {
        let output = run_bundle(&["bundle", "--format", format]);
        assert!(
            !output.status.success(),
            "`{format}` must not guess a launch target"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("entrypoint"),
            "`{format}`: unexpected error:\n{stderr}"
        );
        assert!(
            stderr.contains("headless-cli, headlessd"),
            "`{format}`: the selection must be named:\n{stderr}"
        );
    }
}
