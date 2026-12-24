mod apk_bundle;
mod category;
mod common;
mod dmg_bundle;
#[cfg(unix)]
mod dmg_finder;
mod entry_point;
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
pub use self::settings::{ExecutableKind, PackageType, Settings};
use crate::bundle::linux::{appimage, deb_bundle, rpm_bundle};
use anyhow::Context;
use std::path::PathBuf;

pub fn bundle_project(settings: Settings) -> crate::Result<Vec<PathBuf>> {
    let package_types = settings.package_types()?;
    validate_format_selection(&settings, &package_types)?;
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

/// Fails, before anything is built or copied, when the selected executables
/// cannot be represented by one of the requested formats or when a service
/// does not name a selected host executable.
///
/// This runs both while the settings are read (so a doomed bundle never
/// reaches a compiler) and again before packaging.
pub fn validate_format_selection(
    settings: &Settings,
    package_types: &[PackageType],
) -> crate::Result<()> {
    for package_type in package_types {
        entry_point::resolve(settings, *package_type)?;
    }
    for (key, service) in settings.services().into_iter().flatten() {
        settings.service_executable(service).with_context(|| {
            format!(
                "The service `[package.metadata.bundle.services.{key}]` does not name a \
                     host executable selected for this bundle"
            )
        })?;
    }
    Ok(())
}

/// Fails early, with an actionable message, when a requested input file is
/// missing, and warns when a configured section cannot be honoured by the
/// formats that are about to be produced.
fn validate_bundle_inputs(settings: &Settings, package_types: &[PackageType]) -> crate::Result<()> {
    // Configuration errors are reported before missing-file errors, so that
    // an impossible request is never masked by a build problem.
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
