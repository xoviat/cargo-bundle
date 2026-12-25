//! Bundling a package that ships several executables, only some of which are
//! GUI applications: every GUI executable gets its own launcher, and no
//! executable has any special status.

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
        // The Windows package types look for the `.exe`-suffixed name.
        fs::write(bin_dir.join(format!("{name}.exe")), b"dummy binary content").unwrap();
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

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Builds the `deb` package and returns the directory it was staged in.
fn build_deb() -> PathBuf {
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

    deb_path
        .parent()
        .unwrap()
        .join(deb_path.file_stem().unwrap())
}

#[test]
fn deb_ships_every_executable_and_one_launcher_per_gui_executable() {
    let _lock = common::lock_shared_dir("multi-bin");
    let package_dir = build_deb();

    // Every declared executable is shipped next to the others.
    for name in ["multibin", "multibin-tool", "multibin-helper"] {
        let executable = package_dir.join(format!("data/usr/bin/{name}"));
        assert!(executable.exists(), "{executable:?} was not bundled");
    }

    // Each GUI executable gets its own launcher; the non-GUI one gets none.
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

    // Launcher icons are installed under the launcher names, one set per
    // GUI executable; the bundle-wide `icon` default is not the only source.
    for name in ["multibin", "multibin-tool"] {
        let icon = package_dir.join(format!(
            "data/usr/share/icons/hicolor/scalable/apps/{name}.svg"
        ));
        assert!(icon.exists(), "no launcher icon for {name}: {icon:?}");
    }

    // Every launcher carries its own arguments, MIME types, WM class,
    // actions and localizations - the settings of another executable never
    // leak into it.
    let main_entry =
        fs::read_to_string(package_dir.join("data/usr/share/applications/multibin.desktop"))
            .unwrap();
    assert!(main_entry.contains("Exec=multibin %F\n"), "{main_entry}");
    assert!(
        main_entry.contains("MimeType=application/x-multibin;\n"),
        "{main_entry}"
    );
    assert!(
        main_entry.contains("StartupWMClass=multibin\n"),
        "{main_entry}"
    );
    assert!(main_entry.contains("Name=MultiBin\n"), "{main_entry}");
    assert!(main_entry.contains("Icon=multibin\n"), "{main_entry}");
    assert!(main_entry.contains("Actions=open;\n"), "{main_entry}");
    assert!(
        main_entry.contains("[Desktop Action open]\n"),
        "{main_entry}"
    );
    assert!(
        main_entry.contains("Exec=multibin --open\n"),
        "{main_entry}"
    );
    assert!(
        main_entry.contains("Name[fr]=MultiBin français\n"),
        "{main_entry}"
    );

    let tool_entry =
        fs::read_to_string(package_dir.join("data/usr/share/applications/multibin-tool.desktop"))
            .unwrap();
    assert!(tool_entry.contains("Exec=multibin-tool\n"), "{tool_entry}");
    assert!(!tool_entry.contains("%F"), "{tool_entry}");
    assert!(
        tool_entry.contains("MimeType=application/x-multibin-tool;\n"),
        "{tool_entry}"
    );
    assert!(tool_entry.contains("Terminal=true\n"), "{tool_entry}");
    assert!(tool_entry.contains("Name=MultiBin Tool\n"), "{tool_entry}");
    assert!(
        tool_entry.contains("Comment=The MultiBin tool\n"),
        "{tool_entry}"
    );
    assert!(tool_entry.contains("Icon=multibin-tool\n"), "{tool_entry}");
    assert!(!tool_entry.contains("Actions="), "{tool_entry}");
    assert!(!tool_entry.contains("StartupWMClass="), "{tool_entry}");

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
}

/// Single-application containers and the bare executable cannot represent
/// several GUI applications, while `msi`/`wxsmsi`/`deb` can.
#[test]
fn formats_that_cannot_carry_every_launcher_fail_with_a_fix() {
    let _lock = common::lock_shared_dir("multi-bin");
    for (format, expected) in [
        ("exe", "exactly one executable"),
        ("osx", "single application container"),
        ("dmg", "single application container"),
        ("appimage", "single application container"),
        ("ios", "exactly one executable"),
        ("ipa", "exactly one executable"),
    ] {
        let output = run_bundle(&["bundle", "--format", format]);
        assert!(
            !output.status.success(),
            "expected cargo-bundle to reject several GUI applications for `{format}`"
        );
        let stderr = stderr(&output);
        assert!(
            stderr.contains(expected),
            "`{format}`: unexpected error:\n{stderr}"
        );
        assert!(
            stderr.contains("multibin-tool"),
            "`{format}`: the GUI executables must be named:\n{stderr}"
        );
        assert!(
            stderr.contains("Fix this"),
            "`{format}`: the error must say how to fix it:\n{stderr}"
        );
    }

    // The formats that carry one entry point per GUI application accept the
    // same selection (they are only checked here; building them is covered
    // by the `msi` unit tests).
    let output = run_bundle(&["bundle", "--format", "msi"]);
    assert!(
        output.status.success(),
        "msi must accept several GUI executables:\n{}",
        stderr(&output)
    );
}
