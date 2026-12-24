use super::category::AppCategory;
use super::common::print_warning;
use super::licenses;
use super::localization::{LinuxDesktopLocale, LinuxDesktopLocalizations, OsxLocalizations};
use cargo_metadata::{Metadata, MetadataCommand, Package, TargetKind};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use target_build_utils::TargetInfo;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageType {
    AndroidApk,
    OsxBundle,
    OsxDmg,
    IosBundle,
    IosIpa,
    WindowsMsi,
    WxsMsi,
    WindowsBundle,
    Deb,
    Rpm,
    AppImage,
}

impl std::str::FromStr for PackageType {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        PackageType::try_from(s)
    }
}

impl std::fmt::Display for PackageType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.short_name())
    }
}

impl TryFrom<&str> for PackageType {
    type Error = anyhow::Error;
    fn try_from(s: &str) -> Result<Self, Self::Error> {
        PackageType::from_short_name(s).ok_or_else(|| {
            let all = PackageType::all()
                .iter()
                .map(|&s| s.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            anyhow::anyhow!("Unsupported package type: '{s}'. Supported types are: {all}")
        })
    }
}

impl TryFrom<String> for PackageType {
    type Error = anyhow::Error;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        PackageType::try_from(s.as_str())
    }
}

impl PackageType {
    pub fn from_short_name(name: &str) -> Option<PackageType> {
        // Other types we may eventually want to support: apk
        match name {
            "apk" => Some(PackageType::AndroidApk),
            "deb" => Some(PackageType::Deb),
            "ios" => Some(PackageType::IosBundle),
            "ipa" => Some(PackageType::IosIpa),
            "msi" => Some(PackageType::WindowsMsi),
            "wxsmsi" => Some(PackageType::WxsMsi),
            "osx" => Some(PackageType::OsxBundle),
            "dmg" => Some(PackageType::OsxDmg),
            "rpm" => Some(PackageType::Rpm),
            "appimage" => Some(PackageType::AppImage),
            "exe" => Some(PackageType::WindowsBundle),
            _ => None,
        }
    }

    pub const fn short_name(&self) -> &'static str {
        match *self {
            PackageType::AndroidApk => "apk",
            PackageType::Deb => "deb",
            PackageType::IosBundle => "ios",
            PackageType::IosIpa => "ipa",
            PackageType::WindowsMsi => "msi",
            PackageType::WxsMsi => "wxsmsi",
            PackageType::OsxBundle => "osx",
            PackageType::OsxDmg => "dmg",
            PackageType::Rpm => "rpm",
            PackageType::AppImage => "appimage",
            PackageType::WindowsBundle => "exe",
        }
    }

    pub const fn all() -> &'static [&'static str] {
        &[
            "apk", "deb", "ios", "ipa", "msi", "wxsmsi", "osx", "dmg", "rpm", "appimage", "exe",
        ]
    }

    /// Whether this format can carry an entry point for each of several GUI
    /// applications (`.desktop` files, Start Menu and Desktop shortcuts).
    ///
    /// Formats that build a single application container (`.app`, AppImage,
    /// iOS and Android bundles) or a bare executable have exactly one entry
    /// point and return `false`.
    pub const fn supports_multiple_gui_apps(&self) -> bool {
        matches!(
            self,
            PackageType::Deb | PackageType::WindowsMsi | PackageType::WxsMsi
        )
    }
}

#[derive(Clone, Debug)]
pub enum BuildArtifact {
    Main,
    Bin(String),
    Example(String),
}

/// A single FreeDesktop desktop action.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct DesktopAction {
    /// Localizable display name for the action (required by the spec).
    #[serde(rename = "Name")]
    pub name: String,

    /// Command to execute; falls back to the app binary when absent.
    #[serde(rename = "Exec", default)]
    pub exec: Option<String>,

    /// Icon for this action.
    #[serde(rename = "Icon", default)]
    pub icon: Option<String>,

    /// Per-locale names.
    #[serde(rename = "NameLocalized", default)]
    pub name_localized: Option<HashMap<String, String>>, // local code to translation
}

/// Windows Authenticode signing configuration. This is available only with
/// cargo-bundle's `windows-signing` feature because its implementation links
/// GPL-3.0-or-later code.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[cfg_attr(not(feature = "windows-signing"), allow(dead_code))]
pub struct WindowsSigningSettings {
    /// Path to a PKCS#12 (`.p12`/`.pfx`) signing certificate.
    pub certificate_path: PathBuf,
    /// Name of the environment variable containing the certificate password.
    #[serde(default)]
    pub certificate_password_env: Option<String>,
    /// Optional RFC 3161 timestamp service URL.
    #[serde(default)]
    pub timestamp_url: Option<String>,
}

/// Keyless Sigstore configuration for Linux release artifacts.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct LinuxSigningSettings {
    /// Environment variable containing an OIDC token minted for the
    /// `sigstore` audience.
    pub identity_token_env: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct LinuxSettings {
    mime_types: Option<Vec<String>>,
    exec_args: Option<String>,
    use_terminal: Option<bool>,
    localizations: Option<HashMap<String, LinuxDesktopLocale>>,
    startup_wm_class: Option<String>,
    desktop_actions: Option<HashMap<String, DesktopAction>>,
}

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct OsxSettings {
    frameworks: Option<Vec<String>>,
    plugins: Option<Vec<String>>,
    minimum_system_version: Option<String>,
    url_schemes: Option<Vec<String>>,
    info_plist_exts: Option<Vec<String>>,
    localizations: Option<HashMap<String, HashMap<String, String>>>,
    dmg_background: Option<PathBuf>,
}

/// Windows Installer packaging configuration, read by both the `msi` and
/// `wxsmsi` formats.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct MsiSettings {
    /// Whether installation requires elevation (a UAC prompt).
    ///
    /// Defaults to `true`: the package is written as a per-machine install
    /// (`ALLUSERS=1`), which Windows Installer runs elevated.  Set this to
    /// `false` for a per-user install that runs without prompting - only
    /// sensible for bundles that need neither machine-wide paths nor
    /// services, since services cannot be installed per user.
    #[serde(default = "default_true")]
    elevate: bool,

    /// The package's `UpgradeCode` GUID: the identity of the product line
    /// that survives every version, which Windows Installer matches on when
    /// `FindRelatedProducts` looks for an installed version to upgrade.
    ///
    /// Any UUID spelling is accepted (`with or without braces, hyphens or
    /// urn:uuid:`).  When unset, the GUID is derived from the bundle name
    /// and authors, which keeps it stable across releases as long as those
    /// stay the same; set it explicitly to pin the UpgradeCode of a product
    /// line that was fixed elsewhere.  Once set it must never change, or
    /// new versions install side by side instead of upgrading.
    #[serde(default, deserialize_with = "deserialize_upgrade_code")]
    upgrade_code: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Reads `upgrade_code` and rejects anything that is not a UUID, so a typo
/// fails while the manifest is read rather than halfway through writing the
/// installer.  The string is kept as written; the backends parse it.
fn deserialize_upgrade_code<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;

    let raw = Option::<String>::deserialize(deserializer)?;
    match raw {
        Some(raw) if uuid::Uuid::parse_str(&raw).is_err() => Err(serde::de::Error::custom(
            format_args!("`upgrade_code` must be a UUID, got {raw:?}"),
        )),
        other => Ok(other),
    }
}

impl Default for MsiSettings {
    fn default() -> Self {
        Self {
            elevate: true,
            upgrade_code: None,
        }
    }
}

/// Android-only packaging configuration.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AndroidSettings {
    /// `android:versionCode`; defaults to 1.
    pub version_code: Option<u32>,
    pub min_sdk: Option<u32>,
    pub target_sdk: Option<u32>,
    /// Extra permissions, such as `android.permission.INTERNET`.
    #[serde(default)]
    pub permissions: Vec<String>,
    /// PEM file with the private key and certificate used to sign the APK.
    /// The APK is left unsigned, and cannot be installed, without it.
    pub signing_key: Option<PathBuf>,
}

/// When the Windows service control manager should start a service.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceStartType {
    /// Started during system startup (`SERVICE_AUTO_START`).
    Auto,
    /// Started when the service control manager requests it
    /// (`SERVICE_DEMAND_START`).
    Demand,
    /// Can never be started (`SERVICE_DISABLED`).
    Disabled,
}

/// The process model of a Windows service.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceKind {
    /// Runs in its own process (`SERVICE_WIN32_OWN_PROCESS`).
    OwnProcess,
    /// Shares a process with other services (`SERVICE_WIN32_SHARE_PROCESS`).
    ShareProcess,
}

/// What Windows does when a service fails to start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceErrorControl {
    /// Log the error and continue (`SERVICE_ERROR_IGNORE`).
    Ignore,
    /// Log the error, show a message box, and continue
    /// (`SERVICE_ERROR_NORMAL`).
    Normal,
    /// Log the error and restart with the last known good configuration
    /// (`SERVICE_ERROR_CRITICAL`).
    Critical,
}

/// How systemd restarts a service.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum ServiceRestart {
    #[serde(rename = "no")]
    No,
    #[serde(rename = "on-success")]
    OnSuccess,
    #[serde(rename = "on-failure")]
    OnFailure,
    #[serde(rename = "on-abnormal")]
    OnAbnormal,
    #[serde(rename = "on-abort")]
    OnAbort,
    #[serde(rename = "on-watchdog")]
    OnWatchdog,
    #[serde(rename = "always")]
    Always,
}

impl ServiceRestart {
    /// The `Restart=` value of a systemd unit.
    pub const fn as_str(self) -> &'static str {
        match self {
            ServiceRestart::No => "no",
            ServiceRestart::OnSuccess => "on-success",
            ServiceRestart::OnFailure => "on-failure",
            ServiceRestart::OnAbnormal => "on-abnormal",
            ServiceRestart::OnAbort => "on-abort",
            ServiceRestart::OnWatchdog => "on-watchdog",
            ServiceRestart::Always => "always",
        }
    }
}

/// A service installed by a bundle.
///
/// Services are declared in a
/// `[package.metadata.bundle.services.<key>]` table, where `<key>` is a local
/// identifier used to generate installer row, element and unit file names.
/// The `msi` and `wxsmsi` formats install them as Windows services, the `deb`
/// format as a systemd unit; the remaining fields are platform-specific and
/// documented below.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceSettings {
    /// Service name in the service control manager.  Defaults to the table
    /// key.  Must not contain `/` or `\`.
    pub name: Option<String>,
    /// Name shown in service management UIs.  Defaults to `name`.
    pub display_name: Option<String>,
    /// Description of the service.
    pub description: Option<String>,
    /// The bundled binary that hosts the service; must name the main
    /// executable or one of `bins`.  Defaults to the main executable.
    pub binary: Option<String>,
    /// When the service starts.  Defaults to `auto`.
    pub start: Option<ServiceStartType>,
    /// The service process model.  Defaults to `ownProcess`.
    #[serde(rename = "type")]
    pub kind: Option<ServiceKind>,
    /// Action taken when the service fails at startup.  Defaults to `normal`.
    pub error_control: Option<ServiceErrorControl>,
    /// Account the service runs as, e.g. `LocalSystem` or `.\USER`.
    pub account: Option<String>,
    /// Password for `account`.
    pub password: Option<String>,
    /// Command-line arguments passed to the service executable.
    pub arguments: Option<String>,
    /// Services, or load-order groups when prefixed with `+`, that must be
    /// started before this service.
    pub dependencies: Option<Vec<String>>,
    /// Load-order group the service is a member of.
    pub load_order_group: Option<String>,
    /// Whether the service may interact with the desktop.  Defaults to
    /// `false`.
    pub interactive: Option<bool>,
    /// Fail the installation when the service cannot be installed.
    /// Defaults to `true`.
    pub vital: Option<bool>,
    /// Wait for the service to reach the requested state.  Defaults to
    /// `true`.
    pub wait: Option<bool>,
    /// Start the service during installation.  Defaults to `true`.
    pub start_on_install: Option<bool>,
    /// Stop a running service during installation.  Defaults to `true`.
    pub stop_on_install: Option<bool>,
    /// Start the service during uninstallation.  Defaults to `false`.
    pub start_on_uninstall: Option<bool>,
    /// Stop the service during uninstallation.  Defaults to `true`.
    pub stop_on_uninstall: Option<bool>,
    /// Delete the service during installation (useful when an upgrade must
    /// recreate it).  Defaults to `false`.
    pub remove_on_install: Option<bool>,
    /// Delete the service during uninstallation.  Defaults to `true`.
    pub remove_on_uninstall: Option<bool>,
    // Linux (systemd) settings:
    /// How systemd restarts the service.  Defaults to `no`, which is
    /// systemd's own default.
    pub restart: Option<ServiceRestart>,
    /// Whether the unit is enabled at install time.  Defaults to `true` when
    /// `start` is `auto`.
    pub enable: Option<bool>,
    /// Systemd targets listed in `[Install] WantedBy=`.  Defaults to
    /// `["multi-user.target"]`.
    pub wanted_by: Option<Vec<String>>,
    /// Units that must be started before this one (`After=`).
    pub after: Option<Vec<String>>,
    /// Units this one requires (`Requires=`).
    pub requires: Option<Vec<String>>,
    /// Units this one wants (`Wants=`).
    pub wants: Option<Vec<String>>,
}

impl ServiceSettings {
    /// The service control manager name, falling back to the table key.
    pub fn service_name<'a>(&'a self, key: &'a str) -> &'a str {
        self.name.as_deref().unwrap_or(key)
    }

    /// The localizable display name, falling back to the service name.
    pub fn service_display_name<'a>(&'a self, key: &'a str) -> &'a str {
        self.display_name
            .as_deref()
            .unwrap_or_else(|| self.service_name(key))
    }

    /// The configured start type, with its default.
    pub fn start_type(&self) -> ServiceStartType {
        self.start.unwrap_or(ServiceStartType::Auto)
    }

    /// The configured process model, with its default.
    pub fn kind(&self) -> ServiceKind {
        self.kind.unwrap_or(ServiceKind::OwnProcess)
    }

    /// The configured error control, with its default.
    pub fn error_control(&self) -> ServiceErrorControl {
        self.error_control.unwrap_or(ServiceErrorControl::Normal)
    }

    /// Whether the service may interact with the desktop.
    pub fn interactive(&self) -> bool {
        self.interactive.unwrap_or(false)
    }

    /// Whether a service install failure fails the whole installation.
    pub fn vital(&self) -> bool {
        self.vital.unwrap_or(true)
    }

    /// Whether installer actions wait for the service to settle.
    pub fn wait(&self) -> bool {
        self.wait.unwrap_or(true)
    }

    /// Whether the service is started during installation.
    pub fn start_on_install(&self) -> bool {
        self.start_on_install.unwrap_or(true)
    }

    /// Whether a running service is stopped during installation.
    pub fn stop_on_install(&self) -> bool {
        self.stop_on_install.unwrap_or(true)
    }

    /// Whether the service is started during uninstallation.
    pub fn start_on_uninstall(&self) -> bool {
        self.start_on_uninstall.unwrap_or(false)
    }

    /// Whether the service is stopped during uninstallation.
    pub fn stop_on_uninstall(&self) -> bool {
        self.stop_on_uninstall.unwrap_or(true)
    }

    /// Whether the service is deleted during installation.
    pub fn remove_on_install(&self) -> bool {
        self.remove_on_install.unwrap_or(false)
    }

    /// Whether the service is deleted during uninstallation.
    pub fn remove_on_uninstall(&self) -> bool {
        self.remove_on_uninstall.unwrap_or(true)
    }

    /// The `ServiceType` bit flags of the MSI `ServiceInstall` table.
    pub fn service_type_flags(&self) -> i32 {
        let process_type = match self.kind() {
            ServiceKind::OwnProcess => 0x10,
            ServiceKind::ShareProcess => 0x20,
        };
        process_type + if self.interactive() { 0x100 } else { 0 }
    }

    /// The `StartType` value of the MSI `ServiceInstall` table.
    pub fn start_type_value(&self) -> i32 {
        match self.start_type() {
            ServiceStartType::Auto => 2,
            ServiceStartType::Demand => 3,
            ServiceStartType::Disabled => 4,
        }
    }

    /// The `ErrorControl` value of the MSI `ServiceInstall` table, including
    /// `msidbServiceInstallErrorControlVital` when the install is vital.
    pub fn error_control_value(&self) -> i32 {
        let error_control = match self.error_control() {
            ServiceErrorControl::Ignore => 0,
            ServiceErrorControl::Normal => 1,
            ServiceErrorControl::Critical => 3,
        };
        if self.vital() {
            error_control | 0x08000
        } else {
            error_control
        }
    }

    /// The `Event` bit field of the MSI `ServiceControl` table.
    pub fn service_control_event(&self) -> i32 {
        let mut event = 0;
        if self.start_on_install() {
            event |= 0x001; // msidbServiceControlEventStart
        }
        if self.stop_on_install() {
            event |= 0x002; // msidbServiceControlEventStop
        }
        if self.remove_on_install() {
            event |= 0x008; // msidbServiceControlEventDelete
        }
        if self.start_on_uninstall() {
            event |= 0x010; // msidbServiceControlEventUninstallStart
        }
        if self.stop_on_uninstall() {
            event |= 0x020; // msidbServiceControlEventUninstallStop
        }
        if self.remove_on_uninstall() {
            event |= 0x080; // msidbServiceControlEventUninstallDelete
        }
        event
    }

    /// The `Start` value of the WiX `ServiceControl` element, or `None` when
    /// the service is never started by the installer.
    pub fn wix_control_start(&self) -> Option<&'static str> {
        match (self.start_on_install(), self.start_on_uninstall()) {
            (true, true) => Some("both"),
            (true, false) => Some("install"),
            (false, true) => Some("uninstall"),
            (false, false) => None,
        }
    }

    /// The `Stop` value of the WiX `ServiceControl` element, or `None` when
    /// the service is never stopped by the installer.
    pub fn wix_control_stop(&self) -> Option<&'static str> {
        match (self.stop_on_install(), self.stop_on_uninstall()) {
            (true, true) => Some("both"),
            (true, false) => Some("install"),
            (false, true) => Some("uninstall"),
            (false, false) => None,
        }
    }

    /// The `Remove` value of the WiX `ServiceControl` element, or `None`
    /// when the service is never deleted by the installer.
    pub fn wix_control_remove(&self) -> Option<&'static str> {
        match (self.remove_on_install(), self.remove_on_uninstall()) {
            (true, true) => Some("both"),
            (true, false) => Some("install"),
            (false, true) => Some("uninstall"),
            (false, false) => None,
        }
    }

    /// The WiX `Type` value of the `ServiceInstall` element.
    pub fn wix_service_type(&self) -> &'static str {
        match self.kind() {
            ServiceKind::OwnProcess => "ownProcess",
            ServiceKind::ShareProcess => "shareProcess",
        }
    }

    /// The WiX `Start` value of the `ServiceInstall` element.
    pub fn wix_start_type(&self) -> &'static str {
        match self.start_type() {
            ServiceStartType::Auto => "auto",
            ServiceStartType::Demand => "demand",
            ServiceStartType::Disabled => "disabled",
        }
    }

    /// The WiX `ErrorControl` value of the `ServiceInstall` element.
    pub fn wix_error_control(&self) -> &'static str {
        match self.error_control() {
            ServiceErrorControl::Ignore => "ignore",
            ServiceErrorControl::Normal => "normal",
            ServiceErrorControl::Critical => "critical",
        }
    }

    // Linux (systemd) settings:

    /// The configured `Restart=` policy, with its default.
    pub fn systemd_restart(&self) -> ServiceRestart {
        self.restart.unwrap_or(ServiceRestart::No)
    }

    /// Whether the unit is enabled at install time.
    pub fn systemd_enable(&self) -> bool {
        self.enable
            .unwrap_or(self.start_type() == ServiceStartType::Auto)
    }

    /// The targets listed in `[Install] WantedBy=`.
    pub fn systemd_wanted_by(&self) -> Vec<&str> {
        match self.wanted_by.as_ref() {
            Some(targets) => targets.iter().map(String::as_str).collect(),
            None => vec!["multi-user.target"],
        }
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct BundleSettings {
    // General settings:
    name: Option<String>,
    identifier: Option<String>,
    icon: Option<Vec<String>>,
    version: Option<String>,
    resources: Option<Vec<String>>,
    copyright: Option<String>,
    category: Option<AppCategory>,
    short_description: Option<String>,
    long_description: Option<String>,
    /// Path to an AppStream metainfo XML file to bundle in the AppImage.
    appimage_metainfo_path: Option<String>,
    /// SquashFS compression codec: `"gzip"` (default), `"lz4"`, `"lzo"`, or `"none"`.
    appimage_compression: Option<String>,
    deb_depends: Option<Vec<String>>,
    /// Linux-only packaging configuration.
    linux: Option<LinuxSettings>,
    /// macOS-only packaging configuration.
    #[serde(alias = "macos")]
    osx: Option<OsxSettings>,
    /// Windows Installer packaging configuration.
    msi: Option<MsiSettings>,
    /// Android-only packaging configuration.
    #[serde(default)]
    android: AndroidSettings,
    /// Services installed by this bundle, keyed by a local identifier.  The
    /// `msi` and `wxsmsi` formats install them as Windows services and `deb`
    /// as systemd units.
    services: Option<HashMap<String, ServiceSettings>>,
    /// The executables shipped in this bundle.  The main executable is
    /// always part of the bundle; the remaining entries are shipped next to
    /// it.  When `--bin` is not given, the first entry is the main
    /// executable.
    bins: Option<Vec<String>>,
    /// Whether an executable is a GUI application that gets its own entry
    /// point (a `.desktop` file, Start Menu and Desktop shortcuts).  Only
    /// honoured in a `[package.metadata.bundle.bin.<name>]` table, where it
    /// marks that binary.  Defaults to `true` for the main executable and
    /// `false` for the other executables in `bins`.
    gui: Option<bool>,
    /// Whether a GUI executable also gets a shortcut on the desktop, next
    /// to the Start Menu entry every GUI executable receives.  Only honoured
    /// in a `[package.metadata.bundle.bin.<name>]` table, where it marks
    /// that binary (the package table marks the main executable).  Defaults
    /// to `false`: not every application wants a shortcut on the desktop.
    desktop_shortcut: Option<bool>,
    /// PKCS#12 certificate used by the pure-Rust Apple signing backend.
    /// The bundle is left unsigned when this is not configured.
    apple_signing_p12: Option<PathBuf>,
    /// Environment variable containing the PKCS#12 certificate password.
    apple_signing_password_env: Option<String>,
    /// Optional RFC 3161 timestamp service URL for Apple code signatures.
    apple_signing_timestamp_url: Option<String>,
    /// Optional entitlements plist embedded in Apple code signatures.
    apple_signing_entitlements: Option<PathBuf>,
    /// Enable the hardened runtime in Apple code signatures.
    apple_signing_hardened_runtime: Option<bool>,
    /// Provisioning profile copied unchanged into macOS and iOS bundles.
    apple_provisioning_profile: Option<PathBuf>,
    /// Optional Authenticode configuration for `.exe` and `.msi` output.
    windows_signing: Option<WindowsSigningSettings>,
    /// Optional keyless Sigstore configuration for Linux release artifacts.
    linux_signing: Option<LinuxSigningSettings>,
    // Bundles for other binaries/examples:
    bin: Option<HashMap<String, BundleSettings>>,
    example: Option<HashMap<String, BundleSettings>>,
}

#[derive(Clone, Debug)]
pub struct Settings {
    package: cargo_metadata::Package,
    package_type: Option<PackageType>, // If `None`, use the default package type for this os
    /// Explicit target triples; empty means "build for the host". More than
    /// one produces a universal binary combined with `lipo` (macOS only).
    targets: Vec<(String, TargetInfo)>,
    features: Option<String>,
    project_out_directory: PathBuf,
    build_artifact: BuildArtifact,
    profile: String,
    all_features: bool,
    no_default_features: bool,
    prebuilt_binary: bool,
    binary_path: PathBuf,
    /// Per-target binaries that `lipo` combines into `binary_path` when more
    /// than one target triple was requested; empty otherwise.
    universal_input_binary_paths: Vec<PathBuf>,
    binary_name: String,
    /// The executables shipped in this bundle, main executable first.
    executables: Vec<Executable>,
    bundle_settings: BundleSettings,
    /// Cargo metadata may create this probe file even for a Go-only bundle.
    rustc_info_path: PathBuf,
    rustc_info_preexisting: bool,
}

/// An executable shipped in a bundle.
#[derive(Clone, Debug)]
pub struct Executable {
    /// The `[[bin]]` target name, without an extension.
    name: String,
    /// The file name of the built executable, including `.exe` for Windows
    /// package types.
    file_name: String,
    /// Where the built executable lives (after universal binary merging).
    path: PathBuf,
    /// The source file named by this Cargo target.  For Go programs this is
    /// a `.go` file in the main package rather than a Rust source file.
    source_path: Option<PathBuf>,
    /// Per-target inputs that `lipo` combines into `path` when several
    /// target triples were requested; empty otherwise.
    universal_input_paths: Vec<PathBuf>,
    /// Whether this executable gets its own application entry point.
    gui: bool,
    /// Whether this executable also gets a shortcut on the desktop.
    desktop_shortcut: bool,
    /// Application name from `[package.metadata.bundle.bin.<name>]`.
    display_name: Option<String>,
    /// Short description from `[package.metadata.bundle.bin.<name>]`.
    description: Option<String>,
    /// Category from `[package.metadata.bundle.bin.<name>]`.
    category: Option<AppCategory>,
    /// Icons from `[package.metadata.bundle.bin.<name>]`.
    icon: Option<Vec<String>>,
}

impl Executable {
    /// The `[[bin]]` target name, without an extension.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The file name of the built executable, including `.exe` for Windows
    /// package types.
    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    /// Where the built executable lives.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The source file named by this executable's Cargo target.
    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// Whether this executable is built from a Go main package rather than a
    /// Rust target. Compiler selection is deliberately per executable so a
    /// single bundle can contain both languages.
    pub fn is_go_target(&self) -> bool {
        self.source_path.as_ref().is_some_and(|source_path| {
            source_path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("go"))
        })
    }

    /// The per-target binaries that must be combined with `lipo` into
    /// `path`; empty unless more than one target was requested.
    pub fn universal_input_paths(&self) -> &[PathBuf] {
        &self.universal_input_paths
    }

    /// Whether this executable gets its own application entry point.
    pub fn is_gui(&self) -> bool {
        self.gui
    }

    /// Whether a Desktop shortcut is created for this executable.  Only a
    /// GUI executable has an entry point to put on the desktop, so a
    /// non-GUI executable never gets one, however it is configured.
    pub fn desktop_shortcut(&self) -> bool {
        self.gui && self.desktop_shortcut
    }

    /// The application name shown for this executable, if configured.
    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    /// The short description of this executable, if configured.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The application category of this executable, if configured.
    pub fn category(&self) -> Option<AppCategory> {
        self.category
    }

    /// The icon globs of this executable, if it configures its own.
    pub fn icon(&self) -> Option<&[String]> {
        self.icon.as_deref()
    }
}

/// Try to load `Cargo.toml` file in the specified directory
fn load_metadata(dir: &Path) -> crate::Result<Metadata> {
    let cargo_file_path = dir.join("Cargo.toml");
    Ok(MetadataCommand::new()
        .manifest_path(cargo_file_path)
        .exec()?)
}

/// The package types produced for `target_os` when `--format` is not given.
fn default_package_types(target_os: &str) -> crate::Result<Vec<PackageType>> {
    match target_os {
        "macos" => Ok(vec![PackageType::OsxBundle, PackageType::OsxDmg]),
        "android" => Ok(vec![PackageType::AndroidApk]),
        "ios" => Ok(vec![PackageType::IosBundle]),
        "linux" => Ok(vec![PackageType::Deb, PackageType::AppImage]), // TODO: Do Rpm too, once it's implemented.
        "windows" => Ok(vec![PackageType::WindowsMsi]),
        os => anyhow::bail!("Native {} bundles not yet supported.", os),
    }
}

impl Settings {
    pub fn new(current_dir: PathBuf, cli: &crate::Cli) -> crate::Result<Self> {
        let package_type = cli.format;
        let profile = if cli.release {
            "release".to_string()
        } else if let Some(profile) = cli.profile.as_ref() {
            if profile == "debug" {
                anyhow::bail!("Profile name `debug` is reserved")
            }
            profile.to_string()
        } else {
            "dev".to_string()
        };
        let all_features = cli.all_features;
        let no_default_features = cli.no_default_features;
        let targets = cli
            .target
            .iter()
            .map(|triple| Ok((triple.to_string(), TargetInfo::from_str(triple)?)))
            .collect::<crate::Result<Vec<_>>>()?;
        let features = cli.features.as_ref().map(|features| features.into());
        let target_root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    current_dir.join(path)
                }
            })
            .unwrap_or_else(|| current_dir.join("target"));
        let rustc_info_path = target_root.join(".rustc_info.json");
        let rustc_info_preexisting = rustc_info_path.is_file();
        let cargo_settings = load_metadata(&current_dir)?;
        let package = Settings::find_bundle_package(cli.package.as_deref(), &cargo_settings)?;
        let bundle_settings = Settings::bundle_settings_of_package(package)?;
        // `bins` and `--bin` (which may be repeated) decide which executables
        // ship in the bundle.  The main executable is the first `--bin`
        // entry, else the first `bins` entry, else the package's default
        // `[[bin]]` target.
        let main_bundle_settings = bundle_settings.clone();
        let manifest_bins = main_bundle_settings.bins.clone().unwrap_or_default();
        let entry_from_bins =
            cli.bin.is_empty() && cli.example.is_none() && !manifest_bins.is_empty();
        let build_artifact = if let Some(bin) = cli.bin.first() {
            BuildArtifact::Bin(bin.clone())
        } else if let Some(example) = cli.example.as_deref() {
            BuildArtifact::Example(example.to_string())
        } else if let Some(first) = manifest_bins.first() {
            BuildArtifact::Bin(first.clone())
        } else {
            BuildArtifact::Main
        };
        let workspace_dir = Settings::get_workspace_dir(current_dir.clone());
        // With multiple targets the per-target binaries are combined into a
        // universal binary living under its own `universal` directory.
        let target_dir_name = match targets.as_slice() {
            [] => None,
            [(triple, _)] => Some(triple.as_str()),
            _ => Some("universal"),
        };
        let target_dir =
            Settings::get_target_dir(&workspace_dir, target_dir_name, &profile, &build_artifact);
        let (bundle_settings, mut binary_name) = match &build_artifact {
            BuildArtifact::Main => {
                if let Some(target) = package
                    .targets
                    .iter()
                    .find(|target| target.kind.contains(&TargetKind::Bin))
                {
                    (bundle_settings, target.name.clone())
                } else {
                    anyhow::bail!("No `bin` target is found in package '{}'", package.name)
                }
            }
            BuildArtifact::Bin(name) => (
                match main_bundle_settings
                    .bin
                    .as_ref()
                    .and_then(|bins| bins.get(name))
                {
                    Some(settings) => Settings::merge_bundle_settings(
                        main_bundle_settings.clone(),
                        settings.clone(),
                    )?,
                    // A binary chosen from `bins` falls back to the package's
                    // main settings table without warning.
                    None if entry_from_bins => main_bundle_settings.clone(),
                    None => Settings::merge_bundle_settings(
                        main_bundle_settings.clone(),
                        bundle_settings_from_table(&main_bundle_settings.bin, "bin", name)?,
                    )?,
                },
                name.clone(),
            ),
            BuildArtifact::Example(name) => (
                Settings::merge_bundle_settings(
                    main_bundle_settings.clone(),
                    bundle_settings_from_table(&main_bundle_settings.example, "example", name)?,
                )?,
                name.clone(),
            ),
        };
        // The shipped executables carry the suffix of the OS they are built
        // for.  Resolve the formats the way `package_types()` does: without
        // `--format` the target OS's defaults apply, so a plain `cargo bundle`
        // on Windows still looks for `foo.exe`.
        let package_types = match package_type {
            Some(package_type) => vec![package_type],
            None => default_package_types(
                targets
                    .first()
                    .map(|(_, info)| info.target_os())
                    .unwrap_or(std::env::consts::OS),
            )?,
        };
        let binary_extension = if package_types.iter().any(|package_type| {
            matches!(
                package_type,
                PackageType::WindowsMsi | PackageType::WxsMsi | PackageType::WindowsBundle
            )
        }) {
            ".exe"
        } else {
            ""
        };
        binary_name += binary_extension;
        let prebuilt_binary = cli.binary_path.is_some();
        let binary_path = if let Some(path) = &cli.binary_path {
            let path = if path.is_absolute() {
                path.clone()
            } else {
                current_dir.join(path)
            };
            let metadata = std::fs::metadata(&path).map_err(|error| {
                anyhow::anyhow!("Failed to read prebuilt binary {path:?}: {error}")
            })?;
            if !metadata.is_file() {
                anyhow::bail!("Prebuilt binary path is not a file: {path:?}");
            }
            path
        } else {
            target_dir.join(&binary_name)
        };
        let universal_input_binary_paths = if !prebuilt_binary && targets.len() > 1 {
            targets
                .iter()
                .map(|(triple, _)| {
                    Settings::get_target_dir(
                        &workspace_dir,
                        Some(triple),
                        &profile,
                        &build_artifact,
                    )
                    .join(&binary_name)
                })
                .collect()
        } else {
            Vec::new()
        };
        // Every executable shipped in the bundle: the main executable first,
        // then the remaining `bins` and `--bin` entries.  Non-main executables
        // are built into the plain target directory (examples get their own
        // subdirectory) and are combined with `lipo` when several target
        // triples were requested.
        let bin_dir = Settings::get_target_dir(
            &workspace_dir,
            target_dir_name,
            &profile,
            &BuildArtifact::Main,
        );
        let mut executable_names = vec![match &build_artifact {
            BuildArtifact::Bin(name) | BuildArtifact::Example(name) => name.clone(),
            BuildArtifact::Main => binary_name
                .strip_suffix(binary_extension)
                .unwrap_or(&binary_name)
                .to_string(),
        }];
        for name in manifest_bins.iter().chain(cli.bin.iter()) {
            if !executable_names.contains(name) {
                executable_names.push(name.clone());
            }
        }
        let mut executables = Vec::<Executable>::with_capacity(executable_names.len());
        for (index, name) in executable_names.into_iter().enumerate() {
            let file_name = format!("{name}{binary_extension}");
            let (path, universal_input_paths) = if index == 0 {
                (binary_path.clone(), universal_input_binary_paths.clone())
            } else {
                let inputs = if !prebuilt_binary && targets.len() > 1 {
                    targets
                        .iter()
                        .map(|(triple, _)| {
                            Settings::get_target_dir(
                                &workspace_dir,
                                Some(triple),
                                &profile,
                                &BuildArtifact::Main,
                            )
                            .join(&file_name)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                (bin_dir.join(&file_name), inputs)
            };
            // The main executable takes its metadata from the selected bundle
            // settings; the others from their `[bin.<name>]` table.
            let per_bin = if index == 0 {
                None
            } else {
                main_bundle_settings
                    .bin
                    .as_ref()
                    .and_then(|bins| bins.get(&name))
            };
            let (gui, desktop_shortcut, display_name, description, category, icon) = if index == 0 {
                (
                    bundle_settings.gui.unwrap_or(true),
                    bundle_settings.desktop_shortcut.unwrap_or(false),
                    Some(
                        bundle_settings
                            .name
                            .clone()
                            .unwrap_or_else(|| package.name.to_string()),
                    ),
                    Some(
                        bundle_settings
                            .short_description
                            .clone()
                            .or_else(|| package.description.clone())
                            .unwrap_or_default(),
                    ),
                    bundle_settings.category,
                    bundle_settings.icon.clone(),
                )
            } else {
                (
                    per_bin.and_then(|settings| settings.gui).unwrap_or(false),
                    per_bin
                        .and_then(|settings| settings.desktop_shortcut)
                        .unwrap_or(false),
                    per_bin.and_then(|settings| settings.name.clone()),
                    per_bin.and_then(|settings| settings.short_description.clone()),
                    per_bin.and_then(|settings| settings.category),
                    per_bin.and_then(|settings| settings.icon.clone()),
                )
            };
            let source_path = package
                .targets
                .iter()
                .find(|target| target.name == name)
                .map(|target| target.src_path.as_std_path().to_path_buf());
            executables.push(Executable {
                name,
                file_name,
                path,
                source_path,
                universal_input_paths,
                gui,
                desktop_shortcut,
                display_name,
                description,
                category,
                icon,
            });
        }
        let settings = Settings {
            package: package.clone(),
            package_type,
            targets,
            features,
            build_artifact,
            profile,
            all_features,
            no_default_features,
            prebuilt_binary,
            project_out_directory: target_dir,
            binary_path,
            universal_input_binary_paths,
            binary_name,
            executables,
            bundle_settings,
            rustc_info_path,
            rustc_info_preexisting,
        };
        Ok(settings)
    }

    pub fn manifest_path(&self) -> &Path {
        Path::new(&self.package.manifest_path)
    }

    /*
        The target_dir where binaries will be compiled to by cargo can vary:
            - this directory is a member of a workspace project
            - overridden by CARGO_TARGET_DIR environment variable
            - specified in build.target-dir configuration key
            - if the build is a 'release' or 'debug' build

        This function determines where 'target' dir is and suffixes it with 'release' or 'debug'
        to determine where the compiled binary will be located.
    */
    fn get_target_dir(
        project_root_dir: &Path,
        target_dir_name: Option<&str>,
        profile: &str,
        build_artifact: &BuildArtifact,
    ) -> PathBuf {
        let mut cargo = std::process::Command::new(
            std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo")),
        );
        cargo.args(["metadata", "--no-deps", "--format-version", "1"]);

        let target_dir = cargo.output().ok().and_then(|output| {
            let json_string = String::from_utf8(output.stdout).ok()?;
            let json: Value = serde_json::from_str(&json_string).ok()?;
            Some(PathBuf::from(json.get("target_directory")?.as_str()?))
        });

        let mut path = target_dir.unwrap_or(project_root_dir.join("target"));

        if let Some(name) = target_dir_name {
            path.push(name);
        }
        path.push(if profile == "dev" { "debug" } else { profile });
        if let &BuildArtifact::Example(_) = build_artifact {
            path.push("examples");
        }
        path
    }

    /*
        The specification of the Cargo.toml Manifest that covers the "workspace" section is here:
        https://doc.rust-lang.org/cargo/reference/manifest.html#the-workspace-section

        Determining if the current project folder is part of a workspace:
            - Walk up the file system, looking for a Cargo.toml file.
            - Stop at the first one found.
            - If one is found before reaching "/" then this folder belongs to that parent workspace
    */
    fn get_workspace_dir(current_dir: PathBuf) -> PathBuf {
        let mut dir = current_dir.clone();
        let set = load_metadata(&dir);
        if set.is_ok() {
            return dir;
        }
        while dir.pop() {
            let set = load_metadata(&dir);
            if set.is_ok() {
                return dir;
            }
        }

        // Nothing found walking up the file system, return the starting directory
        current_dir
    }

    fn find_bundle_package<'a>(
        package: Option<&'a str>,
        metadata: &'a Metadata,
    ) -> crate::Result<&'a Package> {
        match package {
            Some(package) => metadata
                .packages
                .iter()
                .find(|p| p.name.as_str() == package)
                .ok_or_else(|| anyhow::anyhow!("Package '{package}' not found in workspace")),
            None => metadata
                .root_package()
                .ok_or_else(|| anyhow::anyhow!("No root package found in workspace")),
        }
    }

    /// Overlay a per-artifact settings table (bin/example) on top of the
    /// package-level table, so keys like `resources` or `icon` defined
    /// once for the package apply to every artifact unless overridden.
    fn merge_bundle_settings(
        base: BundleSettings,
        overlay: BundleSettings,
    ) -> crate::Result<BundleSettings> {
        let mut merged = serde_json::to_value(base)?;
        let overlay = serde_json::to_value(overlay)?;
        if let serde_json::Value::Object(base_map) = &mut merged
            && let serde_json::Value::Object(overlay_map) = overlay
        {
            for (key, value) in overlay_map {
                // `null` means "not set in the overlay": keep the base.
                if !value.is_null() {
                    base_map.insert(key, value);
                }
            }
        }
        Ok(serde_json::from_value(merged)?)
    }

    fn bundle_settings_of_package(package: &Package) -> crate::Result<BundleSettings> {
        if let Some(bundle) = package.metadata.get("bundle") {
            return Ok(serde_json::from_value::<BundleSettings>(bundle.clone())?);
        }
        print_warning(&format!(
            "No [package.metadata.bundle] section in package \"{}\"",
            package.name
        ))?;
        Ok(BundleSettings::default())
    }

    /// Returns the directory where the bundle should be placed.
    pub fn project_out_directory(&self) -> &Path {
        &self.project_out_directory
    }

    /// Returns the architecture for the binary being bundled (e.g. "arm" or
    /// "x86" or "x86_64").
    pub fn binary_arch(&self) -> &str {
        if let Some((_, info)) = self.targets.first() {
            info.target_arch()
        } else {
            std::env::consts::ARCH
        }
    }

    /// Returns the file name of the binary being bundled.
    pub fn binary_name(&self) -> &str {
        &self.binary_name
    }

    /// Returns the path to the binary being bundled.
    pub fn binary_path(&self) -> &Path {
        &self.binary_path
    }

    /// Whether the executable was supplied with `--binary-path` rather than
    /// being produced by cargo-bundle's compiler invocation.
    pub fn uses_prebuilt_binary(&self) -> bool {
        self.prebuilt_binary
    }

    /// Whether any selected executable needs the Go compiler.
    pub fn uses_go_compiler(&self) -> bool {
        self.executables.iter().any(Executable::is_go_target)
    }

    /// Whether any selected executable needs Cargo and the Rust compiler.
    pub fn uses_rust_compiler(&self) -> bool {
        self.executables
            .iter()
            .any(|executable| !executable.is_go_target())
    }

    /// If a specific package type was specified by the command-line, returns
    /// that package type; otherwise, if a target triple was specified by the
    /// command-line, returns the native package type(s) for that target;
    /// otherwise, returns the native package type(s) for the host platform.
    /// Fails if the host/target's native package type is not supported.
    pub fn package_types(&self) -> crate::Result<Vec<PackageType>> {
        if let Some(package_type) = self.package_type {
            Ok(vec![package_type])
        } else {
            let target_os = if let Some((_, info)) = self.targets.first() {
                info.target_os()
            } else {
                std::env::consts::OS
            };
            default_package_types(target_os)
        }
    }

    /// Every target triple requested on the command line; empty when
    /// building for the host.
    pub fn target_triples(&self) -> impl Iterator<Item = &str> {
        self.targets.iter().map(|(triple, _)| triple.as_str())
    }

    /// The per-target binaries that must be combined with `lipo` into
    /// `binary_path`; empty unless more than one target was requested.
    pub fn universal_input_binary_paths(&self) -> &[PathBuf] {
        &self.universal_input_binary_paths
    }

    /// The executables shipped in this bundle, main executable first.
    pub fn executables(&self) -> &[Executable] {
        &self.executables
    }

    /// The executables that get their own application entry point (a
    /// `.desktop` file, Start Menu and Desktop shortcuts).
    pub fn gui_executables(&self) -> Vec<&Executable> {
        self.executables
            .iter()
            .filter(|executable| executable.is_gui())
            .collect()
    }

    /// Services installed by this bundle, keyed by a local identifier.  The
    /// `msi` and `wxsmsi` formats install them as Windows services, `deb` as
    /// systemd units.
    pub fn services(&self) -> Option<&HashMap<String, ServiceSettings>> {
        self.bundle_settings.services.as_ref()
    }

    /// The file name (including `.exe` for Windows package types) of the
    /// bundled executable that hosts `service`.
    pub fn service_executable(&self, service: &ServiceSettings) -> crate::Result<String> {
        let Some(binary) = service.binary.as_deref() else {
            return Ok(self.binary_name.clone());
        };
        let primary = self
            .binary_name
            .strip_suffix(".exe")
            .unwrap_or(&self.binary_name);
        if binary == primary || binary == self.binary_name {
            return Ok(self.binary_name.clone());
        }
        if let Some(additional) = self
            .executables
            .iter()
            .find(|candidate| candidate.name == binary || candidate.file_name == binary)
        {
            return Ok(additional.file_name.clone());
        }
        anyhow::bail!(
            "The service binary `{binary}` is not part of this bundle; add it with \
             `bins = [\"{binary}\"]`"
        );
    }

    pub fn features(&self) -> Option<&str> {
        match self.features {
            Some(ref features) => Some(features.as_str()),
            None => None,
        }
    }

    /// Returns the artifact that is being bundled.
    pub fn build_artifact(&self) -> &BuildArtifact {
        &self.build_artifact
    }

    /// Returns `release`, 'dev` or other profile.
    pub fn build_profile(&self) -> &str {
        &self.profile
    }

    pub fn all_features(&self) -> bool {
        self.all_features
    }

    pub fn no_default_features(&self) -> bool {
        self.no_default_features
    }

    /// The Cargo package name. Windows Installer artifacts use this stable
    /// package identity rather than a per-executable display name.
    pub fn package_name(&self) -> &str {
        self.package.name.as_str()
    }

    pub fn bundle_name(&self) -> &str {
        self.bundle_settings
            .name
            .as_ref()
            .unwrap_or(&self.package.name)
    }

    pub fn bundle_identifier(&self) -> Cow<'_, str> {
        if let Some(identifier) = &self.bundle_settings.identifier {
            identifier.into()
        } else {
            match &self.build_artifact {
                BuildArtifact::Main => "".into(),
                BuildArtifact::Bin(name) => format!("{name}.{}", self.package.name).into(),
                BuildArtifact::Example(name) => {
                    format!("{name}.example.{}", self.package.name).into()
                }
            }
        }
    }

    /// Returns an iterator over the icon files to be used for this bundle.
    pub fn icon_files(&self) -> ResourcePaths<'_> {
        match self.bundle_settings.icon {
            Some(ref paths) => ResourcePaths::new(paths.as_slice(), false),
            None => ResourcePaths::new(&[], false),
        }
    }

    /// Returns an iterator over the icon files of `executable`, falling back
    /// to the bundle's own icons when it configures none.
    pub fn icon_files_for<'a>(&'a self, executable: &'a Executable) -> ResourcePaths<'a> {
        match executable.icon() {
            Some(paths) => ResourcePaths::new(paths, false),
            None => self.icon_files(),
        }
    }

    /// Returns an iterator over the resource files to be included in this
    /// bundle.
    pub fn resource_files(&self) -> ResourcePaths<'_> {
        match self.bundle_settings.resources {
            Some(ref paths) => ResourcePaths::new(paths.as_slice(), true),
            None => ResourcePaths::new(&[], true),
        }
    }

    pub fn version_string(&self) -> &dyn Display {
        match self.bundle_settings.version.as_ref() {
            Some(v) => v,
            None => &self.package.version,
        }
    }

    pub fn copyright_string(&self) -> Option<&str> {
        self.bundle_settings.copyright.as_deref()
    }

    pub fn author_names(&self) -> &[String] {
        &self.package.authors
    }

    pub fn authors_comma_separated(&self) -> Option<String> {
        let names = self.author_names();
        if names.is_empty() {
            None
        } else {
            Some(names.join(", "))
        }
    }

    pub fn homepage_url(&self) -> &str {
        self.package.homepage.as_deref().unwrap_or("")
    }

    pub fn app_category(&self) -> Option<AppCategory> {
        self.bundle_settings.category
    }

    pub fn short_description(&self) -> &str {
        self.bundle_settings
            .short_description
            .as_deref()
            .unwrap_or_else(|| self.package.description.as_deref().unwrap_or(""))
    }

    pub fn long_description(&self) -> Option<&str> {
        self.bundle_settings.long_description.as_deref()
    }

    /// The license terms for the installer's license dialog, in the order
    /// they are honoured: the file named by `license-file`, else the full
    /// texts of the standard licenses the SPDX `license` expression grants
    /// (see [`crate::bundle::licenses`]), else that expression verbatim
    /// when it names no standard license cargo-bundle ships.
    ///
    /// The shipped texts are templates whose `<year>`/`<owner>`/... blanks
    /// are completed from this manifest (see `license_placeholders`);
    /// the file named by `license-file` is the project's own document and is
    /// handed over as it is.
    pub fn license_content(&self) -> Option<String> {
        self.package
            .license_file
            .as_ref()
            .and_then(|license_file| {
                let dir = self
                    .manifest_path()
                    .parent()
                    .unwrap_or_else(|| Path::new("."));

                let license_path = dir.join(license_file);
                match std::fs::read_to_string(&license_path) {
                    Ok(content) => Some(content),
                    Err(err) => {
                        print_warning(&format!(
                            "Failed to read license file '{license_path:?}': {err} -- ignoring",
                        ))
                        .ok();
                        None
                    }
                }
            })
            .or_else(|| {
                let expression = self.package.license.as_deref()?;
                Some(match licenses::expand_expression(expression) {
                    Some(text) => licenses::fill_placeholders(&text, &self.license_placeholders()),
                    None => expression.to_string(),
                })
            })
    }

    /// The `Cargo.toml` values that complete the blanks the shipped license
    /// texts are written with: `<year>` is the current year (no manifest
    /// field carries one), `<owner>` the `authors`, else the `copyright`
    /// bundle setting, else the package name, `<program>` the package name
    /// and `<description>` the package description.
    fn license_placeholders(&self) -> licenses::Placeholders {
        let year = jiff::fmt::strtime::format("%Y", jiff::Timestamp::now()).unwrap_or_default();
        let owner = self
            .authors_comma_separated()
            .or_else(|| self.copyright_string().map(str::to_owned))
            .unwrap_or_else(|| self.package_name().to_string());
        licenses::Placeholders {
            year,
            owner,
            program: self.package_name().to_string(),
            description: self.short_description().to_string(),
        }
    }

    pub fn debian_dependencies(&self) -> &[String] {
        match self.bundle_settings.deb_depends {
            Some(ref dependencies) => dependencies.as_slice(),
            None => &[],
        }
    }

    pub fn linux_mime_types(&self) -> &[String] {
        self.bundle_settings
            .linux
            .as_ref()
            .and_then(|linux| linux.mime_types.as_deref())
            .unwrap_or_default()
    }

    pub fn linux_use_terminal(&self) -> Option<bool> {
        self.bundle_settings
            .linux
            .as_ref()
            .and_then(|linux| linux.use_terminal)
    }

    pub fn linux_exec_args(&self) -> Option<&str> {
        self.bundle_settings
            .linux
            .as_ref()
            .and_then(|linux| linux.exec_args.as_deref())
    }

    /// Path to an AppStream metainfo XML to bundle in the AppImage.
    pub fn appimage_metainfo_path(&self) -> Option<&str> {
        self.bundle_settings.appimage_metainfo_path.as_deref()
    }

    /// SquashFS compression codec: `"gzip"` (default), `"lz4"`, `"lzo"`, or `"none"`.
    pub fn appimage_compression(&self) -> Option<&str> {
        self.bundle_settings.appimage_compression.as_deref()
    }

    /// `StartupWMClass` for the `.desktop` entry.
    pub fn linux_startup_wm_class(&self) -> Option<&str> {
        self.bundle_settings
            .linux
            .as_ref()
            .and_then(|linux| linux.startup_wm_class.as_deref())
    }

    /// Desktop actions to emit as `[Desktop Action <id>]` groups.
    pub fn linux_desktop_actions(&self) -> Option<&HashMap<String, DesktopAction>> {
        self.bundle_settings
            .linux
            .as_ref()
            .and_then(|linux| linux.desktop_actions.as_ref())
    }

    pub fn osx_frameworks(&self) -> &[String] {
        self.bundle_settings
            .osx
            .as_ref()
            .and_then(|osx| osx.frameworks.as_deref())
            .unwrap_or_default()
    }

    pub fn osx_plugins(&self) -> &[String] {
        self.bundle_settings
            .osx
            .as_ref()
            .and_then(|osx| osx.plugins.as_deref())
            .unwrap_or_default()
    }

    pub fn osx_minimum_system_version(&self) -> Option<&str> {
        self.bundle_settings
            .osx
            .as_ref()
            .and_then(|osx| osx.minimum_system_version.as_deref())
    }

    pub fn osx_url_schemes(&self) -> &[String] {
        self.bundle_settings
            .osx
            .as_ref()
            .and_then(|osx| osx.url_schemes.as_deref())
            .unwrap_or_default()
    }

    /// Returns an iterator over the plist files for this bundle
    pub fn osx_info_plist_exts(&self) -> ResourcePaths<'_> {
        ResourcePaths::new(
            self.bundle_settings
                .osx
                .as_ref()
                .and_then(|osx| osx.info_plist_exts.as_deref())
                .unwrap_or_default(),
            false,
        )
    }

    /// macOS localizations as an [`OsxLocalizations`] wrapper.
    ///
    /// Writes `*.lproj/InfoPlist.strings` under the Resources directory.
    pub fn osx_localizations(&self) -> Option<OsxLocalizations<'_>> {
        self.bundle_settings
            .osx
            .as_ref()
            .and_then(|osx| osx.localizations.as_ref())
            .map(OsxLocalizations::new)
    }

    /// Linux desktop localizations as a [`LinuxDesktopLocalizations`] wrapper.
    ///
    /// Keys are inlined into the `.desktop` file as `Name[locale]=…` etc.
    /// Unlocalized `Name` / `Comment` still come from
    /// [`bundle_name`](Self::bundle_name) / [`short_description`](Self::short_description).
    pub fn linux_localizations(&self) -> Option<LinuxDesktopLocalizations<'_>> {
        self.bundle_settings
            .linux
            .as_ref()
            .and_then(|linux| linux.localizations.as_ref())
            .map(LinuxDesktopLocalizations::new)
    }

    /// An SVG that becomes the Finder window background of the DMG. It must
    /// contain elements with ids `app` and `applications`, whose centers
    /// become the icon positions.
    #[cfg(unix)]
    pub fn osx_dmg_background(&self) -> Option<&Path> {
        self.bundle_settings
            .osx
            .as_ref()
            .and_then(|osx| osx.dmg_background.as_deref())
    }

    /// Android-only packaging configuration.
    pub fn android(&self) -> &AndroidSettings {
        &self.bundle_settings.android
    }

    /// Whether generated MSIs are per-machine installs that prompt for
    /// elevation (UAC).  Defaults to `true`; `[package.metadata.bundle.msi]
    /// elevate = false` opts into a per-user install without a prompt.
    pub fn msi_elevate(&self) -> bool {
        self.bundle_settings
            .msi
            .as_ref()
            .is_none_or(|msi| msi.elevate)
    }

    /// The `UpgradeCode` GUID configured in `[package.metadata.bundle.msi]`,
    /// if any.  Both Windows Installer backends use it instead of deriving
    /// one from the bundle name and authors, so a package can keep upgrading
    /// a product line whose UpgradeCode was fixed elsewhere.  It must stay
    /// the same for every release, or new versions install side by side
    /// instead of upgrading.
    ///
    /// Parsing cannot fail here: the value was checked to be a UUID when the
    /// manifest was read.
    pub fn msi_upgrade_code(&self) -> Option<uuid::Uuid> {
        self.bundle_settings
            .msi
            .as_ref()
            .and_then(|msi| msi.upgrade_code.as_deref())
            .map(str::parse)
            .transpose()
            .expect("`upgrade_code` is validated when the manifest is read")
    }

    /// PKCS#12 certificate used by the pure-Rust Apple signing backend.
    pub fn apple_signing_p12(&self) -> Option<&Path> {
        self.bundle_settings.apple_signing_p12.as_deref()
    }

    /// Environment variable containing the Apple PKCS#12 certificate password.
    pub fn apple_signing_password_env(&self) -> Option<&str> {
        self.bundle_settings.apple_signing_password_env.as_deref()
    }

    /// Optional RFC 3161 timestamp service URL for Apple code signatures.
    pub fn apple_signing_timestamp_url(&self) -> Option<&str> {
        self.bundle_settings.apple_signing_timestamp_url.as_deref()
    }

    /// Entitlements plist embedded in Apple code signatures.
    pub fn apple_signing_entitlements(&self) -> Option<&Path> {
        self.bundle_settings.apple_signing_entitlements.as_deref()
    }

    /// Whether to enable the hardened runtime during Apple code signing.
    pub fn apple_signing_hardened_runtime(&self) -> bool {
        self.bundle_settings
            .apple_signing_hardened_runtime
            .unwrap_or(false)
    }

    /// Provisioning profile embedded in macOS and iOS bundles before signing.
    pub fn apple_provisioning_profile(&self) -> Option<&Path> {
        self.bundle_settings.apple_provisioning_profile.as_deref()
    }

    /// Authenticode configuration, when Windows signing has been requested.
    pub fn windows_signing(&self) -> Option<&WindowsSigningSettings> {
        self.bundle_settings.windows_signing.as_ref()
    }

    /// Keyless Sigstore configuration for Linux release artifacts.
    pub fn linux_signing(&self) -> Option<&LinuxSigningSettings> {
        self.bundle_settings.linux_signing.as_ref()
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        // `cargo metadata` runs a Rust compiler probe even when every target
        // is Go. Remove only the probe file we can prove was absent before
        // metadata loading, and never touch a mixed Rust/Go project's file.
        if self.uses_go_compiler() && !self.uses_rust_compiler() && !self.rustc_info_preexisting {
            let _ = std::fs::remove_file(&self.rustc_info_path);
        }
    }
}

fn bundle_settings_from_table(
    opt_map: &Option<HashMap<String, BundleSettings>>,
    map_name: &str,
    bundle_name: &str,
) -> crate::Result<BundleSettings> {
    if let Some(bundle_settings) = opt_map.as_ref().and_then(|map| map.get(bundle_name)) {
        Ok(bundle_settings.clone())
    } else {
        print_warning(&format!(
            "No [package.metadata.bundle.{map_name}.{bundle_name}] section in Cargo.toml"
        ))?;
        Ok(BundleSettings::default())
    }
}

pub struct ResourcePaths<'a> {
    pattern_iter: std::slice::Iter<'a, String>,
    glob_iter: Option<glob::Paths>,
    walk_iter: Option<walkdir::IntoIter>,
    allow_walk: bool,
}

impl<'a> ResourcePaths<'a> {
    fn new(patterns: &'a [String], allow_walk: bool) -> ResourcePaths<'a> {
        ResourcePaths {
            pattern_iter: patterns.iter(),
            glob_iter: None,
            walk_iter: None,
            allow_walk,
        }
    }
}

impl Iterator for ResourcePaths<'_> {
    type Item = crate::Result<PathBuf>;

    fn next(&mut self) -> Option<crate::Result<PathBuf>> {
        loop {
            if let Some(ref mut walk_entries) = self.walk_iter
                && let Some(entry) = walk_entries.next()
            {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => return Some(Err(anyhow::Error::from(error))),
                };
                let path = entry.path();
                if path.is_dir() {
                    continue;
                }
                return Some(Ok(path.to_path_buf()));
            }
            self.walk_iter = None;
            if let Some(ref mut glob_paths) = self.glob_iter
                && let Some(glob_result) = glob_paths.next()
            {
                let path = match glob_result {
                    Ok(path) => path,
                    Err(error) => return Some(Err(anyhow::Error::from(error))),
                };
                if path.is_dir() {
                    if self.allow_walk {
                        let walk = walkdir::WalkDir::new(path);
                        self.walk_iter = Some(walk.into_iter());
                        continue;
                    } else {
                        return Some(Err(anyhow::anyhow!("{path:?} is a directory")));
                    }
                }
                return Some(Ok(path));
            }
            self.glob_iter = None;
            if let Some(pattern) = self.pattern_iter.next() {
                let glob = match glob::glob(pattern) {
                    Ok(glob) => glob,
                    Err(error) => return Some(Err(anyhow::Error::from(error))),
                };
                self.glob_iter = Some(glob);
                continue;
            }
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppCategory, BundleSettings, ServiceErrorControl, ServiceKind, ServiceSettings,
        ServiceStartType,
    };
    use crate::bundle::localization::DesktopKeywords;
    use std::path::PathBuf;

    #[test]
    fn parse_cargo_toml() {
        let toml_str = "\
            name = \"Example Application\"\n\
            identifier = \"com.example.app\"\n\
            resources = [\"data\", \"foo/bar\"]\n\
            category = \"Puzzle Game\"\n\
            long_description = \"\"\"\n\
            This is an example of a\n\
            simple application.\n\
            \"\"\"\n";
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        assert_eq!(bundle.name, Some("Example Application".to_string()));
        assert_eq!(bundle.identifier, Some("com.example.app".to_string()));
        assert_eq!(bundle.icon, None);
        assert_eq!(bundle.version, None);
        assert_eq!(
            bundle.resources,
            Some(vec!["data".to_string(), "foo/bar".to_string()])
        );
        assert_eq!(bundle.category, Some(AppCategory::PuzzleGame));
        assert_eq!(
            bundle.long_description,
            Some(
                "This is an example of a\n\
                         simple application.\n"
                    .to_string()
            )
        );
    }

    #[test]
    fn platform_tables_are_typed() {
        let bundle: BundleSettings = toml::from_str(
            r#"
                name = "Cross-platform name"
                identifier = "com.example.shared"
                resources = ["shared"]

                [osx]
                frameworks = ["WebKit.framework"]
            "#,
        )
        .unwrap();

        assert_eq!(bundle.name.as_deref(), Some("Cross-platform name"));
        assert_eq!(
            bundle.osx.unwrap().frameworks,
            Some(vec!["WebKit.framework".into()])
        );
        assert!(toml::from_str::<BundleSettings>("frameworks = [\"WebKit.framework\"]").is_err());
        assert!(
            toml::from_str::<BundleSettings>("osx_frameworks = [\"WebKit.framework\"]").is_err()
        );
    }

    #[test]
    fn parses_signing_configuration() {
        let bundle: BundleSettings = toml::from_str(
            r#"
                apple_signing_p12 = "certs/apple.p12"
                apple_signing_password_env = "APPLE_SIGNING_PASSWORD"
                apple_provisioning_profile = "profiles/app.profile"

                [windows_signing]
                certificate_path = "certs/windows.p12"
                certificate_password_env = "WINDOWS_SIGNING_PASSWORD"

                [linux_signing]
                identity_token_env = "SIGSTORE_ID_TOKEN"
            "#,
        )
        .unwrap();

        assert_eq!(
            bundle.apple_signing_p12,
            Some(PathBuf::from("certs/apple.p12"))
        );
        assert_eq!(
            bundle.apple_provisioning_profile,
            Some(PathBuf::from("profiles/app.profile"))
        );
        assert_eq!(
            bundle
                .windows_signing
                .as_ref()
                .unwrap()
                .certificate_password_env
                .as_deref(),
            Some("WINDOWS_SIGNING_PASSWORD")
        );
        assert_eq!(
            bundle.linux_signing.as_ref().unwrap().identity_token_env,
            "SIGSTORE_ID_TOKEN"
        );
    }

    #[test]
    fn parse_bin_and_example_bundles() {
        let toml_str = "\
            [bin.foo]\n\
            name = \"Foo App\"\n\
            \n\
            [bin.bar]\n\
            name = \"Bar App\"\n\
            \n\
            [example.baz]\n\
            name = \"Baz Example\"\n";
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        assert!(bundle.example.is_some());

        let bins = bundle.bin.as_ref().unwrap();
        assert!(bins.contains_key("foo"));
        let foo: &BundleSettings = bins.get("foo").unwrap();
        assert_eq!(foo.name, Some("Foo App".to_string()));
        assert!(bins.contains_key("bar"));
        let bar: &BundleSettings = bins.get("bar").unwrap();
        assert_eq!(bar.name, Some("Bar App".to_string()));

        let examples = bundle.example.as_ref().unwrap();
        assert!(examples.contains_key("baz"));
        let baz: &BundleSettings = examples.get("baz").unwrap();
        assert_eq!(baz.name, Some("Baz Example".to_string()));
    }

    #[test]
    fn dmg_round_trip() {
        use super::PackageType;

        assert_eq!(
            PackageType::from_short_name("dmg"),
            Some(PackageType::OsxDmg)
        );

        assert_eq!(PackageType::OsxDmg.short_name(), "dmg");
        assert_eq!(PackageType::OsxDmg.to_string(), "dmg");
    }

    #[test]
    fn exe_round_trip() {
        use super::PackageType;

        assert_eq!(
            PackageType::from_short_name("exe"),
            Some(PackageType::WindowsBundle)
        );

        assert_eq!(PackageType::WindowsBundle.short_name(), "exe");
        assert_eq!(PackageType::WindowsBundle.to_string(), "exe");
    }

    #[test]
    fn all_package_types_are_listed() {
        use super::PackageType;
        let all = PackageType::all();
        assert!(all.contains(&"dmg"), "dmg missing from PackageType::all()");
        assert!(all.contains(&"exe"), "exe missing from PackageType::all()");
    }

    #[test]
    fn every_listed_package_type_round_trips() {
        use super::PackageType;
        for name in PackageType::all() {
            let package_type = PackageType::from_short_name(name).unwrap();
            assert_eq!(package_type.short_name(), *name);
        }
        assert!(PackageType::all().contains(&"apk") && PackageType::all().contains(&"ipa"));
    }

    #[test]
    fn android_settings_parse_with_defaults_and_reject_unknown_keys() {
        let bundle: BundleSettings = toml::from_str(
            r#"
                [android]
                version_code = 7
                min_sdk = 24
                permissions = ["android.permission.INTERNET"]
                signing_key = "keys/release.pem"
            "#,
        )
        .unwrap();
        assert_eq!(bundle.android.version_code, Some(7));
        assert_eq!(bundle.android.min_sdk, Some(24));
        assert_eq!(bundle.android.target_sdk, None);
        assert_eq!(bundle.android.permissions, ["android.permission.INTERNET"]);
        assert_eq!(bundle.android.signing_key, Some("keys/release.pem".into()));

        let defaults: BundleSettings = toml::from_str("name = \"App\"").unwrap();
        assert!(defaults.android.permissions.is_empty());
        assert!(toml::from_str::<BundleSettings>("[android]\nversion = 1").is_err());
    }

    #[test]
    fn osx_localizations_parses_from_toml() {
        let toml_str = r#"
            [osx.localizations.fr]
            CFBundleDisplayName = "Mon Application"

            [osx.localizations.de]
            CFBundleDisplayName = "Meine Anwendung"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        let locs = bundle.osx.unwrap().localizations.unwrap();
        assert_eq!(locs["fr"]["CFBundleDisplayName"], "Mon Application");
        assert_eq!(locs["de"]["CFBundleDisplayName"], "Meine Anwendung");
    }

    #[test]
    fn linux_localizations_parses_from_toml() {
        let toml_str = r#"
            [linux.localizations.fr]
            Name = "Mon App"
            Comment = "Une description"
            GenericName = "Utilitaire"
            Keywords = ["outil", "utilitaire"]

            [linux.localizations.de]
            Name = "Meine App"
            Comment = "Eine Beschreibung"
            Keywords = "werkzeug;dienstprogramm"

            [linux.localizations.pt_BR]
            Name = "Meu App"
            Comment = "Uma descrição"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        let locs = bundle.linux.unwrap().localizations.unwrap();

        assert_eq!(locs["fr"].name.as_deref(), Some("Mon App"));
        assert_eq!(locs["fr"].comment.as_deref(), Some("Une description"));
        assert_eq!(locs["fr"].generic_name.as_deref(), Some("Utilitaire"));
        match locs["fr"].keywords.as_ref().unwrap() {
            DesktopKeywords::List(items) => {
                assert_eq!(items, &["outil".to_string(), "utilitaire".to_string()]);
            }
            DesktopKeywords::String(_) => panic!("expected Keywords list for fr"),
        }

        assert_eq!(locs["de"].name.as_deref(), Some("Meine App"));
        match locs["de"].keywords.as_ref().unwrap() {
            DesktopKeywords::String(s) => assert_eq!(s, "werkzeug;dienstprogramm"),
            DesktopKeywords::List(_) => panic!("expected Keywords string for de"),
        }

        assert_eq!(locs["pt_BR"].name.as_deref(), Some("Meu App"));
        assert!(locs["pt_BR"].generic_name.is_none());
        assert!(locs["pt_BR"].keywords.is_none());
    }

    #[test]
    fn parse_appimage_feature_settings() {
        let toml_str = r#"
            name = "AppImage App"
            identifier = "com.example.appimage"
            appimage_metainfo_path = "assets/metainfo.xml"
            appimage_compression = "lz4"

            [linux]
            startup_wm_class = "myapp"

            [linux.desktop_actions.new-window]
            Name = "New Window"
            Exec = "myapp --new-window"

            [linux.desktop_actions.new-window.NameLocalized]
            fr = "Nouvelle fenetre"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        assert_eq!(
            bundle.appimage_metainfo_path.as_deref(),
            Some("assets/metainfo.xml")
        );
        assert_eq!(bundle.appimage_compression.as_deref(), Some("lz4"));
        assert_eq!(
            bundle.linux.as_ref().unwrap().startup_wm_class.as_deref(),
            Some("myapp")
        );

        let actions = bundle.linux.unwrap().desktop_actions.unwrap();
        let action = &actions["new-window"];
        assert_eq!(action.name, "New Window");
        assert_eq!(action.exec.as_deref(), Some("myapp --new-window"));
        assert!(action.icon.is_none());
        assert_eq!(
            action.name_localized.as_ref().unwrap()["fr"],
            "Nouvelle fenetre"
        );
    }

    #[test]
    fn parse_bins_and_gui_flags() {
        let toml_str = r#"
            identifier = "com.example.multibin"
            bins = ["multibin", "multibin-tool", "multibin-helper"]

            [bin.multibin-tool]
            gui = true
            desktop_shortcut = true
            name = "MultiBin Tool"
            short_description = "The MultiBin tool"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        assert_eq!(
            bundle.bins,
            Some(vec![
                "multibin".to_string(),
                "multibin-tool".to_string(),
                "multibin-helper".to_string(),
            ])
        );
        // The main executable is a GUI application unless it says otherwise.
        assert_eq!(bundle.gui, None);
        // Desktop shortcuts are opt-in per executable, off by default.
        assert_eq!(bundle.desktop_shortcut, None);

        let bins = bundle.bin.as_ref().unwrap();
        let tool = bins.get("multibin-tool").unwrap();
        assert_eq!(tool.gui, Some(true));
        assert_eq!(tool.desktop_shortcut, Some(true));
        assert_eq!(tool.name.as_deref(), Some("MultiBin Tool"));
        assert_eq!(tool.short_description.as_deref(), Some("The MultiBin tool"));
        // Binaries without their own table are shipped without an entry point.
        assert!(!bins.contains_key("multibin-helper"));
    }

    #[test]
    fn parse_services() {
        let toml_str = r#"
            identifier = "com.example.acme"
            bins = ["acme", "acmed"]

            [services.acme_worker]
            display_name = "Acme Worker"
            description = "Processes Acme jobs"
            binary = "acmed"
            start = "demand"
            type = "shareProcess"
            error_control = "critical"
            arguments = "--service"
            dependencies = ["RpcSs", "+LoadOrderGroup"]
            load_order_group = "System"
            account = ".\\svc"
            vital = false
            stop_on_uninstall = false

            # Linux (systemd) settings
            restart = "on-failure"
            enable = true
            wanted_by = ["multi-user.target"]
            after = ["network.target"]
            requires = ["postgresql.service"]
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        let services = bundle.services.unwrap();
        let service = services.get("acme_worker").unwrap();

        // The table key doubles as the service name.
        assert_eq!(service.service_name("acme_worker"), "acme_worker");
        assert_eq!(service.service_display_name("acme_worker"), "Acme Worker");
        assert_eq!(service.binary.as_deref(), Some("acmed"));
        assert_eq!(service.start_type(), ServiceStartType::Demand);
        assert_eq!(service.kind(), ServiceKind::ShareProcess);
        assert_eq!(service.error_control(), ServiceErrorControl::Critical);
        assert_eq!(service.account.as_deref(), Some(".\\svc"));
        assert!(!service.vital());
        assert!(!service.stop_on_uninstall());

        // MSI `ServiceInstall` values.
        assert_eq!(service.service_type_flags(), 0x20);
        assert_eq!(service.start_type_value(), 3);
        // Not vital, so `msidbServiceInstallErrorControlVital` is absent.
        assert_eq!(service.error_control_value(), 3);

        // start on install, stop on install, delete on uninstall; the
        // uninstall stop was turned off above.
        assert_eq!(service.service_control_event(), 0x001 | 0x002 | 0x080);

        // WiX element values.
        assert_eq!(service.wix_service_type(), "shareProcess");
        assert_eq!(service.wix_start_type(), "demand");
        assert_eq!(service.wix_error_control(), "critical");
        assert_eq!(service.wix_control_start(), Some("install"));
        assert_eq!(service.wix_control_stop(), Some("install"));
        assert_eq!(service.wix_control_remove(), Some("uninstall"));

        // Linux (systemd) values.
        assert_eq!(service.systemd_restart(), super::ServiceRestart::OnFailure);
        assert!(service.systemd_enable());
        assert_eq!(service.systemd_wanted_by(), vec!["multi-user.target"]);
        assert_eq!(service.after.as_deref().unwrap()[0], "network.target");
        assert_eq!(
            service.requires.as_deref().unwrap()[0],
            "postgresql.service"
        );
    }

    #[test]
    fn service_defaults_match_the_common_case() {
        let service = ServiceSettings::default();
        // Own process, auto start, normal error control, vital install.
        assert_eq!(service.service_type_flags(), 0x10);
        assert_eq!(service.start_type_value(), 2);
        assert_eq!(service.error_control_value(), 1 | 0x08000);
        // Start and stop on install, stop and remove on uninstall.
        assert_eq!(
            service.service_control_event(),
            0x001 | 0x002 | 0x020 | 0x080
        );
        assert_eq!(service.wix_control_start(), Some("install"));
        assert_eq!(service.wix_control_stop(), Some("both"));
        assert_eq!(service.wix_control_remove(), Some("uninstall"));
        assert!(service.wait());
        assert!(service.start_on_install());
        assert!(!service.start_on_uninstall());
        assert!(!service.remove_on_install());
        assert!(service.remove_on_uninstall());

        // systemd defaults: no restart, enabled only for `start = "auto"`,
        // and the conventional `multi-user.target` install target.
        assert_eq!(service.systemd_restart(), super::ServiceRestart::No);
        assert!(service.systemd_enable());
        assert_eq!(service.systemd_wanted_by(), vec!["multi-user.target"]);
    }

    #[test]
    fn parses_msi_elevation_configuration() {
        // Elevation - and with it the UAC prompt - is on by default.
        let bundle: BundleSettings = toml::from_str("").unwrap();
        assert!(bundle.msi.is_none());

        // A `[msi]` table without the key keeps the default.
        let bundle: BundleSettings = toml::from_str("[msi]").unwrap();
        assert!(bundle.msi.unwrap().elevate);

        // ...and it can be switched off for a per-user install.
        let bundle: BundleSettings = toml::from_str("[msi]\nelevate = false").unwrap();
        assert!(!bundle.msi.unwrap().elevate);

        // Unknown keys are rejected, like the other platform tables.
        assert!(toml::from_str::<BundleSettings>("[msi]\nnope = true").is_err());
    }

    /// `[package.metadata.bundle.msi] upgrade_code` pins the UpgradeCode of
    /// the package.  It has to be a UUID - a typo fails while the manifest
    /// is read - and every spelling Windows Installer accepts is accepted
    /// here, kept exactly as written for the backends to format.
    #[test]
    fn parses_msi_upgrade_code() {
        // Unset: the backends derive a GUID from the bundle identity.
        let bundle: BundleSettings = toml::from_str("").unwrap();
        assert!(bundle.msi.is_none_or(|msi| msi.upgrade_code.is_none()));

        let configured = "7C9E6679-70C1-4D86-A234-2A0C8B0A4C9E";
        let braced = format!("{{{configured}}}");
        let urn = format!("urn:uuid:{}", configured.to_lowercase());
        for spelling in [configured, braced.as_str(), urn.as_str()] {
            let bundle: BundleSettings =
                toml::from_str(&format!("[msi]\nupgrade_code = \"{spelling}\"")).unwrap();
            assert_eq!(
                bundle.msi.unwrap().upgrade_code.as_deref(),
                Some(spelling),
                "the GUID must be kept as it was written"
            );
        }

        // Anything that is not a UUID is rejected when the manifest is read.
        assert!(toml::from_str::<BundleSettings>("[msi]\nupgrade_code = \"not-a-uuid\"").is_err());
        assert!(toml::from_str::<BundleSettings>("[msi]\nupgrade_code = 7").is_err());
    }
}
