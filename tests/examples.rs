//! End-to-end checks for the showcase crates in `examples/`: every manifest
//! must keep parsing under strict deserialization, every selection must
//! resolve, and each example must produce the files its manifest promises.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn example_dir(name: &str) -> PathBuf {
    common::project_root().join("examples").join(name)
}

/// Seeds dummy executables in `bin_dir`, since the showcase crates are
/// bundled with `CARGO_BUNDLE_SKIP_BUILD`.  Both spellings are written: the
/// format-suffixed name a deb (or other non-Windows format) looks for, and
/// the `.exe` a Windows format wants.
fn seed_binaries_in(bin_dir: &Path, targets: &[&str]) {
    fs::create_dir_all(bin_dir).unwrap();
    for target in targets {
        fs::write(bin_dir.join(target), b"dummy binary content").unwrap();
        fs::write(
            bin_dir.join(format!("{target}.exe")),
            b"dummy binary content",
        )
        .unwrap();
    }
}

fn seed_binaries(example: &str, targets: &[&str]) {
    seed_binaries_in(&example_dir(example).join("target/debug"), targets);
}

/// Seeds where a build with `--target <triple>` lands:
/// `target/<triple>/<profile>`.
fn seed_target_binaries(example: &str, triple: &str, targets: &[&str]) {
    let bin_dir = example_dir(example)
        .join("target")
        .join(triple)
        .join("debug");
    seed_binaries_in(&bin_dir, targets);
}

/// Seeds `kind = "example"` targets in the examples output directory
/// (`target/<profile>/examples/<name>`).
fn seed_example_binaries(example: &str, targets: &[&str]) {
    let bin_dir = example_dir(example).join("target/debug/examples");
    fs::create_dir_all(&bin_dir).unwrap();
    for target in targets {
        fs::write(bin_dir.join(target), b"dummy binary content").unwrap();
        fs::write(
            bin_dir.join(format!("{target}.exe")),
            b"dummy binary content",
        )
        .unwrap();
    }
}

fn run_bundle(example: &str, args: &[&str]) -> std::process::Output {
    Command::new(common::cargo_bundle_bin())
        .args(args)
        .current_dir(example_dir(example))
        .env("CARGO_BUNDLE_SKIP_BUILD", "1")
        .output()
        .expect("Failed to execute cargo-bundle")
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_succeeded(example: &str, output: &std::process::Output) -> String {
    assert!(
        output.status.success(),
        "cargo-bundle failed in examples/{example}:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(output)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Bundles `example` as `deb` and returns the directory it was staged in.
fn build_deb(example: &str) -> PathBuf {
    let output = run_bundle(example, &["bundle", "--format", "deb"]);
    let stdout = assert_succeeded(example, &output);

    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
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

/// The suite is the full-manifest showcase: four peer executables, one
/// launcher per GUI executable, bundle-wide resources, `deb.depends`, the
/// `version` override and a service with every Linux-only key.
#[test]
fn suite_deb_ships_peer_executables_launchers_resources_and_service() {
    let _lock = common::lock_shared_dir("suite");
    seed_binaries("suite", &["acme", "acme-admin", "acme-cli", "acmed"]);
    let package_dir = build_deb("suite");

    // Every peer executable ships; none of them is special.
    for name in ["acme", "acme-admin", "acme-cli", "acmed"] {
        let executable = package_dir.join(format!("data/usr/bin/{name}"));
        assert!(executable.exists(), "{executable:?} was not bundled");
    }

    // One `.desktop` per GUI executable; the non-GUI pair gets none.
    for name in ["acme", "acme-admin"] {
        let desktop = package_dir.join(format!("data/usr/share/applications/{name}.desktop"));
        assert!(desktop.exists(), "{desktop:?} was not bundled");
    }
    for name in ["acme-cli", "acmed"] {
        let desktop = package_dir.join(format!("data/usr/share/applications/{name}.desktop"));
        assert!(!desktop.exists(), "{desktop:?} must not exist");
    }

    // The complete Linux launcher table lands in the GUI's `.desktop`, and
    // each launcher carries only its own settings.
    let desktop =
        fs::read_to_string(package_dir.join("data/usr/share/applications/acme.desktop")).unwrap();
    assert!(desktop.contains("Exec=acme %F"), "{desktop}");
    assert!(
        desktop.contains("MimeType=application/x-acme;"),
        "{desktop}"
    );
    assert!(desktop.contains("StartupWMClass=acme"), "{desktop}");
    assert!(desktop.contains("Actions=new-window;open;"), "{desktop}");
    assert!(desktop.contains("Name[fr]="), "{desktop}");
    assert!(desktop.contains("Keywords[fr]="), "{desktop}");
    let admin =
        fs::read_to_string(package_dir.join("data/usr/share/applications/acme-admin.desktop"))
            .unwrap();
    assert!(admin.contains("Terminal=true"), "{admin}");
    assert!(
        !admin.contains("MimeType=application/x-acme;"),
        "launcher settings leaked between executables:\n{admin}"
    );

    // Bundle-wide resources: a directory and a glob, under a
    // package-derived path.
    assert!(
        package_dir
            .join("data/usr/lib/acme-suite/assets/welcome.txt")
            .exists()
    );
    assert!(
        package_dir
            .join("data/usr/lib/acme-suite/templates/message.tmpl")
            .exists()
    );

    // `deb.depends` and the bundle-level `version` override.
    let control = fs::read_to_string(package_dir.join("control/control")).unwrap();
    assert!(control.contains("Depends: libssl3"), "{control}");
    assert!(control.contains("Version: 1.4.0"), "{control}");

    // The service becomes a systemd unit with its Linux-only keys.
    let unit =
        fs::read_to_string(package_dir.join("data/usr/lib/systemd/system/acmed.service")).unwrap();
    assert!(
        unit.contains("ExecStart=/usr/bin/acmed --service"),
        "{unit}"
    );
    assert!(unit.contains("Restart=on-failure"), "{unit}");
    assert!(unit.contains("WantedBy=multi-user.target"), "{unit}");
}

/// The same selection as an MSI: the Windows service rows and the second
/// GUI application's Start Menu launcher.
#[test]
fn suite_msi_carries_the_windows_service_and_both_launchers() {
    let _lock = common::lock_shared_dir("suite");
    seed_binaries("suite", &["acme", "acme-admin", "acme-cli", "acmed"]);
    let output = run_bundle("suite", &["bundle", "--format", "msi"]);
    let stdout = assert_succeeded("suite", &output);

    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    let bytes = fs::read(&bundle_paths[0]).unwrap();
    for expected in ["acmed", "RpcSs", "Acme Administration"] {
        assert!(
            bytes
                .windows(expected.len())
                .any(|w| w == expected.as_bytes()),
            "the MSI does not contain {expected:?}"
        );
    }
}

/// Several non-GUI executables: the deb ships them without synthesizing a
/// single launcher.
#[test]
fn headless_deb_ships_no_launchers() {
    let _lock = common::lock_shared_dir("headless");
    seed_binaries("headless", &["acme-cli", "acme-convert"]);
    let package_dir = build_deb("headless");

    for name in ["acme-cli", "acme-convert"] {
        let executable = package_dir.join(format!("data/usr/bin/{name}"));
        assert!(executable.exists(), "{executable:?} was not bundled");
        let desktop = package_dir.join(format!("data/usr/share/applications/{name}.desktop"));
        assert!(!desktop.exists(), "{desktop:?} must not exist");
    }
    let applications = package_dir.join("data/usr/share/applications");
    assert!(
        !applications.exists() || fs::read_dir(&applications).unwrap().next().is_none(),
        "a headless bundle must not contain any .desktop file"
    );
}

/// A `.app` of the headless package launches the executable named by
/// `macos.entrypoint` and marks itself background-only.  (`osx` is only
/// asserted where it is a supported host format, as in `tests/hello.rs`.)
#[cfg(target_os = "macos")]
#[test]
fn headless_osx_uses_the_configured_entrypoint() {
    let _lock = common::lock_shared_dir("headless");
    seed_binaries("headless", &["acme-cli", "acme-convert"]);
    let output = run_bundle("headless", &["bundle", "--format", "osx"]);
    assert_succeeded("headless", &output);

    let app = example_dir("headless").join("target/debug/bundle/osx/Acme Tools.app");
    let info = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    assert!(
        info.contains("<key>CFBundleExecutable</key>\n  <string>acme-cli</string>"),
        "the entry point was not used:\n{info}"
    );
    assert!(
        info.contains("<key>LSBackgroundOnly</key>\n  <true/>"),
        "a bundle without a GUI executable must be background-only:\n{info}"
    );
}

/// `kind = "example"` ships Cargo example targets from the examples output
/// directory; the binary without an `executables` table stays unselected.
#[test]
fn example_target_deb_ships_only_the_selected_example_targets() {
    seed_example_binaries("example-target", &["demo", "demo-report"]);
    // `host-tool` is deliberately not seeded: it has no
    // `[package.metadata.bundle.executables]` table, so bundling must
    // succeed without ever building or packaging it.
    let package_dir = build_deb("example-target");

    for name in ["demo", "demo-report"] {
        let executable = package_dir.join(format!("data/usr/bin/{name}"));
        assert!(executable.exists(), "{executable:?} was not bundled");
    }
    assert!(
        !package_dir.join("data/usr/bin/host-tool").exists(),
        "an unselected target must not be bundled"
    );
    assert!(
        package_dir
            .join("data/usr/share/applications/demo.desktop")
            .exists(),
        "the GUI example target gets a launcher"
    );
    assert!(
        !package_dir
            .join("data/usr/share/applications/demo-report.desktop")
            .exists(),
        "the non-GUI example target gets none"
    );
}

/// The `[macos]` table is strict like everything else: parsing it is part
/// of what this example exercises, even for a format that ignores it.
#[test]
fn macos_manifest_parses_and_bundles_for_deb() {
    seed_binaries("macos", &["macos-demo"]);
    let package_dir = build_deb("macos");

    let icon = package_dir.join("data/usr/share/icons/hicolor/scalable/apps/macos-demo.svg");
    assert!(icon.exists(), "{icon:?} was not bundled");
    assert!(
        package_dir
            .join("data/usr/share/applications/macos-demo.desktop")
            .exists()
    );
}

/// All three signing tables are configured, so the Linux formats demand a
/// Sigstore identity token before they will produce an artifact.  The
/// manifest itself must have parsed and resolved for the error to be this
/// specific one.
#[test]
fn signing_manifest_needs_its_secrets() {
    seed_binaries("signing", &["signed-demo"]);
    let output = run_bundle("signing", &["bundle", "--format", "deb"]);
    assert!(
        !output.status.success(),
        "bundling must not succeed without signing secrets"
    );
    assert!(
        stderr(&output).contains("SIGSTORE_ID_TOKEN"),
        "unexpected error:\n{}",
        stderr(&output)
    );
}

/// The `apk` format packages a NativeActivity `cdylib` given with
/// `--binary-path`, carrying the `[android]` manifest, the assets and the
/// largest icon.
#[test]
fn android_apk_carries_the_manifest_assets_and_native_library() {
    let example = example_dir("android");
    let library = example.join("target/aarch64-linux-android/debug/libandroid_native.so");
    fs::create_dir_all(library.parent().unwrap()).unwrap();
    fs::copy(
        common::project_root().join("tests/fixtures/android/libpostcard.so"),
        &library,
    )
    .unwrap();
    // The manifest's `signing_key` must exist for a signed APK; the fixture
    // key is test-only.  Remove it again before asserting anything.
    let key = example.join("release-signing.pem");
    fs::copy(
        common::project_root().join("tests/fixtures/android/test-only.pem"),
        &key,
    )
    .unwrap();
    let library_arg = library.to_str().unwrap().to_owned();
    let output = run_bundle(
        "android",
        &[
            "bundle",
            "--format",
            "apk",
            "--target",
            "aarch64-linux-android",
            "--binary-path",
            &library_arg,
        ],
    );
    let _ = fs::remove_file(&key);
    let stdout = assert_succeeded("android", &output);

    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    let mut archive = apk::Apk::open(&bundle_paths[0]).unwrap();
    // Compare against the file on disk rather than literal bytes: a Windows
    // checkout may hold CRLF line endings for this text file.
    assert_eq!(
        archive.read("assets/greeting.txt").unwrap(),
        fs::read(example.join("greeting.txt")).unwrap(),
        "the asset must be a verbatim copy of the resource"
    );
    assert_eq!(
        archive.read("lib/arm64-v8a/libandroid_native.so").unwrap(),
        fs::read(&library).unwrap()
    );
    let manifest = archive.manifest().unwrap();
    assert_eq!(manifest.package(), Some("com.example.androiddemo"));
    assert_eq!(manifest.version_code(), Some(1));
    assert_eq!(
        manifest.min_sdk().api_level().unwrap().get(),
        24,
        "min_sdk from the manifest"
    );
    assert_eq!(
        manifest.target_sdk().unwrap().api_level().unwrap().get(),
        35
    );
    assert!(
        manifest
            .permissions()
            .any(|name| name == "android.permission.INTERNET")
    );
}

/// An IPA wraps the single GUI executable in `Payload/<name>.app`.
#[test]
fn ios_ipa_wraps_the_gui_application() {
    // The `--target` flag moves the output directory under
    // `target/<triple>/`, so the binary must be seeded there.
    seed_target_binaries("ios", "aarch64-apple-ios", &["ios-demo"]);
    let output = run_bundle(
        "ios",
        &["bundle", "--format", "ipa", "--target", "aarch64-apple-ios"],
    );
    let stdout = assert_succeeded("ios", &output);

    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    let ipa_path = &bundle_paths[0];
    assert!(
        ipa_path.extension().is_some_and(|ext| ext == "ipa"),
        "not an IPA: {ipa_path:?}"
    );
    let archive = zip::ZipArchive::new(fs::File::open(ipa_path).unwrap()).unwrap();
    let names: Vec<String> = archive
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .any(|name| name == "Payload/iOS Demo.app/ios-demo"),
        "the IPA does not contain the application: {names:?}"
    );
}

/// The service example has no `executables` table: its sole binary is
/// selected implicitly and hosts the Windows service the MSI registers.
#[test]
fn service_msi_registers_the_implicitly_selected_executable() {
    seed_binaries("service", &["service-example"]);
    let output = run_bundle("service", &["bundle", "--format", "msi"]);
    let stdout = assert_succeeded("service", &output);

    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    let bytes = fs::read(&bundle_paths[0]).unwrap();
    for expected in ["CargoBundleExampleService", "RpcSs", "service-example"] {
        assert!(
            bytes
                .windows(expected.len())
                .any(|w| w == expected.as_bytes()),
            "the MSI does not contain {expected:?}"
        );
    }
}

fn go_is_installed() -> bool {
    match Command::new("go").arg("version").output() {
        Ok(_) => true,
        Err(_) => {
            eprintln!("skipping Go example test: the Go compiler is not installed");
            false
        }
    }
}

/// A pure Go package: `cargo bundle` runs `go build` for both targets and
/// the deb carries both, with a launcher for the GUI executable only.
#[test]
fn go_app_bundles_with_the_go_compiler() {
    if !go_is_installed() {
        return;
    }
    let output = Command::new(common::cargo_bundle_bin())
        .args(["bundle", "--format", "deb"])
        .current_dir(example_dir("go-app"))
        .output()
        .expect("Failed to execute cargo-bundle");
    let stdout = assert_succeeded("go-app", &output);

    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    let deb_path = &bundle_paths[0];
    let package_dir = deb_path
        .parent()
        .unwrap()
        .join(deb_path.file_stem().unwrap());
    for name in ["go-app", "go-tool"] {
        let executable = package_dir.join(format!("data/usr/bin/{name}"));
        assert!(executable.exists(), "{executable:?} was not bundled");
    }
    assert!(
        package_dir
            .join("data/usr/share/applications/go-app.desktop")
            .exists(),
        "the GUI Go executable gets a launcher"
    );
    assert!(
        !package_dir
            .join("data/usr/share/applications/go-tool.desktop")
            .exists(),
        "the non-GUI Go executable gets none"
    );
}

/// Mixed Rust + Go: each half is built by its own compiler and both are
/// packaged.  `msi` is used on Windows because a `deb` built there looks
/// for the Rust binary's extensionless name, which `cargo build` never
/// produces (see `tests/mixed_app.rs`).
#[test]
fn mixed_bundles_rust_and_go_together() {
    if !go_is_installed() {
        return;
    }
    let format = if cfg!(windows) { "msi" } else { "deb" };
    let output = Command::new(common::cargo_bundle_bin())
        .args(["bundle", "--format", format])
        .current_dir(example_dir("mixed"))
        .output()
        .expect("Failed to execute cargo-bundle");
    let stdout = assert_succeeded("mixed", &output);

    let suffix = if cfg!(windows) { ".exe" } else { "" };
    for name in ["mixed-rust", "mixed-go"] {
        let binary = example_dir("mixed")
            .join("target/debug")
            .join(format!("{name}{suffix}"));
        assert!(binary.is_file(), "{binary:?} was not built");
    }
    let bundle_paths = common::parse_bundle_paths(&stdout);
    assert_eq!(bundle_paths.len(), 1, "expected exactly one bundle path");
    assert!(
        bundle_paths[0].is_file(),
        "bundle missing at {:?}",
        bundle_paths[0]
    );
}
