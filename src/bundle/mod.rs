mod apk_bundle;
mod category;
mod common;
mod dmg_bundle;
#[cfg(unix)]
mod dmg_finder;
mod ios_bundle;
mod ipa_bundle;
mod license_rtf;
mod licenses;
mod linux;
mod localization;
mod msi_bundle;
mod msi_ui;
mod osx_bundle;
mod settings;
mod signing;
mod sigstore_provider;
mod windows;
mod wxsmsi_bundle;

pub use self::common::{print_error, print_finished};
pub use self::settings::{BuildArtifact, PackageType, Settings};
use crate::bundle::linux::{appimage, deb_bundle, rpm_bundle};
use std::path::PathBuf;

pub fn bundle_project(settings: Settings) -> crate::Result<Vec<PathBuf>> {
    let package_types = settings.package_types()?;
    validate_bundle_inputs(&settings, &package_types)?;
    let mut paths = Vec::new();
    for package_type in package_types {
        let mut package_paths = match package_type {
            PackageType::AndroidApk => apk_bundle::bundle_project(&settings)?,
            PackageType::OsxBundle => osx_bundle::bundle_project(&settings)?,
            PackageType::OsxDmg => dmg_bundle::bundle_project(&settings)?,
            PackageType::IosBundle => ios_bundle::bundle_project(&settings)?,
            PackageType::IosIpa => ipa_bundle::bundle_project(&settings)?,
            PackageType::WindowsMsi => msi_bundle::bundle_project(&settings)?,
            PackageType::WxsMsi => wxsmsi_bundle::bundle_project(&settings)?,
            PackageType::WindowsBundle => windows::exe_bundle::bundle_project(&settings)?,
            PackageType::Deb => deb_bundle::bundle_project(&settings)?,
            PackageType::Rpm => rpm_bundle::bundle_project(&settings)?,
            PackageType::AppImage => appimage::bundle_project(&settings)?,
        };
        if matches!(
            package_type,
            PackageType::Deb | PackageType::Rpm | PackageType::AppImage
        ) {
            signing::sign_linux_artifacts(&settings, &mut package_paths)?;
        }
        paths.append(&mut package_paths);
    }
    Ok(paths)
}

/// Fails early, with an actionable message, when a requested input file is
/// missing, and warns when a configured section cannot be honoured by the
/// formats that are about to be produced.
fn validate_bundle_inputs(settings: &Settings, package_types: &[PackageType]) -> crate::Result<()> {
    // Configuration errors are reported before missing-file errors, so that
    // an impossible request is never masked by a build problem.
    validate_gui_support(settings, package_types)?;
    for executable in settings.executables() {
        if !executable.path().is_file() {
            let build_command = if executable.is_go_target() {
                "go build"
            } else {
                "cargo build"
            };
            anyhow::bail!(
                "Executable `{}` not found at {:?}; build it with `{build_command}`",
                executable.name(),
                executable.path(),
            );
        }
    }
    if settings.services().is_some()
        && !package_types.iter().any(|package_type| {
            matches!(
                package_type,
                PackageType::WindowsMsi | PackageType::WxsMsi | PackageType::Deb
            )
        })
    {
        common::print_warning(
            "Services are only installed by the `msi` and `wxsmsi` formats (Windows services) \
             and by `deb` (systemd units); ignoring the `[package.metadata.bundle.services]` \
             section for this bundle",
        )?;
    }
    if settings
        .executables()
        .iter()
        .any(|executable| executable.desktop_shortcut())
        && !package_types.iter().any(|package_type| {
            matches!(package_type, PackageType::WindowsMsi | PackageType::WxsMsi)
        })
    {
        common::print_warning(
            "Desktop shortcuts are only created by the `msi` and `wxsmsi` formats; ignoring \
             `desktop_shortcut` for this bundle",
        )?;
    }
    Ok(())
}

/// Fails, with an explanation, when a requested format cannot carry an entry
/// point for every GUI application in the bundle.
fn validate_gui_support(settings: &Settings, package_types: &[PackageType]) -> crate::Result<()> {
    let gui_executables = settings.gui_executables();
    if gui_executables.len() < 2 {
        return Ok(());
    }
    let unsupported = package_types
        .iter()
        .filter(|package_type| !package_type.supports_multiple_gui_apps())
        .map(|package_type| package_type.short_name())
        .collect::<Vec<_>>();
    if unsupported.is_empty() {
        return Ok(());
    }
    let supported = PackageType::all()
        .iter()
        .filter_map(|name| PackageType::from_short_name(name))
        .filter(|package_type| package_type.supports_multiple_gui_apps())
        .map(|package_type| format!("`{}`", package_type.short_name()))
        .collect::<Vec<_>>()
        .join(", ");
    let gui_names = gui_executables
        .iter()
        .map(|executable| executable.name())
        .collect::<Vec<_>>()
        .join(", ");
    anyhow::bail!(
        "`{}` format{} cannot package multiple GUI applications.\n\
         \x20   GUI executables: {gui_names}\n\
         \x20   Each of these formats has exactly one entry point: a macOS `.app`, an\n\
         \x20   AppImage and the iOS/Android bundles are single-application containers,\n\
         \x20   and the `exe` format produces a bare executable without shortcuts.\n\
         \x20   Formats that can carry an entry point for every GUI application: {supported}.\n\
         \x20   Fix this by removing `gui = true` from the extra binaries in\n\
         \x20   `[package.metadata.bundle.bin.<name>]`, or by building one bundle per\n\
         \x20   GUI application with `cargo bundle --bin <name>`.",
        unsupported.join("`, `"),
        if unsupported.len() > 1 { "s" } else { "" },
    );
}
