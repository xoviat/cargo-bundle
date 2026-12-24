//! Launch entry-point resolution for formats that carry exactly one.
//!
//! Some artifact formats need a **launch entry point**: a `.app` needs a
//! `CFBundleExecutable`, an AppImage needs an `AppRun`, and the iOS, Android
//! and bare-Windows formats ship a single executable.  That is a narrow,
//! format-specific requirement: resolving it never changes which launchers
//! or services another format would generate, and it never makes the
//! resolved executable "main" for anything else.

use super::settings::{Executable, PackageType, Settings};

/// The executable a format that needs a single entry point launches or ships.
#[derive(Debug)]
pub struct EntryPoint<'a> {
    executable: &'a Executable,
    /// Whether the launch target is a headless program.  A `.app` whose
    /// launch target has no GUI marks itself `LSBackgroundOnly`.
    background_only: bool,
}

impl<'a> EntryPoint<'a> {
    pub fn executable(&self) -> &'a Executable {
        self.executable
    }

    /// The file name of the launch target, including `.exe` for Windows
    /// package types.
    pub fn file_name(&self) -> &str {
        self.executable.file_name()
    }

    /// Whether the launch target is a headless program: the selection had no
    /// GUI executable and inference fell back to a non-GUI one.
    pub fn is_background_only(&self) -> bool {
        self.background_only
    }
}

/// Resolves the entry point `format` needs, or returns `None` for formats
/// that ship a set of peer executables without a launch target (`deb`,
/// `rpm`, `msi` and `wxsmsi`).
///
/// Fails with an actionable message - naming the format, the selected GUI
/// executables and the required fix - when the selection cannot be
/// represented by the format.
pub fn resolve<'a>(
    settings: &'a Settings,
    format: PackageType,
) -> crate::Result<Option<EntryPoint<'a>>> {
    let executables = settings.executables();
    let gui_executables = settings.gui_executables();

    if format.is_single_application_container() {
        let (table, configured) = match format {
            PackageType::AppImage => ("appimage", settings.appimage_entrypoint()),
            _ => ("macos", settings.macos_entrypoint()),
        };
        return single_application_container(settings, format, table, &gui_executables, configured)
            .map(Some);
    }

    if format.requires_single_executable() {
        if executables.len() != 1 {
            anyhow::bail!(
                "`{}` packages exactly one executable, but {} are selected for this bundle: \
                 {}\n   Fix this by selecting a single executable (for example `--bin <name>`), \
                 or by building a format that ships a set of executables (`deb`, `rpm`, `msi`, \
                 `wxsmsi`).",
                format,
                executables.len(),
                settings.executable_names().join(", "),
            );
        }
        let executable = &executables[0];
        if format.requires_gui_executable() && !executable.is_gui() {
            anyhow::bail!(
                "`{}` requires the selected executable `{}` to be a graphical application; \
                 set `gui = true` in `[package.metadata.bundle.executables.{}]`.",
                format,
                executable.name(),
                executable.name(),
            );
        }
        return Ok(Some(EntryPoint {
            executable,
            background_only: false,
        }));
    }

    Ok(None)
}

/// The shared inference rules of the single-application containers (the
/// macOS `.app`/DMG and the AppImage):
///
/// * at most one GUI executable may be selected;
/// * one GUI executable is the launch target, and a configured entry point
///   must name that same executable;
/// * with no GUI executable, a lone selected executable is inferred, and
///   several require an entry point naming one of them;
/// * an entry point that is unknown, not selected, or that conflicts with
///   the sole GUI executable is rejected.
fn single_application_container<'a>(
    settings: &'a Settings,
    format: PackageType,
    table: &str,
    gui_executables: &[&'a Executable],
    configured: Option<&str>,
) -> crate::Result<EntryPoint<'a>> {
    let executables = settings.executables();

    if gui_executables.len() > 1 {
        let gui_names = gui_executables
            .iter()
            .map(|executable| executable.name())
            .collect::<Vec<_>>()
            .join(", ");
        anyhow::bail!(
            "`{format}` builds a single application container and cannot package more than one \
             GUI application.\n\
             \x20   GUI executables: {gui_names}\n\
             \x20   Fix this by removing `gui = true` from the extra executables in \
             `[package.metadata.bundle.executables.<name>]`, by building one bundle per GUI \
             application with `cargo bundle --bin <name>`, or by using a format that carries an \
             entry point per GUI executable (`deb`, `rpm`, `msi`, `wxsmsi`).",
        );
    }

    let background_only = gui_executables.is_empty();
    let executable = match (gui_executables.first().copied(), configured) {
        (Some(gui), None) => gui,
        (Some(gui), Some(entrypoint)) if entrypoint == gui.name() => gui,
        (Some(gui), Some(entrypoint)) => {
            anyhow::bail!(
                "`[package.metadata.bundle.{table}] entrypoint = \"{entrypoint}\"` conflicts with \
                 the sole GUI executable `{}`; a `{format}` launches its GUI executable, so the \
                 entry point must name it or be omitted.",
                gui.name(),
            );
        }
        (None, Some(entrypoint)) => executables
            .iter()
            .find(|executable| executable.name() == entrypoint)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "`[package.metadata.bundle.{table}] entrypoint = \"{entrypoint}\"` does not \
                     name an executable selected for this bundle; selected executables: {}",
                    settings.executable_names().join(", "),
                )
            })?,
        (None, None) if executables.len() == 1 => &executables[0],
        (None, None) => {
            let names = settings.executable_names().join(", ");
            anyhow::bail!(
                "`{format}` needs a launch target: this bundle has no GUI executable and {} \
                 executables are selected ({names}).\n   Set \
                 `[package.metadata.bundle.{table}] entrypoint = \"<name>\"` to name one of them.",
                executables.len(),
            );
        }
    };

    Ok(EntryPoint {
        executable,
        background_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cli;
    use clap::Parser;

    /// A throwaway package with one target per name in `bins` and `bundle`
    /// as its `[package.metadata.bundle]` table.
    fn settings_for(bins: &[&str], bundle: &str, args: &[&str]) -> Settings {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = String::from(
            "[package]\nname = \"peer\"\nversion = \"1.2.3\"\nedition = \"2021\"\n\n[workspace]\n",
        );
        if bins.is_empty() {
            std::fs::create_dir_all(dir.path().join("src")).unwrap();
            std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        }
        for name in bins {
            let relative = format!("src/bin/{name}.rs");
            std::fs::create_dir_all(dir.path().join("src/bin")).unwrap();
            std::fs::write(dir.path().join(&relative), "fn main() {}\n").unwrap();
            manifest += &format!("\n[[bin]]\nname = \"{name}\"\npath = \"{relative}\"\n");
        }
        manifest += bundle;
        std::fs::write(dir.path().join("Cargo.toml"), manifest).unwrap();

        let mut cli_args = vec!["cargo-bundle", "--format", "deb"];
        cli_args.extend_from_slice(args);
        let cli = Cli::try_parse_from(&cli_args).unwrap();
        Settings::new(dir.path().to_path_buf(), &cli).unwrap()
    }

    fn bundle(tables: &str) -> String {
        format!("\n[package.metadata.bundle]\nidentifier = \"com.example.peer\"\n{tables}")
    }

    /// The launch target of `format`, as `(name, background_only)`.
    fn launch(settings: &Settings, format: PackageType) -> crate::Result<(String, bool)> {
        match resolve(settings, format)? {
            Some(entry) => Ok((
                entry.executable().name().to_string(),
                entry.is_background_only(),
            )),
            None => anyhow::bail!("`{format}` does not need an entry point"),
        }
    }

    #[test]
    fn the_sole_gui_executable_is_the_launch_target() {
        let settings = settings_for(
            &["app", "helper"],
            &bundle(
                "[package.metadata.bundle.executables.app]\ngui = true\n\
                 [package.metadata.bundle.executables.helper]\n",
            ),
            &[],
        );
        for format in [
            PackageType::OsxBundle,
            PackageType::OsxDmg,
            PackageType::AppImage,
        ] {
            let (name, background_only) = launch(&settings, format).unwrap();
            assert_eq!(name, "app", "{format}");
            assert!(!background_only, "{format}");
        }
        // The headless formats ship every selected executable without a
        // launch target of their own.
        assert!(resolve(&settings, PackageType::Deb).unwrap().is_none());
        assert!(
            resolve(&settings, PackageType::WindowsMsi)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_headless_selection_is_inferred_and_marked_background_only() {
        let settings = settings_for(
            &["cli"],
            &bundle("[package.metadata.bundle.executables.cli]\n"),
            &[],
        );
        for format in [PackageType::OsxBundle, PackageType::AppImage] {
            let (name, background_only) = launch(&settings, format).unwrap();
            assert_eq!(name, "cli", "{format}");
            assert!(background_only, "{format}");
        }
    }

    #[test]
    fn several_headless_executables_need_an_entry_point() {
        let settings = settings_for(
            &["alpha", "beta"],
            &bundle(
                "[package.metadata.bundle.executables.alpha]\n\
                 [package.metadata.bundle.executables.beta]\n",
            ),
            &[],
        );
        for format in [
            PackageType::OsxBundle,
            PackageType::OsxDmg,
            PackageType::AppImage,
        ] {
            let error = resolve(&settings, format).unwrap_err().to_string();
            assert!(error.contains("entrypoint"), "{format}: {error}");
            assert!(error.contains("alpha, beta"), "{format}: {error}");
        }

        // Naming one of them resolves the entry point, still background-only.
        for (format, table) in [
            (PackageType::OsxBundle, "macos"),
            (PackageType::OsxDmg, "macos"),
            (PackageType::AppImage, "appimage"),
        ] {
            let settings = settings_for(
                &["alpha", "beta"],
                &bundle(&format!(
                    "[package.metadata.bundle.executables.alpha]\n\
                     [package.metadata.bundle.executables.beta]\n\
                     [package.metadata.bundle.{table}]\nentrypoint = \"beta\"\n",
                )),
                &[],
            );
            let (name, background_only) = launch(&settings, format).unwrap();
            assert_eq!(name, "beta", "{format}");
            assert!(background_only, "{format}");
        }
    }

    #[test]
    fn entry_points_are_validated() {
        // Unknown entry point.
        let settings = settings_for(
            &["alpha", "beta"],
            &bundle(
                "[package.metadata.bundle.executables.alpha]\n\
                 [package.metadata.bundle.executables.beta]\n\
                 [package.metadata.bundle.macos]\nentrypoint = \"ghost\"\n",
            ),
            &[],
        );
        let error = resolve(&settings, PackageType::OsxBundle)
            .unwrap_err()
            .to_string();
        assert!(error.contains("ghost"), "{error}");
        assert!(error.contains("alpha, beta"), "{error}");

        // An entry point that conflicts with the sole GUI executable.
        let settings = settings_for(
            &["app", "helper"],
            &bundle(
                "[package.metadata.bundle.executables.app]\ngui = true\n\
                 [package.metadata.bundle.executables.helper]\n\
                 [package.metadata.bundle.appimage]\nentrypoint = \"helper\"\n",
            ),
            &[],
        );
        let error = resolve(&settings, PackageType::AppImage)
            .unwrap_err()
            .to_string();
        assert!(error.contains("helper"), "{error}");
        assert!(error.contains("conflicts"), "{error}");

        // An entry point outside the selection (here: deselected by
        // `--bin`) is rejected as well.
        let settings = settings_for(
            &["alpha", "beta"],
            &bundle(
                "[package.metadata.bundle.executables.alpha]\n\
                 [package.metadata.bundle.executables.beta]\n\
                 [package.metadata.bundle.macos]\nentrypoint = \"beta\"\n",
            ),
            &["--bin", "alpha"],
        );
        let error = resolve(&settings, PackageType::OsxBundle)
            .unwrap_err()
            .to_string();
        assert!(error.contains("beta"), "{error}");
        assert!(error.contains("selected executables: alpha"), "{error}");

        // Naming the GUI executable itself is allowed.
        let settings = settings_for(
            &["app"],
            &bundle(
                "[package.metadata.bundle.executables.app]\ngui = true\n\
                 [package.metadata.bundle.macos]\nentrypoint = \"app\"\n",
            ),
            &[],
        );
        let (name, background_only) = launch(&settings, PackageType::OsxBundle).unwrap();
        assert_eq!(name, "app");
        assert!(!background_only);
    }

    #[test]
    fn containers_reject_several_gui_executables_that_msi_and_deb_accept() {
        let settings = settings_for(
            &["one", "two"],
            &bundle(
                "[package.metadata.bundle.executables.one]\ngui = true\n\
                 [package.metadata.bundle.executables.two]\ngui = true\n",
            ),
            &[],
        );
        for format in [
            PackageType::OsxBundle,
            PackageType::OsxDmg,
            PackageType::AppImage,
        ] {
            let error = resolve(&settings, format).unwrap_err().to_string();
            assert!(error.contains("one, two"), "{format}: {error}");
            assert!(
                error.contains("single application container"),
                "{format}: {error}"
            );
        }
        // The formats that carry one entry point per GUI application are
        // happy with the very same selection.
        for format in [
            PackageType::Deb,
            PackageType::Rpm,
            PackageType::WindowsMsi,
            PackageType::WxsMsi,
        ] {
            assert!(
                resolve(&settings, format).unwrap().is_none(),
                "{format} must not need an entry point"
            );
        }
    }

    #[test]
    fn single_executable_formats_need_exactly_one_gui_executable() {
        // Several executables are rejected.
        let settings = settings_for(
            &["one", "two"],
            &bundle(
                "[package.metadata.bundle.executables.one]\ngui = true\n\
                 [package.metadata.bundle.executables.two]\ngui = true\n",
            ),
            &[],
        );
        for format in [
            PackageType::IosBundle,
            PackageType::IosIpa,
            PackageType::AndroidApk,
            PackageType::WindowsBundle,
        ] {
            let error = resolve(&settings, format).unwrap_err().to_string();
            assert!(
                error.contains("exactly one executable"),
                "{format}: {error}"
            );
        }

        // A single non-GUI executable is rejected by the app formats; the
        // bare `exe` format accepts it.
        let settings = settings_for(
            &["cli"],
            &bundle("[package.metadata.bundle.executables.cli]\n"),
            &[],
        );
        for format in [
            PackageType::IosBundle,
            PackageType::IosIpa,
            PackageType::AndroidApk,
        ] {
            let error = resolve(&settings, format).unwrap_err().to_string();
            assert!(error.contains("gui = true"), "{format}: {error}");
        }
        let entry = resolve(&settings, PackageType::WindowsBundle)
            .unwrap()
            .expect("the bare exe format accepts a non-GUI executable");
        assert_eq!(entry.executable().name(), "cli");

        // One GUI executable satisfies every single-executable format.
        let settings = settings_for(
            &["app"],
            &bundle("[package.metadata.bundle.executables.app]\ngui = true\n"),
            &[],
        );
        for format in [
            PackageType::IosBundle,
            PackageType::IosIpa,
            PackageType::AndroidApk,
            PackageType::WindowsBundle,
        ] {
            let entry = resolve(&settings, format)
                .unwrap()
                .expect("a single GUI executable is packageable");
            assert_eq!(entry.executable().name(), "app", "{format}");
        }
    }
}
