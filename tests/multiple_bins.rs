//! Bundling a package that ships several executables, only some of which are
//! GUI applications.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn fixture_dir() -> PathBuf {
    common::project_root().join("tests/fixtures/multi-bin")
}

/// Places dummy executables where `cargo-bundle` resolves them, since the
/// fixture is bundled with `CARGO_BUNDLE_SKIP_BUILD`.
fn setup_fixture_binaries() {
    let bin_dir = fixture_dir().join("target/debug");
    fs::create_dir_all(&bin_dir).unwrap();
    for name in ["multibin", "multibin-tool", "multibin-helper"] {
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

#[test]
fn deb_ships_every_executable_and_only_gui_entry_points() {
    let output = run_bundle(&["bundle", "--format", "deb"]);
    assert!(
        output.status.success(),
        "cargo-bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "Expected exactly one bundle path");
    let deb_path = &bundle_paths[0];
    assert!(
        deb_path.exists(),
        "Debian package not found at {deb_path:?}"
    );

    let package_dir = deb_path
        .parent()
        .unwrap()
        .join(deb_path.file_stem().unwrap());

    // Every entry of `bins` is shipped next to the others.
    for name in ["multibin", "multibin-tool", "multibin-helper"] {
        let executable = package_dir.join(format!("data/usr/bin/{name}"));
        assert!(executable.exists(), "{executable:?} was not bundled");
    }

    // The main executable and `multibin-tool` are GUI applications;
    // `multibin-helper` is not, so it gets no launcher entry.
    for name in ["multibin", "multibin-tool"] {
        let desktop_entry = package_dir.join(format!("data/usr/share/applications/{name}.desktop"));
        assert!(
            desktop_entry.exists(),
            "GUI executable {name} has no .desktop file"
        );
    }
    let helper_entry = package_dir.join("data/usr/share/applications/multibin-helper.desktop");
    assert!(
        !helper_entry.exists(),
        "non-GUI executable multibin-helper must not get a .desktop file"
    );

    // The same service definition that the Windows formats turn into
    // `ServiceInstall` rows becomes a systemd unit here.
    let unit_path = package_dir.join("data/usr/lib/systemd/system/multibin-worker.service");
    let unit = fs::read_to_string(&unit_path)
        .unwrap_or_else(|error| panic!("systemd unit missing at {unit_path:?}: {error}"));
    assert!(unit.contains("[Unit]\n"), "{unit}");
    assert!(unit.contains("Description=The MultiBin worker\n"), "{unit}");
    assert!(unit.contains("After=network.target\n"), "{unit}");
    assert!(
        unit.contains("ExecStart=/usr/bin/multibin-helper --service\n"),
        "{unit}"
    );
    assert!(unit.contains("Restart=on-failure\n"), "{unit}");
    assert!(unit.contains("WantedBy=multi-user.target\n"), "{unit}");

    // The package enables, starts, stops and removes the unit.
    let postinst = fs::read_to_string(package_dir.join("control/postinst")).unwrap();
    assert!(postinst.starts_with("#!/bin/sh\n"), "{postinst}");
    assert!(
        postinst.contains("systemctl enable multibin-worker.service"),
        "{postinst}"
    );
    assert!(
        postinst.contains("systemctl start multibin-worker.service"),
        "{postinst}"
    );
    let prerm = fs::read_to_string(package_dir.join("control/prerm")).unwrap();
    assert!(
        prerm.contains("systemctl stop multibin-worker.service"),
        "{prerm}"
    );
    let postrm = fs::read_to_string(package_dir.join("control/postrm")).unwrap();
    assert!(
        postrm.contains("systemctl disable multibin-worker.service"),
        "{postrm}"
    );

    // Each entry points at its own executable and name.
    let tool_entry =
        fs::read_to_string(package_dir.join("data/usr/share/applications/multibin-tool.desktop"))
            .unwrap();
    assert!(tool_entry.contains("Exec=multibin-tool\n"), "{tool_entry}");
    assert!(tool_entry.contains("Name=MultiBin Tool\n"), "{tool_entry}");
    assert!(
        tool_entry.contains("Comment=The MultiBin tool\n"),
        "{tool_entry}"
    );
}

#[test]
fn single_entry_point_format_fails_for_multiple_gui_applications() {
    let output = run_bundle(&["bundle", "--format", "exe"]);
    assert!(
        !output.status.success(),
        "expected cargo-bundle to reject several GUI applications for `exe`"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot package multiple GUI applications"),
        "unexpected error:\n{stderr}"
    );
    assert!(
        stderr.contains("multibin-tool"),
        "unexpected error:\n{stderr}"
    );
    assert!(stderr.contains("`deb`"), "unexpected error:\n{stderr}");
}
