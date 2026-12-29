use super::category::AppCategory;
use super::common::print_warning;
use super::licenses;
use super::localization::{LinuxDesktopLocale, LinuxDesktopLocalizations, OsxLocalizations};
use anyhow::Context;
use cargo_metadata::{Metadata, MetadataCommand, Package, TargetKind};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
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

    /// Whether this format builds a single application container that needs
    /// one resolved launch target (a `.app` or an AppImage).
    pub const fn is_single_application_container(&self) -> bool {
        matches!(
            self,
            PackageType::OsxBundle | PackageType::OsxDmg | PackageType::AppImage
        )
    }

    /// Whether this format ships exactly one executable and no more (the
    /// iOS/Android bundles and the bare Windows executable).
    pub const fn requires_single_executable(&self) -> bool {
        matches!(
            self,
            PackageType::IosBundle
                | PackageType::IosIpa
                | PackageType::AndroidApk
                | PackageType::WindowsBundle
        )
    }

    /// Whether that single executable must be a GUI application.  The bare
    /// Windows executable may be a console program, but an application bundle
    /// needs a GUI to launch.
    pub const fn requires_gui_executable(&self) -> bool {
        matches!(
            self,
            PackageType::IosBundle | PackageType::IosIpa | PackageType::AndroidApk
        )
    }
}

/// The Cargo target kind an executable is built from.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Deserialize,
    serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ExecutableKind {
    /// A `[[bin]]` target.  This is the default.
    #[default]
    Bin,
    /// An `[[example]]` target, built into the examples output directory.
    Example,
}

impl ExecutableKind {
    /// The `kind` value that names this target kind in the manifest.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bin => "bin",
            Self::Example => "example",
        }
    }

    /// The Cargo target kind this executable is built from.
    pub const fn target_kind(self) -> TargetKind {
        match self {
            Self::Bin => TargetKind::Bin,
            Self::Example => TargetKind::Example,
        }
    }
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

/// Per-executable FreeDesktop launcher settings, under
/// `[package.metadata.bundle.executables.<name>.linux]`.
///
/// Every GUI executable carries its own complete set: these settings are
/// never inherited from the package table or from another executable.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutableLinuxSettings {
    /// MIME types the application handles (`MimeType=`).
    pub mime_types: Option<Vec<String>>,
    /// Extra arguments appended to `Exec=` (for example `%F`).
    pub exec_args: Option<String>,
    /// Whether the launcher runs in a terminal (`Terminal=`).  Defaults to
    /// `false`.
    pub use_terminal: Option<bool>,
    /// Localized `Name`/`Comment`/... values for the `.desktop` file.
    pub localizations: Option<HashMap<String, LinuxDesktopLocale>>,
    /// `StartupWMClass` for the `.desktop` entry.
    pub startup_wm_class: Option<String>,
    /// Desktop actions emitted as `[Desktop Action <id>]` groups.
    pub desktop_actions: Option<HashMap<String, DesktopAction>>,
}

/// macOS-only packaging configuration, under
/// `[package.metadata.bundle.macos]`.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MacosSettings {
    pub frameworks: Option<Vec<String>>,
    pub plugins: Option<Vec<String>>,
    pub minimum_system_version: Option<String>,
    pub url_schemes: Option<Vec<String>>,
    pub info_plist_exts: Option<Vec<String>>,
    pub localizations: Option<HashMap<String, HashMap<String, String>>>,
    pub dmg_background: Option<PathBuf>,
    /// The executable a `.app`/DMG launches when inference cannot decide:
    /// required when the selection has no GUI executable but several
    /// executables.  See [`crate::bundle::entry_point`].
    pub entrypoint: Option<String>,
}

/// DEB packaging configuration, under `[package.metadata.bundle.deb]`.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct DebSettings {
    /// Extra `Depends:` entries of the generated package.
    pub depends: Option<Vec<String>>,
}

/// AppImage packaging configuration, under
/// `[package.metadata.bundle.appimage]`.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppImageSettings {
    /// Path to an AppStream metainfo XML file to bundle in the AppImage.
    pub metainfo_path: Option<String>,
    /// SquashFS compression codec: `"gzip"` (default), `"lz4"`, `"lzo"`, or
    /// `"none"`.
    pub compression: Option<String>,
    /// The executable `AppRun` points at when inference cannot decide:
    /// required when the selection has no GUI executable but several
    /// executables.  See [`crate::bundle::entry_point`].
    pub entrypoint: Option<String>,
}

/// Apple code-signing configuration, under
/// `[package.metadata.bundle.apple_signing]`.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppleSigningSettings {
    /// PKCS#12 certificate used by the pure-Rust Apple signing backend.
    /// The bundle is left unsigned when this is not configured.
    pub p12: Option<PathBuf>,
    /// Environment variable containing the PKCS#12 certificate password.
    pub password_env: Option<String>,
    /// Optional entitlements plist embedded in Apple code signatures.
    pub entitlements: Option<PathBuf>,
    /// Enable the hardened runtime in Apple code signatures.
    pub hardened_runtime: Option<bool>,
    /// Optional RFC 3161 timestamp service URL for Apple code signatures.
    pub timestamp_url: Option<String>,
    /// Provisioning profile copied unchanged into macOS and iOS bundles.
    pub provisioning_profile: Option<PathBuf>,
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
    /// The bundled executable that hosts the service.  Required: it must
    /// name one of the executables selected for this bundle (a
    /// `[package.metadata.bundle.executables.<name>]` table, a `--bin`
    /// target, or the implicitly selected sole binary).
    pub binary: String,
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
    /// DEB packaging configuration.
    deb: Option<DebSettings>,
    /// AppImage packaging configuration.
    appimage: Option<AppImageSettings>,
    /// macOS-only packaging configuration.
    macos: Option<MacosSettings>,
    /// Windows Installer packaging configuration.
    msi: Option<MsiSettings>,
    /// Android-only packaging configuration.
    #[serde(default)]
    android: AndroidSettings,
    /// Apple code-signing configuration.
    apple_signing: Option<AppleSigningSettings>,
    /// Optional Authenticode configuration for `.exe` and `.msi` output.
    windows_signing: Option<WindowsSigningSettings>,
    /// Optional keyless Sigstore configuration for Linux release artifacts.
    linux_signing: Option<LinuxSigningSettings>,
    /// Services installed by this bundle, keyed by a local identifier.  The
    /// `msi` and `wxsmsi` formats install them as Windows services and `deb`
    /// as systemd units.  Every service names its host executable with
    /// `binary`.
    services: Option<BTreeMap<String, ServiceSettings>>,
    /// The executables shipped in this bundle, keyed by target name.  A
    /// table's presence opts that target into the bundle; every table
    /// defaults to a non-GUI executable, including the first one.  When no
    /// table exists, a package with exactly one Cargo binary target selects
    /// it implicitly.
    executables: Option<BTreeMap<String, ExecutableSettings>>,
}

impl BundleSettings {
    /// Rejects configurations that cannot be honoured, with an error naming
    /// the offending table.
    fn validate(&self) -> crate::Result<()> {
        for (name, executable) in self.executables.iter().flatten() {
            executable.validate(name)?;
        }
        Ok(())
    }
}

/// One executable to ship, under `[package.metadata.bundle.executables.<name>]`.
///
/// This is a dedicated, non-recursive table: it cannot hold resources,
/// signing settings, services, installer settings or further executables.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutableSettings {
    /// Which Cargo target to build.  Defaults to `"bin"`.
    #[serde(default)]
    pub kind: ExecutableKind,
    /// Whether this executable is a graphical application eligible for its
    /// own launcher.  Defaults to `false` for every executable.
    pub gui: Option<bool>,
    /// Launcher/display name.
    pub name: Option<String>,
    /// Launcher description.
    pub short_description: Option<String>,
    /// Launcher category.
    pub category: Option<AppCategory>,
    /// Launcher icon set; overrides the bundle-wide `icon` default.
    pub icon: Option<Vec<String>>,
    /// Whether a GUI executable also gets a shortcut on the desktop.
    /// Requires `gui = true` and defaults to `false`.
    pub desktop_shortcut: Option<bool>,
    /// Per-launcher Linux settings (`.desktop` file contents).
    pub linux: Option<ExecutableLinuxSettings>,
}

impl ExecutableSettings {
    fn validate(&self, name: &str) -> crate::Result<()> {
        if self.desktop_shortcut == Some(true) && self.gui != Some(true) {
            anyhow::bail!(
                "`[package.metadata.bundle.executables.{name}]` sets \
                 `desktop_shortcut = true` on a non-GUI executable; \
                 `desktop_shortcut` requires `gui = true`"
            );
        }
        Ok(())
    }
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
    profile: String,
    all_features: bool,
    no_default_features: bool,
    prebuilt_binary: bool,
    /// The executables shipped in this bundle, in deterministic target-name
    /// order.  No member has any special status.
    executables: Vec<Executable>,
    bundle_settings: BundleSettings,
    /// Cargo metadata may create this probe file even for a Go-only bundle.
    rustc_info_path: PathBuf,
    rustc_info_preexisting: bool,
}

/// An executable shipped in a bundle.
#[derive(Clone, Debug)]
pub struct Executable {
    /// The Cargo target name, without an extension.
    name: String,
    /// Which Cargo target kind this executable is built from.
    kind: ExecutableKind,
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
    /// Whether this executable is a graphical application eligible for its
    /// own launcher.
    gui: bool,
    /// Whether this executable also gets a shortcut on the desktop.
    desktop_shortcut: bool,
    /// Launcher name from `[package.metadata.bundle.executables.<name>]`.
    display_name: Option<String>,
    /// Launcher description from `[package.metadata.bundle.executables.<name>]`.
    description: Option<String>,
    /// Category from `[package.metadata.bundle.executables.<name>]`.
    category: Option<AppCategory>,
    /// Icons from `[package.metadata.bundle.executables.<name>]`.
    icon: Option<Vec<String>>,
    /// Per-launcher Linux `.desktop` settings.
    linux: Option<ExecutableLinuxSettings>,
}

impl Executable {
    /// The Cargo target name, without an extension.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Which Cargo target kind this executable is built from.
    pub fn kind(&self) -> ExecutableKind {
        self.kind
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

    /// The launcher name shown for this executable, if configured.
    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    /// The short description of this executable, if configured.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The launcher category of this executable, if configured.
    pub fn category(&self) -> Option<AppCategory> {
        self.category
    }

    /// The icon globs of this executable, if it configures its own.
    pub fn icon(&self) -> Option<&[String]> {
        self.icon.as_deref()
    }

    /// MIME types this executable's `.desktop` file declares.
    pub fn linux_mime_types(&self) -> &[String] {
        self.linux
            .as_ref()
            .and_then(|linux| linux.mime_types.as_deref())
            .unwrap_or_default()
    }

    /// Whether this executable's `.desktop` file runs in a terminal.
    pub fn linux_use_terminal(&self) -> bool {
        self.linux
            .as_ref()
            .and_then(|linux| linux.use_terminal)
            .unwrap_or(false)
    }

    /// Extra `Exec=` arguments of this executable's `.desktop` file.
    pub fn linux_exec_args(&self) -> Option<&str> {
        self.linux
            .as_ref()
            .and_then(|linux| linux.exec_args.as_deref())
    }

    /// `StartupWMClass` of this executable's `.desktop` file.
    pub fn linux_startup_wm_class(&self) -> Option<&str> {
        self.linux
            .as_ref()
            .and_then(|linux| linux.startup_wm_class.as_deref())
    }

    /// Desktop actions of this executable's `.desktop` file.
    pub fn linux_desktop_actions(&self) -> Option<&HashMap<String, DesktopAction>> {
        self.linux
            .as_ref()
            .and_then(|linux| linux.desktop_actions.as_ref())
    }

    /// Localizations of this executable's `.desktop` file.
    pub fn linux_localizations(&self) -> Option<LinuxDesktopLocalizations<'_>> {
        self.linux
            .as_ref()
            .and_then(|linux| linux.localizations.as_ref())
            .map(LinuxDesktopLocalizations::new)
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
        // The identifier names the product, not an executable, and every
        // format derives identity from it, so a bundle without one cannot be
        // built at all.
        if bundle_settings
            .identifier
            .as_deref()
            .is_none_or(str::is_empty)
        {
            anyhow::bail!(
                "Package '{}' has no bundle identifier; set a nonempty `identifier` in \
                 `[package.metadata.bundle]`",
                package.name,
            );
        }
        // The manifest's executable tables, the CLI target flags, or the
        // package's sole binary decide which executables ship in the bundle.
        // Every selected executable is an equal peer: neither declaration
        // order nor CLI argument order carries any meaning.
        let workspace_dir = Settings::get_workspace_dir(current_dir.clone());
        // With multiple targets the per-target binaries are combined into a
        // universal binary living under its own `universal` directory.
        let target_dir_name = match targets.as_slice() {
            [] => None,
            [(triple, _)] => Some(triple.as_str()),
            _ => Some("universal"),
        };
        let target_dir = Settings::target_dir(&workspace_dir, target_dir_name, &profile);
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
        let selection = Settings::select_targets(package, &bundle_settings, cli)?;
        if cli.binary_path.is_some() && selection.len() != 1 {
            let names = selection
                .iter()
                .map(|(name, _kind)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            anyhow::bail!(
                "`--binary-path` supplies one prebuilt executable, but {} executables are \
                 selected for this bundle: {names}.  Bundle a single executable at a time \
                 (for example with `--bin <name>`) or drop `--binary-path`.",
                selection.len(),
            );
        }
        let prebuilt_binary = cli.binary_path.is_some();
        let prebuilt_path = if let Some(path) = &cli.binary_path {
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
            Some(path)
        } else {
            None
        };

        // Every selected executable, in deterministic target-name order.
        // Each carries its own target kind, source path, output path and
        // universal-binary inputs; none of them is special.
        let mut executables = Vec::<Executable>::with_capacity(selection.len());
        let mut outputs = BTreeSet::<PathBuf>::new();
        for (name, kind) in selection {
            let table = bundle_settings
                .executables
                .as_ref()
                .and_then(|tables| tables.get(&name));
            let target = package
                .targets
                .iter()
                .find(|target| target.name == name && target.kind.contains(&kind.target_kind()))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Package '{}' has no `{}` target named `{name}`; check the `kind` of \
                         `[package.metadata.bundle.executables.{name}]` or the name passed to \
                         `--bin`/`--example`",
                        package.name,
                        kind.as_str(),
                    )
                })?;
            let file_name = format!("{name}{binary_extension}");
            let output_dir = |target_dir: &Path| {
                if kind == ExecutableKind::Example {
                    target_dir.join("examples")
                } else {
                    target_dir.to_path_buf()
                }
            };
            let (path, universal_input_paths) = if let Some(prebuilt_path) = &prebuilt_path {
                (prebuilt_path.clone(), Vec::new())
            } else {
                let path = output_dir(&target_dir).join(&file_name);
                if !outputs.insert(path.clone()) {
                    anyhow::bail!(
                        "Two selected executables would write the same output file \
                         `{}`; rename one of the targets",
                        path.display(),
                    );
                }
                let inputs = if targets.len() > 1 {
                    targets
                        .iter()
                        .map(|(triple, _)| {
                            let triple_dir =
                                Settings::target_dir(&workspace_dir, Some(triple), &profile);
                            output_dir(&triple_dir).join(&file_name)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                (path, inputs)
            };
            executables.push(Executable {
                name: name.clone(),
                kind,
                file_name,
                path,
                source_path: Some(target.src_path.as_std_path().to_path_buf()),
                universal_input_paths,
                gui: table.and_then(|table| table.gui).unwrap_or(false),
                desktop_shortcut: table
                    .and_then(|table| table.desktop_shortcut)
                    .unwrap_or(false),
                display_name: table.and_then(|table| table.name.clone()),
                description: table.and_then(|table| table.short_description.clone()),
                category: table.and_then(|table| table.category),
                icon: table.and_then(|table| table.icon.clone()),
                linux: table.and_then(|table| table.linux.clone()),
            });
        }
        let settings = Settings {
            package: package.clone(),
            package_type,
            targets,
            features,
            profile,
            all_features,
            no_default_features,
            prebuilt_binary,
            project_out_directory: target_dir,
            executables,
            bundle_settings,
            rustc_info_path,
            rustc_info_preexisting,
        };
        // An impossible format/selection combination fails here, before any
        // compiler runs or any file is copied.
        super::validate_format_selection(&settings, &package_types)?;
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
    fn target_dir(
        project_root_dir: &Path,
        target_dir_name: Option<&str>,
        profile: &str,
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

    /// Resolves the executables this bundle ships as a deterministic set of
    /// (target name, target kind) pairs.
    ///
    /// The manifest's `executables.<name>` tables win when they exist;
    /// otherwise the package's sole binary is selected implicitly.  The CLI
    /// flags `--bin` (repeatable) and `--example` override the manifest, but
    /// never make one member of the selection primary.
    fn select_targets(
        package: &Package,
        bundle_settings: &BundleSettings,
        cli: &crate::Cli,
    ) -> crate::Result<Vec<(String, ExecutableKind)>> {
        let is_bin = |name: &str| {
            package
                .targets
                .iter()
                .any(|target| target.name == name && target.kind.contains(&TargetKind::Bin))
        };
        let is_example = |name: &str| {
            package
                .targets
                .iter()
                .any(|target| target.name == name && target.kind.contains(&TargetKind::Example))
        };

        let mut selection = BTreeSet::<(String, ExecutableKind)>::new();
        if !cli.bin.is_empty() {
            // Repeated `--bin` selects exactly that set of binary targets;
            // repeating a name changes nothing, and the order of the flags
            // carries no meaning.
            for name in &cli.bin {
                if !is_bin(name) {
                    anyhow::bail!(
                        "`--bin {name}` does not name a binary target of package '{}'",
                        package.name,
                    );
                }
                selection.insert((name.clone(), ExecutableKind::Bin));
            }
        } else if let Some(name) = cli.example.as_deref() {
            if !is_example(name) {
                anyhow::bail!(
                    "`--example {name}` does not name an example target of package '{}'",
                    package.name,
                );
            }
            selection.insert((name.to_string(), ExecutableKind::Example));
        } else if bundle_settings
            .executables
            .as_ref()
            .is_some_and(|tables| !tables.is_empty())
        {
            let tables = bundle_settings
                .executables
                .as_ref()
                .expect("checked just above");
            for (name, table) in tables {
                let known = match table.kind {
                    ExecutableKind::Bin => is_bin(name),
                    ExecutableKind::Example => is_example(name),
                };
                if !known {
                    anyhow::bail!(
                        "`[package.metadata.bundle.executables.{name}]` does not match a `{}` \
                         target of package '{}'",
                        table.kind.as_str(),
                        package.name,
                    );
                }
                selection.insert((name.clone(), table.kind));
            }
        } else {
            let binaries = package
                .targets
                .iter()
                .filter(|target| target.kind.contains(&TargetKind::Bin))
                .map(|target| target.name.as_str())
                .collect::<Vec<_>>();
            match binaries.as_slice() {
                [only] => {
                    selection.insert((only.to_string(), ExecutableKind::Bin));
                }
                [] => anyhow::bail!(
                    "Package '{}' has no binary target to bundle; add a `[[bin]]` target or \
                     list the executables in `[package.metadata.bundle.executables.<name>]`",
                    package.name,
                ),
                several => anyhow::bail!(
                    "Package '{}' has {} binary targets ({}) and no \
                     `[package.metadata.bundle.executables.<name>]` tables; list the \
                     executables that should ship",
                    package.name,
                    several.len(),
                    several.join(", "),
                ),
            }
        }
        Ok(selection.into_iter().collect())
    }

    fn bundle_settings_of_package(package: &Package) -> crate::Result<BundleSettings> {
        let bundle_settings = if let Some(bundle) = package.metadata.get("bundle") {
            serde_json::from_value::<BundleSettings>(bundle.clone()).with_context(|| {
                format!(
                    "Invalid `[package.metadata.bundle]` table of package '{}'",
                    package.name
                )
            })?
        } else {
            print_warning(&format!(
                "No [package.metadata.bundle] section in package \"{}\"",
                package.name
            ))?;
            BundleSettings::default()
        };
        bundle_settings.validate()?;
        Ok(bundle_settings)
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

    /// The only selected executable.
    ///
    /// Backends with a genuine single-target requirement (the iOS/Android
    /// bundles and the bare Windows executable) use this; it fails for any
    /// other selection size instead of silently picking one.
    pub fn single_executable(&self) -> crate::Result<&Executable> {
        match self.executables.as_slice() {
            [only] => Ok(only),
            _ => anyhow::bail!(
                "this format packages exactly one executable, but {} are selected for this \
                 bundle: {}",
                self.executables.len(),
                self.executable_names().join(", "),
            ),
        }
    }

    /// The target names of the selected executables, in the deterministic
    /// order they are stored in.
    pub fn executable_names(&self) -> Vec<&str> {
        self.executables
            .iter()
            .map(|executable| executable.name())
            .collect()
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

    /// The executables shipped in this bundle, in deterministic target-name
    /// order.  No member has any special status.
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
    pub fn services(&self) -> Option<&BTreeMap<String, ServiceSettings>> {
        self.bundle_settings.services.as_ref()
    }

    /// The file name (including `.exe` for Windows package types) of the
    /// selected executable that hosts `service`.
    ///
    /// `binary` is required and must name a selected executable; there is no
    /// fallback to another executable.
    pub fn service_executable(&self, service: &ServiceSettings) -> crate::Result<String> {
        let binary = service.binary.as_str();
        self.executables
            .iter()
            .find(|candidate| candidate.name() == binary || candidate.file_name() == binary)
            .map(|candidate| candidate.file_name().to_string())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "The service binary `{binary}` is not one of the executables selected for \
                     this bundle ({}); add a `[package.metadata.bundle.executables.{binary}]` \
                     table or select it with `--bin {binary}`",
                    self.executable_names().join(", "),
                )
            })
    }

    pub fn features(&self) -> Option<&str> {
        match self.features {
            Some(ref features) => Some(features.as_str()),
            None => None,
        }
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

    /// The Cargo package name.  Windows Installer artifacts identify the
    /// product by [`Settings::bundle_name`], which falls back to this;
    /// neither depends on a per-executable display name.
    pub fn package_name(&self) -> &str {
        self.package.name.as_str()
    }

    pub fn bundle_name(&self) -> &str {
        self.bundle_settings
            .name
            .as_ref()
            .unwrap_or(&self.package.name)
    }

    /// The product identifier.  It is required, so it never depends on a
    /// selected executable.
    pub fn bundle_identifier(&self) -> &str {
        self.bundle_settings
            .identifier
            .as_deref()
            .expect("a nonempty bundle identifier is required when settings are read")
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

    /// Extra `Depends:` entries from `[package.metadata.bundle.deb]`.
    pub fn debian_dependencies(&self) -> &[String] {
        self.bundle_settings
            .deb
            .as_ref()
            .and_then(|deb| deb.depends.as_deref())
            .unwrap_or_default()
    }

    /// Path to an AppStream metainfo XML to bundle in the AppImage.
    pub fn appimage_metainfo_path(&self) -> Option<&str> {
        self.bundle_settings
            .appimage
            .as_ref()
            .and_then(|appimage| appimage.metainfo_path.as_deref())
    }

    /// SquashFS compression codec: `"gzip"` (default), `"lz4"`, `"lzo"`, or `"none"`.
    pub fn appimage_compression(&self) -> Option<&str> {
        self.bundle_settings
            .appimage
            .as_ref()
            .and_then(|appimage| appimage.compression.as_deref())
    }

    /// The `entrypoint` configured in `[package.metadata.bundle.appimage]`,
    /// which names the executable `AppRun` points at when inference cannot
    /// decide (see [`crate::bundle::entry_point`]).
    pub fn appimage_entrypoint(&self) -> Option<&str> {
        self.bundle_settings
            .appimage
            .as_ref()
            .and_then(|appimage| appimage.entrypoint.as_deref())
    }

    pub fn macos_frameworks(&self) -> &[String] {
        self.bundle_settings
            .macos
            .as_ref()
            .and_then(|macos| macos.frameworks.as_deref())
            .unwrap_or_default()
    }

    pub fn macos_plugins(&self) -> &[String] {
        self.bundle_settings
            .macos
            .as_ref()
            .and_then(|macos| macos.plugins.as_deref())
            .unwrap_or_default()
    }

    pub fn macos_minimum_system_version(&self) -> Option<&str> {
        self.bundle_settings
            .macos
            .as_ref()
            .and_then(|macos| macos.minimum_system_version.as_deref())
    }

    pub fn macos_url_schemes(&self) -> &[String] {
        self.bundle_settings
            .macos
            .as_ref()
            .and_then(|macos| macos.url_schemes.as_deref())
            .unwrap_or_default()
    }

    /// Returns an iterator over the plist files for this bundle
    pub fn macos_info_plist_exts(&self) -> ResourcePaths<'_> {
        ResourcePaths::new(
            self.bundle_settings
                .macos
                .as_ref()
                .and_then(|macos| macos.info_plist_exts.as_deref())
                .unwrap_or_default(),
            false,
        )
    }

    /// macOS localizations as an [`OsxLocalizations`] wrapper.
    ///
    /// Writes `*.lproj/InfoPlist.strings` under the Resources directory.
    pub fn macos_localizations(&self) -> Option<OsxLocalizations<'_>> {
        self.bundle_settings
            .macos
            .as_ref()
            .and_then(|macos| macos.localizations.as_ref())
            .map(OsxLocalizations::new)
    }

    /// An SVG that becomes the Finder window background of the DMG. It must
    /// contain elements with ids `app` and `applications`, whose centers
    /// become the icon positions.
    #[cfg(unix)]
    pub fn macos_dmg_background(&self) -> Option<&Path> {
        self.bundle_settings
            .macos
            .as_ref()
            .and_then(|macos| macos.dmg_background.as_deref())
    }

    /// The `entrypoint` configured in `[package.metadata.bundle.macos]`,
    /// which names the executable a `.app` launches when inference cannot
    /// decide (see [`crate::bundle::entry_point`]).
    pub fn macos_entrypoint(&self) -> Option<&str> {
        self.bundle_settings
            .macos
            .as_ref()
            .and_then(|macos| macos.entrypoint.as_deref())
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
        self.apple_signing()
            .and_then(|signing| signing.p12.as_deref())
    }

    /// Environment variable containing the Apple PKCS#12 certificate password.
    pub fn apple_signing_password_env(&self) -> Option<&str> {
        self.apple_signing()
            .and_then(|signing| signing.password_env.as_deref())
    }

    /// Optional RFC 3161 timestamp service URL for Apple code signatures.
    pub fn apple_signing_timestamp_url(&self) -> Option<&str> {
        self.apple_signing()
            .and_then(|signing| signing.timestamp_url.as_deref())
    }

    /// Entitlements plist embedded in Apple code signatures.
    pub fn apple_signing_entitlements(&self) -> Option<&Path> {
        self.apple_signing()
            .and_then(|signing| signing.entitlements.as_deref())
    }

    /// Whether to enable the hardened runtime during Apple code signing.
    pub fn apple_signing_hardened_runtime(&self) -> bool {
        self.apple_signing()
            .and_then(|signing| signing.hardened_runtime)
            .unwrap_or(false)
    }

    /// Provisioning profile embedded in macOS and iOS bundles before signing.
    pub fn apple_signing_provisioning_profile(&self) -> Option<&Path> {
        self.apple_signing()
            .and_then(|signing| signing.provisioning_profile.as_deref())
    }

    /// The `[package.metadata.bundle.apple_signing]` table.
    pub fn apple_signing(&self) -> Option<&AppleSigningSettings> {
        self.bundle_settings.apple_signing.as_ref()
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
    use super::*;
    use crate::bundle::localization::DesktopKeywords;
    use clap::Parser;
    use std::path::Path;

    /// Writes a standalone package carrying the given binary and example
    /// targets, plus `bundle` as its `[package.metadata.bundle]` table.
    fn write_package(dir: &Path, bins: &[&str], examples: &[&str], bundle: &str) {
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut manifest = String::from(
            "[package]\nname = \"peer\"\nversion = \"1.2.3\"\nedition = \"2021\"\n\n[workspace]\n",
        );
        if bins.is_empty() && examples.is_empty() {
            // No explicit target: cargo discovers the sole binary itself.
            std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        }
        for name in bins {
            let relative = format!("src/bin/{name}.rs");
            std::fs::create_dir_all(dir.join("src/bin")).unwrap();
            std::fs::write(dir.join(&relative), "fn main() {}\n").unwrap();
            manifest += &format!("\n[[bin]]\nname = \"{name}\"\npath = \"{relative}\"\n");
        }
        for name in examples {
            let relative = format!("examples/{name}.rs");
            std::fs::create_dir_all(dir.join("examples")).unwrap();
            std::fs::write(dir.join(&relative), "fn main() {}\n").unwrap();
            manifest += &format!("\n[[example]]\nname = \"{name}\"\npath = \"{relative}\"\n");
        }
        manifest += bundle;
        std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    }

    /// Reads the settings of the package in `dir`, as `cargo bundle` would
    /// with `--format deb` plus `args`.
    fn settings_in(dir: &Path, args: &[&str]) -> crate::Result<Settings> {
        let mut cli_args = vec!["cargo-bundle", "--format", "deb"];
        cli_args.extend_from_slice(args);
        let cli = crate::Cli::try_parse_from(&cli_args)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        Settings::new(dir.to_path_buf(), &cli)
    }

    /// A throwaway package with `bins`/`examples` targets and the given
    /// bundle table, plus the settings read from it.
    fn bundled(
        bins: &[&str],
        examples: &[&str],
        bundle: &str,
        args: &[&str],
    ) -> crate::Result<(tempfile::TempDir, Settings)> {
        let dir = tempfile::tempdir()?;
        write_package(dir.path(), bins, examples, bundle);
        let settings = settings_in(dir.path(), args)?;
        Ok((dir, settings))
    }

    /// A `[package.metadata.bundle]` table with the required identifier.
    fn bundle_table(tables: &str) -> String {
        format!("\n[package.metadata.bundle]\nidentifier = \"com.example.peer\"\n{tables}")
    }

    /// The full chain of an error, including its contexts.
    fn chain(error: &anyhow::Error) -> String {
        format!("{error:#}")
    }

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

    /// Every executable is a peer that defaults to a non-GUI application,
    /// including the first one in the manifest.
    #[test]
    fn every_executable_defaults_to_non_gui() {
        let (_dir, settings) = bundled(
            &["peer-one", "peer-two", "peer-three"],
            &[],
            &bundle_table(
                "[package.metadata.bundle.executables.peer-one]\n\
                 [package.metadata.bundle.executables.peer-two]\n\
                 [package.metadata.bundle.executables.peer-three]\n",
            ),
            &[],
        )
        .unwrap();

        assert_eq!(
            settings.executable_names(),
            ["peer-one", "peer-three", "peer-two"],
            "executables are stored in deterministic target-name order"
        );
        for executable in settings.executables() {
            assert!(
                !executable.is_gui(),
                "{} must default to gui = false",
                executable.name()
            );
            assert!(!executable.desktop_shortcut());
        }
        assert!(settings.gui_executables().is_empty());
    }

    /// Neither the order the manifest declares the executable tables in nor
    /// the order the CLI flags name the targets changes selection, GUI
    /// status or metadata.
    #[test]
    fn declaration_and_cli_order_do_not_change_the_selection() {
        let forward = bundled(
            &["peer-one", "peer-two", "peer-three"],
            &[],
            &bundle_table(
                "[package.metadata.bundle.executables.peer-one]\ngui = true\n\
                 [package.metadata.bundle.executables.peer-two]\n\
                 [package.metadata.bundle.executables.peer-three]\n",
            ),
            &[],
        )
        .unwrap()
        .1;
        let reversed = bundled(
            &["peer-three", "peer-two", "peer-one"],
            &[],
            &bundle_table(
                "[package.metadata.bundle.executables.peer-three]\n\
                 [package.metadata.bundle.executables.peer-two]\n\
                 [package.metadata.bundle.executables.peer-one]\ngui = true\n",
            ),
            &[],
        )
        .unwrap()
        .1;

        assert_eq!(forward.executable_names(), reversed.executable_names());
        for (left, right) in forward.executables().iter().zip(reversed.executables()) {
            assert_eq!(left.name(), right.name());
            assert_eq!(left.is_gui(), right.is_gui());
            assert_eq!(left.display_name(), right.display_name());
        }
        assert_eq!(forward.gui_executables().len(), 1);
        assert_eq!(forward.gui_executables()[0].name(), "peer-one");

        // Repeating a `--bin` value or reordering the flags changes nothing.
        let bundle = bundle_table(
            "[package.metadata.bundle.executables.peer-one]\ngui = true\n\
             [package.metadata.bundle.executables.peer-two]\n",
        );
        let first = bundled(
            &["peer-one", "peer-two"],
            &[],
            &bundle,
            &[
                "--bin", "peer-two", "--bin", "peer-one", "--bin", "peer-two",
            ],
        )
        .unwrap()
        .1;
        let second = bundled(
            &["peer-one", "peer-two"],
            &[],
            &bundle,
            &["--bin", "peer-one", "--bin", "peer-two"],
        )
        .unwrap()
        .1;
        assert_eq!(first.executable_names(), ["peer-one", "peer-two"]);
        assert_eq!(first.executable_names(), second.executable_names());
        assert_eq!(first.gui_executables().len(), 1);
        assert_eq!(
            first.gui_executables().len(),
            second.gui_executables().len()
        );
    }

    /// An empty executable table ships that binary with defaults.
    #[test]
    fn an_empty_executable_table_ships_a_non_gui_binary() {
        let (_dir, settings) = bundled(
            &["acme-cli"],
            &[],
            &bundle_table("[package.metadata.bundle.executables.acme-cli]\n"),
            &[],
        )
        .unwrap();

        assert_eq!(settings.executable_names(), ["acme-cli"]);
        assert!(!settings.executables()[0].is_gui());
        assert!(settings.executables()[0].display_name().is_none());
    }

    /// A package with exactly one binary selects it implicitly; a package
    /// with several binaries and no executable tables must say so.
    #[test]
    fn implicit_selection_needs_a_sole_binary() {
        let (_dir, settings) = bundled(
            &[],
            &[],
            "\n[package.metadata.bundle]\nidentifier = \"com.example.solo\"\n",
            &[],
        )
        .unwrap();
        assert_eq!(settings.executable_names(), ["peer"]);
        assert!(!settings.executables()[0].is_gui());

        let error = bundled(
            &["one", "two"],
            &[],
            "\n[package.metadata.bundle]\nidentifier = \"com.example.multi\"\n",
            &[],
        )
        .unwrap_err();
        let message = chain(&error);
        assert!(message.contains("executables"), "{message}");
        assert!(message.contains("one, two"), "{message}");
    }

    /// The clean-sheet schema rejects every key of the old primary-
    /// executable model, and rejects bundle-wide keys inside an executable
    /// table.
    #[test]
    fn old_manifest_keys_are_rejected() {
        let cases = [
            ("main = \"app\"", "main"),
            ("bins = [\"app\"]", "bins"),
            ("[bin.app]\ngui = true", "bin"),
            ("[example.demo]", "example"),
            ("gui = true", "gui"),
            ("desktop_shortcut = true", "desktop_shortcut"),
            ("[osx]\nframeworks = []", "osx"),
            ("deb_depends = [\"libssl3\"]", "deb_depends"),
            (
                "appimage_metainfo_path = \"a.xml\"",
                "appimage_metainfo_path",
            ),
            ("appimage_compression = \"lz4\"", "appimage_compression"),
            ("apple_signing_p12 = \"a.p12\"", "apple_signing_p12"),
            (
                "apple_provisioning_profile = \"a.profile\"",
                "apple_provisioning_profile",
            ),
            ("[linux]\nmime_types = []", "linux"),
            // Bundle-wide keys inside a per-executable launcher table.
            ("[executables.app]\nresources = [\"x\"]", "resources"),
            ("[executables.app]\nservices.x.binary = \"app\"", "services"),
            ("[executables.app.executables.other]", "executables"),
            ("[executables.app.msi]\nelevate = false", "msi"),
        ];
        for (manifest, expected) in cases {
            let error = toml::from_str::<BundleSettings>(manifest).unwrap_err();
            let message = error.to_string();
            assert!(message.contains(expected), "{manifest}: {message}");
        }

        // The new tables parse.
        let bundle: BundleSettings = toml::from_str(
            "[macos]\nframeworks = [\"WebKit.framework\"]\n\
             [deb]\ndepends = [\"libssl3\"]\n\
             [appimage]\nmetainfo_path = \"a.xml\"\n\
             [apple_signing]\np12 = \"a.p12\"\n",
        )
        .unwrap();
        assert_eq!(
            bundle.macos.unwrap().frameworks,
            Some(vec!["WebKit.framework".into()])
        );
        assert_eq!(bundle.deb.unwrap().depends, Some(vec!["libssl3".into()]));
    }

    /// `kind = "example"` selects a Cargo example target and resolves its
    /// output into the examples directory.
    #[test]
    fn example_targets_use_the_examples_output_directory() {
        let (_dir, settings) = bundled(
            &["peer"],
            &["demo"],
            &bundle_table(
                "[package.metadata.bundle.executables.peer]\n\
                 [package.metadata.bundle.executables.demo]\nkind = \"example\"\n",
            ),
            &[],
        )
        .unwrap();

        let by_name = |name: &str| {
            settings
                .executables()
                .iter()
                .find(|executable| executable.name() == name)
                .unwrap()
        };
        let demo = by_name("demo");
        assert_eq!(demo.kind(), ExecutableKind::Example);
        assert!(demo.path().ends_with("examples/demo"), "{:?}", demo.path());
        let peer = by_name("peer");
        assert_eq!(peer.kind(), ExecutableKind::Bin);
        assert!(
            !peer.path().to_string_lossy().contains("examples"),
            "{:?}",
            peer.path()
        );

        // A `kind` that matches no target fails while settings are read.
        let error = bundled(
            &["peer"],
            &[],
            &bundle_table("[package.metadata.bundle.executables.peer]\nkind = \"example\"\n"),
            &[],
        )
        .unwrap_err();
        let message = chain(&error);
        assert!(message.contains("`example` target"), "{message}");
    }

    /// A bundle identifier is required and is never derived from an
    /// executable.
    #[test]
    fn a_bundle_identifier_is_required() {
        let error = bundled(
            &[],
            &[],
            "\n[package.metadata.bundle]\nname = \"Anonymous\"\n",
            &[],
        )
        .unwrap_err();
        let message = chain(&error);
        assert!(message.contains("identifier"), "{message}");
    }

    /// Services always name an explicit host executable from the selection.
    #[test]
    fn services_name_a_selected_host_executable() {
        // `binary` is required.
        let error = toml::from_str::<BundleSettings>("[services.acmed]").unwrap_err();
        assert!(error.to_string().contains("binary"), "{error}");

        // An unknown host fails while the settings are read.
        let error = bundled(
            &["host"],
            &[],
            &bundle_table(
                "[package.metadata.bundle.executables.host]\n\
                 [package.metadata.bundle.services.acmed]\nbinary = \"ghost\"\n",
            ),
            &[],
        )
        .unwrap_err();
        let message = chain(&error);
        assert!(message.contains("services.acmed"), "{message}");
        assert!(message.contains("ghost"), "{message}");

        // A host that is not part of the selection fails as well.
        let error = bundled(
            &["host", "daemon"],
            &[],
            &bundle_table(
                "[package.metadata.bundle.executables.host]\n\
                 [package.metadata.bundle.executables.daemon]\n\
                 [package.metadata.bundle.services.acmed]\nbinary = \"daemon\"\n",
            ),
            &["--bin", "host"],
        )
        .unwrap_err();
        let message = chain(&error);
        assert!(message.contains("services.acmed"), "{message}");
        assert!(message.contains("daemon"), "{message}");
    }

    /// `desktop_shortcut` is opt-in per GUI executable and rejected on a
    /// non-GUI one.
    #[test]
    fn desktop_shortcut_requires_gui() {
        let bundle: BundleSettings =
            toml::from_str("[executables.cli]\ndesktop_shortcut = true").unwrap();
        let error = bundle.validate().unwrap_err();
        assert!(error.to_string().contains("desktop_shortcut"), "{error}");

        let bundle: BundleSettings =
            toml::from_str("[executables.tool]\ngui = true\ndesktop_shortcut = true").unwrap();
        assert!(bundle.validate().is_ok());

        let error = bundled(
            &["cli"],
            &[],
            &bundle_table("[package.metadata.bundle.executables.cli]\ndesktop_shortcut = true\n"),
            &[],
        )
        .unwrap_err();
        let message = chain(&error);
        assert!(message.contains("desktop_shortcut"), "{message}");
        assert!(message.contains("gui = true"), "{message}");
    }

    /// A prebuilt path stands in for exactly one executable.
    #[test]
    fn binary_path_needs_a_single_selected_executable() {
        let dir = tempfile::tempdir().unwrap();
        write_package(
            dir.path(),
            &["one", "two"],
            &[],
            &bundle_table(
                "[package.metadata.bundle.executables.one]\n\
                 [package.metadata.bundle.executables.two]\n",
            ),
        );
        let cli = crate::Cli::try_parse_from([
            "cargo-bundle",
            "--format",
            "deb",
            "--binary-path",
            "prebuilt",
        ])
        .unwrap();
        let error = Settings::new(dir.path().to_path_buf(), &cli).unwrap_err();
        let message = chain(&error);
        assert!(message.contains("--binary-path"), "{message}");
        assert!(message.contains("one"), "{message}");
        assert!(message.contains("two"), "{message}");
    }

    #[test]
    fn platform_tables_are_typed() {
        let bundle: BundleSettings = toml::from_str(
            r#"
                name = "Cross-platform name"
                identifier = "com.example.shared"
                resources = ["shared"]

                [macos]
                frameworks = ["WebKit.framework"]
            "#,
        )
        .unwrap();

        assert_eq!(bundle.name.as_deref(), Some("Cross-platform name"));
        assert_eq!(
            bundle.macos.unwrap().frameworks,
            Some(vec!["WebKit.framework".into()])
        );
        assert!(toml::from_str::<BundleSettings>("frameworks = [\"WebKit.framework\"]").is_err());
        assert!(
            toml::from_str::<BundleSettings>("macos_frameworks = [\"WebKit.framework\"]").is_err()
        );
        assert!(
            toml::from_str::<BundleSettings>("osx_frameworks = [\"WebKit.framework\"]").is_err()
        );
    }

    #[test]
    fn parses_signing_configuration() {
        let bundle: BundleSettings = toml::from_str(
            r#"
                [apple_signing]
                p12 = "certs/apple.p12"
                password_env = "APPLE_SIGNING_PASSWORD"
                provisioning_profile = "profiles/app.profile"

                [windows_signing]
                certificate_path = "certs/windows.p12"
                certificate_password_env = "WINDOWS_SIGNING_PASSWORD"

                [linux_signing]
                identity_token_env = "SIGSTORE_ID_TOKEN"
            "#,
        )
        .unwrap();

        let apple = bundle.apple_signing.unwrap();
        assert_eq!(apple.p12, Some(PathBuf::from("certs/apple.p12")));
        assert_eq!(
            apple.password_env.as_deref(),
            Some("APPLE_SIGNING_PASSWORD")
        );
        assert_eq!(
            apple.provisioning_profile,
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
    fn macos_localizations_parses_from_toml() {
        let toml_str = r#"
            [macos.localizations.fr]
            CFBundleDisplayName = "Mon Application"

            [macos.localizations.de]
            CFBundleDisplayName = "Meine Anwendung"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        let locs = bundle.macos.unwrap().localizations.unwrap();
        assert_eq!(locs["fr"]["CFBundleDisplayName"], "Mon Application");
        assert_eq!(locs["de"]["CFBundleDisplayName"], "Meine Anwendung");
    }

    #[test]
    fn linux_localizations_parses_per_executable() {
        let toml_str = r#"
            [executables.app.linux.localizations.fr]
            Name = "Mon App"
            Comment = "Une description"
            GenericName = "Utilitaire"
            Keywords = ["outil", "utilitaire"]

            [executables.app.linux.localizations.de]
            Name = "Meine App"
            Comment = "Eine Beschreibung"
            Keywords = "werkzeug;dienstprogramm"

            [executables.app.linux.localizations.pt_BR]
            Name = "Meu App"
            Comment = "Uma descrição"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        let executables = bundle.executables.unwrap();
        let locs = executables["app"]
            .linux
            .as_ref()
            .unwrap()
            .localizations
            .as_ref()
            .unwrap();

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

            [appimage]
            metainfo_path = "assets/metainfo.xml"
            compression = "lz4"

            [executables.myapp]
            gui = true

            [executables.myapp.linux]
            startup_wm_class = "myapp"

            [executables.myapp.linux.desktop_actions.new-window]
            Name = "New Window"
            Exec = "myapp --new-window"

            [executables.myapp.linux.desktop_actions.new-window.NameLocalized]
            fr = "Nouvelle fenetre"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        assert_eq!(
            bundle.appimage.as_ref().unwrap().metainfo_path.as_deref(),
            Some("assets/metainfo.xml")
        );
        assert_eq!(
            bundle.appimage.as_ref().unwrap().compression.as_deref(),
            Some("lz4")
        );

        let executable = &bundle.executables.unwrap()["myapp"];
        assert_eq!(executable.gui, Some(true));
        let linux = executable.linux.as_ref().unwrap();
        assert_eq!(linux.startup_wm_class.as_deref(), Some("myapp"));

        let actions = linux.desktop_actions.as_ref().unwrap();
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
    fn parse_executable_tables() {
        let toml_str = r#"
            identifier = "com.example.multibin"

            [executables.multibin]
            gui = true
            name = "MultiBin"

            [executables.multibin-tool]
            gui = true
            desktop_shortcut = true
            name = "MultiBin Tool"
            short_description = "The MultiBin tool"

            [executables.multibin-helper]

            [executables.demo]
            kind = "example"
        "#;
        let bundle: BundleSettings = toml::from_str(toml_str).unwrap();
        let executables = bundle.executables.unwrap();

        let tool = &executables["multibin-tool"];
        assert_eq!(tool.kind, ExecutableKind::Bin);
        assert_eq!(tool.gui, Some(true));
        assert_eq!(tool.desktop_shortcut, Some(true));
        assert_eq!(tool.name.as_deref(), Some("MultiBin Tool"));
        assert_eq!(tool.short_description.as_deref(), Some("The MultiBin tool"));

        // An empty table ships the binary without a launcher.
        assert!(executables.contains_key("multibin-helper"));
        assert_eq!(executables["multibin-helper"].gui, None);

        assert_eq!(executables["demo"].kind, ExecutableKind::Example);

        // `gui` and `desktop_shortcut` are not bundle-wide settings.
        assert!(toml::from_str::<BundleSettings>("gui = true").is_err());
    }

    #[test]
    fn parse_services() {
        let toml_str = r#"
            identifier = "com.example.acme"

            [executables.acme]

            [executables.acmed]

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
        assert_eq!(service.binary, "acmed");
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
