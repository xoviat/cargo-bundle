mod bundle;

use crate::bundle::{BuildArtifact, PackageType, Settings, bundle_project};
use anyhow::Result;
use clap::builder::{PossibleValuesParser, TypedValueParser};
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process;

#[macro_export]
macro_rules! version_0 {
    () => {
        concat!("v", clap::crate_version!())
    };
}

#[macro_export]
macro_rules! version_info {
    () => {
        concat!(clap::crate_name!(), " ", $crate::version_0!())
    };
}

fn about_info() -> String {
    format!(
        "{}\n{}\n{}",
        version_info!(),
        clap::crate_authors!(", "),
        "Bundle Rust and Go executables into OS bundles",
    )
}

#[derive(clap::Parser, Clone)]
#[command(version = version_0!(), author = clap::crate_authors!(", "), bin_name = "cargo bundle", about = about_info())]
pub struct Cli {
    /// Bundle the specified binary. May be repeated: the first entry is the
    /// main executable, the remaining ones are shipped alongside it.
    #[arg(short, long, value_name = "NAME")]
    pub bin: Vec<String>,

    /// Bundle the specified example
    #[arg(short, long, value_name = "NAME", conflicts_with = "bin")]
    pub example: Option<String>,

    /// Which bundle format to produce
    #[arg(short, long, value_name = "FORMAT", value_parser = PossibleValuesParser::new(PackageType::all()).map(|s| PackageType::try_from(s).unwrap()))]
    pub format: Option<PackageType>,

    /// Build a bundle from a target built in release mode
    #[arg(short, long)]
    pub release: bool,

    /// Build a bundle from a target build using the given profile
    #[arg(long, value_name = "NAME", conflicts_with = "release")]
    pub profile: Option<String>,

    /// Bundle this already-built executable instead of running the compiler
    #[arg(long, value_name = "PATH")]
    pub binary_path: Option<PathBuf>,

    /// Build a bundle for the target triple. May be repeated to combine
    /// several architectures into a universal binary (macOS only).
    #[arg(short, long, value_name = "TRIPLE")]
    pub target: Vec<String>,

    /// Set crate features for the bundle. Eg: `--features "f1 f2"`
    #[arg(long, value_name = "FEATURES")]
    pub features: Option<String>,

    /// Build a bundle with all crate features.
    #[arg(long)]
    pub all_features: bool,

    /// Build a bundle without the default crate features.
    #[arg(long)]
    pub no_default_features: bool,

    /// The name of the package to bundle. If not specified, the root package will be used.
    #[arg(short, long, value_name = "SPEC")]
    pub package: Option<String>,
}

/// Compiles the project to make sure its binaries are up-to-date.
///
/// Rust targets use `cargo build`; targets whose sources end in `.go` use
/// `go build`.  When several target triples were requested, builds each one and then
/// combines the resulting binaries into a universal binary with `lipo`.
fn build_project_if_unbuilt(settings: &Settings) -> crate::Result<()> {
    if settings.uses_prebuilt_binary() {
        return Ok(());
    }
    if std::env::var("CARGO_BUNDLE_SKIP_BUILD").is_ok() {
        return Ok(());
    }

    let mut triples: Vec<Option<&str>> = settings.target_triples().map(Some).collect();
    if triples.is_empty() {
        triples.push(None);
    }
    for triple in triples {
        if settings.uses_rust_compiler() {
            build_target(settings, triple)?;
        }
        if settings.uses_go_compiler() {
            build_go_target(settings, triple)?;
        }
    }
    combine_universal_binary(settings)?;
    Ok(())
}

/// Runs a single `cargo build`, optionally for an explicit target triple.
fn build_target(settings: &Settings, triple: Option<&str>) -> crate::Result<()> {
    let mut cargo =
        process::Command::new(env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo")));
    cargo.arg("build");
    if let Some(triple) = triple {
        cargo.arg(format!("--target={triple}"));
    }
    if let Some(features) = settings.features() {
        cargo.arg(format!("--features={features}"));
    }
    match settings.build_artifact() {
        // Build every executable the bundle will ship, so packaging can never
        // fail on a binary cargo did not produce.
        BuildArtifact::Main => {
            for executable in settings
                .executables()
                .iter()
                .filter(|executable| !executable.is_go_target())
            {
                cargo.arg(format!("--bin={}", executable.name()));
            }
        }
        BuildArtifact::Bin(name) => {
            if settings
                .executables()
                .first()
                .is_some_and(|executable| !executable.is_go_target())
            {
                cargo.arg(format!("--bin={name}"));
            }
            add_bin_args_for_shipped_executables(&mut cargo, settings);
        }
        BuildArtifact::Example(name) => {
            if settings
                .executables()
                .first()
                .is_some_and(|executable| !executable.is_go_target())
            {
                cargo.arg(format!("--example={name}"));
            }
            add_bin_args_for_shipped_executables(&mut cargo, settings);
        }
    }
    match settings.build_profile() {
        "dev" => {}
        "release" => {
            cargo.arg("--release");
        }
        custom => {
            cargo.arg("--profile");
            cargo.arg(custom);
        }
    }
    if settings.all_features() {
        cargo.arg("--all-features");
    }
    if settings.no_default_features() {
        cargo.arg("--no-default-features");
    }
    let status = cargo.status()?;
    if !status.success() {
        anyhow::bail!(
            "Result of `cargo build` operation was unsuccessful: {}",
            status
        );
    }
    Ok(())
}

/// Runs `go build` once for every selected Go executable. Each Cargo
/// `[[bin]]` target points at a `.go` file; building its parent package
/// includes the other source files in that package as well. Rust executables
/// in the same bundle are built separately by `build_target`.
fn build_go_target(settings: &Settings, triple: Option<&str>) -> crate::Result<()> {
    if settings.features().is_some() || settings.all_features() || settings.no_default_features() {
        anyhow::bail!(
            "--features, --all-features, and --no-default-features are only supported \
             for Rust targets"
        );
    }

    for executable in settings
        .executables()
        .iter()
        .filter(|executable| executable.is_go_target())
    {
        let source_path = executable.source_path().ok_or_else(|| {
            anyhow::anyhow!(
                "No Cargo target source was found for Go executable `{}`",
                executable.name()
            )
        })?;
        let source_dir = source_path.parent().ok_or_else(|| {
            anyhow::anyhow!("Go source path {source_path:?} has no parent directory")
        })?;
        let output_path = if triple.is_some() && !executable.universal_input_paths().is_empty() {
            let target_index = settings
                .target_triples()
                .position(|candidate| Some(candidate) == triple)
                .expect("target triple came from settings");
            &executable.universal_input_paths()[target_index]
        } else {
            executable.path()
        };
        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut go = go_build_command(executable.is_gui(), source_dir, output_path, triple)?;
        let status = go.status().map_err(|error| {
            anyhow::anyhow!(
                "Failed to run `go build` for `{}`: {error}",
                executable.name()
            )
        })?;
        if !status.success() {
            anyhow::bail!(
                "Result of `go build` operation for `{}` was unsuccessful: {status}",
                executable.name()
            );
        }
    }
    Ok(())
}

/// The `go build` invocation for one executable, cross-compiling for
/// `triple` when one was requested.
fn go_build_command(
    is_gui: bool,
    source_dir: &Path,
    output_path: &Path,
    triple: Option<&str>,
) -> crate::Result<process::Command> {
    let target = triple.map(go_target_environment).transpose()?;
    let goos = target.map(|(goos, _)| goos).unwrap_or_else(host_go_os);
    let mut go = process::Command::new(env::var_os("GO").unwrap_or_else(|| OsString::from("go")));
    go.current_dir(source_dir)
        .arg("build")
        .arg("-o")
        .arg(output_path);
    if let Some(flags) = go_linker_flags(is_gui, goos) {
        go.arg(format!("-ldflags={flags}"));
    }
    // The package argument comes last, after every build flag.
    go.arg(".");
    if let Some((goos, goarch)) = target {
        go.env("GOOS", goos).env("GOARCH", goarch);
    }
    Ok(go)
}

/// The `go build` linker flags an executable needs, or `None` when the
/// defaults are right.
///
/// Go defaults to a console subsystem binary, so a GUI application built
/// for Windows would flash a console window next to its own window.  The
/// Go toolchain spells the subsystem flag `-H windowsgui`; without it the
/// program still runs, but it is a console application.
fn go_linker_flags(is_gui: bool, goos: &str) -> Option<&'static str> {
    (is_gui && goos == "windows").then_some("-H=windowsgui")
}

/// The Go OS name of the build host, for builds without `--target`.
fn host_go_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    }
}

/// Translate the Rust target triple into Go's GOOS/GOARCH pair.
fn go_target_environment(triple: &str) -> crate::Result<(&'static str, &'static str)> {
    let info = target_build_utils::TargetInfo::from_str(triple)?;
    let goos = match info.target_os() {
        "macos" | "darwin" => "darwin",
        "windows" => "windows",
        "linux" => "linux",
        "android" => "android",
        "ios" => "ios",
        "freebsd" => "freebsd",
        "netbsd" => "netbsd",
        "openbsd" => "openbsd",
        "dragonfly" => "dragonfly",
        "solaris" => "solaris",
        "aix" => "aix",
        "plan9" => "plan9",
        "wasi" => "wasip1",
        os => anyhow::bail!("Go does not support target operating system `{os}`"),
    };
    let goarch = match info.target_arch() {
        "x86_64" => "amd64",
        "x86" | "i686" => "386",
        "aarch64" | "arm64" => "arm64",
        "arm" => "arm",
        "powerpc64" => "ppc64",
        "powerpc64le" => "ppc64le",
        "riscv64" => "riscv64",
        "s390x" => "s390x",
        "loongarch64" => "loong64",
        "wasm32" => "wasm",
        arch => anyhow::bail!("Go does not support target architecture `{arch}`"),
    };
    Ok((goos, goarch))
}

/// Adds `--bin` arguments for the shipped executables that cargo would not
/// build anyway.  An unrestricted `cargo build` already compiles every
/// `[[bin]]` target, so no arguments are needed for the main executable
/// selection in that case.
fn add_bin_args_for_shipped_executables(cargo: &mut process::Command, settings: &Settings) {
    for executable in settings
        .executables()
        .iter()
        .skip(1)
        .filter(|executable| !executable.is_go_target())
    {
        cargo.arg(format!("--bin={}", executable.name()));
    }
}

/// Merges the per-target binaries into one universal binary with `lipo`,
/// for the main executable and for every additional binary.
fn combine_universal_binary(settings: &Settings) -> crate::Result<()> {
    combine_artifact(
        settings.universal_input_binary_paths(),
        settings.binary_path(),
    )?;
    for executable in settings.executables().iter().skip(1) {
        combine_artifact(executable.universal_input_paths(), executable.path())?;
    }
    Ok(())
}

/// Merges `input_binary_paths` into `output_binary_path` with `lipo`.
/// Does nothing when no input paths were requested.
fn combine_artifact(
    input_binary_paths: &[PathBuf],
    output_binary_path: &Path,
) -> crate::Result<()> {
    if input_binary_paths.is_empty() {
        return Ok(());
    }
    if let Some(parent) = output_binary_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let status = process::Command::new("lipo")
        .arg("-create")
        .arg("-output")
        .arg(output_binary_path)
        .args(input_binary_paths)
        .status()
        .map_err(|error| {
            anyhow::anyhow!("Failed to run `lipo` (universal binaries require macOS): {error}")
        })?;
    if !status.success() {
        anyhow::bail!("Result of `lipo` operation was unsuccessful: {}", status);
    }
    Ok(())
}

fn run() -> crate::Result<()> {
    let mut args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && args[1] == "bundle" {
        args.remove(1);
    }
    let cli = <Cli as clap::Parser>::parse_from(args); // <Cli as clap::Parser>::parse();

    {
        let output_paths = env::current_dir()
            .map_err(From::from)
            .and_then(|d| Settings::new(d, &cli))
            .and_then(|s| {
                build_project_if_unbuilt(&s)?;
                Ok(s)
            })
            .and_then(bundle_project)?;
        bundle::print_finished(&output_paths)?;
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        bundle::print_error(&error).unwrap();
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{go_build_command, go_linker_flags, go_target_environment};
    use std::path::Path;

    #[test]
    fn rust_targets_map_to_go_os_and_architecture() {
        assert_eq!(
            go_target_environment("x86_64-pc-windows-msvc").unwrap(),
            ("windows", "amd64")
        );
        assert_eq!(
            go_target_environment("aarch64-apple-darwin").unwrap(),
            ("darwin", "arm64")
        );
        assert_eq!(
            go_target_environment("i686-unknown-linux-gnu").unwrap(),
            ("linux", "386")
        );
    }

    #[test]
    fn only_gui_executables_targeting_windows_are_linked_as_gui() {
        assert_eq!(go_linker_flags(true, "windows"), Some("-H=windowsgui"));
        // A console application, or a GUI application elsewhere, keeps the
        // Go toolchain's defaults.
        assert_eq!(go_linker_flags(false, "windows"), None);
        assert_eq!(go_linker_flags(true, "linux"), None);
        assert_eq!(go_linker_flags(true, "darwin"), None);
    }

    #[test]
    fn the_go_build_command_passes_the_windowsgui_linker_flag() {
        let args = |is_gui: bool, triple: Option<&str>| {
            go_build_command(is_gui, Path::new("."), Path::new("out"), triple)
                .unwrap()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        let gui = args(true, Some("x86_64-pc-windows-msvc"));
        assert!(
            gui.iter().any(|arg| arg == "-ldflags=-H=windowsgui"),
            "missing -H=windowsgui: {gui:?}"
        );
        // The flag comes before the package argument, like any build flag.
        assert_eq!(gui.last().map(String::as_str), Some("."));

        for (is_gui, triple) in [
            (false, Some("x86_64-pc-windows-msvc")),
            (true, Some("x86_64-unknown-linux-gnu")),
            // A host build on a non-Windows host has nothing to link for.
            (true, None),
        ] {
            if triple == Some("x86_64-unknown-linux-gnu")
                || (triple.is_none() && std::env::consts::OS != "windows")
            {
                let args = args(is_gui, triple);
                assert!(
                    !args.iter().any(|arg| arg.starts_with("-ldflags")),
                    "unexpected linker flags: {args:?}"
                );
            }
        }
        // On a Windows host the no-triple build targets Windows too.
        if std::env::consts::OS == "windows" {
            let args = args(true, None);
            assert!(args.iter().any(|arg| arg == "-ldflags=-H=windowsgui"));
        }
    }
}
