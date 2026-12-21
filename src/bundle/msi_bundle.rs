use super::common;
use super::settings::{Executable, ServiceSettings, Settings};
use super::signing;
use anyhow::Context;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

type Package = msi::Package<fs::File>;

// Don't add more files to a cabinet folder that already has this many bytes:
const CABINET_FOLDER_SIZE_LIMIT: u64 = 0x8000;
// The maximum number of resource files we'll put in one cabinet:
const CABINET_MAX_FILES: usize = 1000;
// The maximum number of data bytes we'll put in one cabinet:
const CABINET_MAX_SIZE: u64 = 0x1000_0000;

// File table attribute indicating that a file is "vital":
const FILE_ATTR_VITAL: u16 = 0x200;

// The name of the installer package's sole Feature:
const MAIN_FEATURE_NAME: &str = "MainFeature";

// A v4 UUID that was generated specifically for cargo-bundle, to be used as a
// namespace for generating v5 UUIDs from bundle identifier strings.
const UUID_NAMESPACE: [u8; 16] = [
    0xfd, 0x85, 0x95, 0xa8, 0x17, 0xa3, 0x47, 0x4e, 0xa6, 0x16, 0x76, 0x14, 0x8d, 0xfa, 0x0c, 0x7b,
];

// Info about a resource file (including the main executable) in the bundle.
struct ResourceInfo {
    // The path to the existing file that will be bundled as a resource.
    source_path: PathBuf,
    // Relative path from the install dir where this will be installed.
    dest_path: PathBuf,
    // The name of this resource file in the filesystem.
    filename: String,
    // The primary key of this file in the `File` database table.  File names
    // are not always valid identifiers (they may start with a digit or
    // contain `-`), so the key is a sanitized copy while `FileName` keeps the
    // real name.  Cabinet entries are named after this key.
    file_key: String,
    // The size of this resource file, in bytes.
    size: u64,
    // The version to write to the `File` table, if this is a program binary.
    version: Option<String>,
    // The database key for the Component that this resource is part of.
    component_key: String,
}

// Info about a directory that needs to be created during installation.
struct DirectoryInfo {
    // The database key for this directory.
    key: String,
    // The database key for this directory's parent.
    parent_key: String,
    // The name of this directory in the filesystem.
    name: String,
    // List of files in this directory, not counting subdirectories.
    files: Vec<String>,
}

// Info about a CAB archive within the installer package.
struct CabinetInfo {
    // The stream name for this cabinet.
    name: String,
    // The resource files that are in this cabinet.
    resources: Vec<ResourceInfo>,
}

// Info about a component that exists only to give one bundled executable its
// own key path.  A component must be the key path of the executable that
// hosts a Windows service, and several executables can share a directory.
struct ExtraComponentInfo {
    // The database key for the Component.
    key: String,
    // The database key of the directory the component belongs to.
    directory_key: String,
    // The file name of the component's key path, as its `File` table key.
    key_path: String,
}

// A Windows service, bound to the component whose key path is the executable
// that hosts it.
struct ServiceBinding {
    // The local `[package.metadata.bundle.services.<key>]` key.
    key: String,
    // The primary key of the `ServiceInstall` and `ServiceControl` rows.
    id: String,
    // The service configuration from the bundle manifest.
    service: ServiceSettings,
    // The database key of the component hosting the service executable.
    component: String,
}

pub fn bundle_project(settings: &Settings) -> crate::Result<Vec<PathBuf>> {
    common::print_warning("MSI bundle support is still experimental.")?;

    let msi_name = format!("{}.msi", settings.bundle_name());
    common::print_bundling(&msi_name)?;
    let base_dir = settings.project_out_directory().join("bundle/msi");
    let msi_path = base_dir.join(&msi_name);
    let mut package =
        new_empty_package(&msi_path).with_context(|| "Failed to initialize MSI package")?;

    // Generate package metadata:
    let guid = generate_package_guid(settings);
    set_summary_info(&mut package, guid, settings);
    create_property_table(&mut package, guid, settings)
        .with_context(|| "Failed to generate Property table")?;
    create_upgrade_table(&mut package, settings)
        .with_context(|| "Failed to generate Upgrade table")?;

    // Copy resource files into package:
    let mut resources = collect_resource_info(settings)
        .with_context(|| "Failed to collect resource file information")?;
    let directories = collect_directory_info(settings, &mut resources)
        .with_context(|| "Failed to collect resource directory information")?;
    let bindings = collect_component_bindings(settings, &mut resources, &directories)
        .with_context(|| "Failed to assign components to executables and services")?;
    let gui_executables = settings.gui_executables();
    let cabinets = divide_resources_into_cabinets(resources);
    generate_resource_cabinets(&mut package, &cabinets)
        .with_context(|| "Failed to generate resource cabinets")?;

    // Set up installer database tables:
    create_directory_table(
        &mut package,
        &directories,
        (!gui_executables.is_empty()).then(|| start_menu_folder_name(settings)),
        settings,
    )
    .with_context(|| "Failed to generate Directory table")?;
    create_feature_table(&mut package, settings)
        .with_context(|| "Failed to generate Feature table")?;
    create_component_table(&mut package, guid, &directories, &bindings.extras)
        .with_context(|| "Failed to generate Component table")?;
    create_feature_components_table(&mut package, &directories, &bindings.extras)
        .with_context(|| "Failed to generate FeatureComponents table")?;
    create_media_table(&mut package, &cabinets)
        .with_context(|| "Failed to generate Media table")?;
    create_file_table(&mut package, &cabinets).with_context(|| "Failed to generate File table")?;
    if !bindings.services.is_empty() {
        create_service_install_table(&mut package, &bindings.services)
            .with_context(|| "Failed to generate ServiceInstall table")?;
        create_service_control_table(&mut package, &bindings.services)
            .with_context(|| "Failed to generate ServiceControl table")?;
    }
    if !gui_executables.is_empty() {
        create_shortcut_table(&mut package, settings, &gui_executables, &bindings)
            .with_context(|| "Failed to generate Shortcut table")?;
        create_create_folder_table(&mut package, &gui_executables, &bindings)
            .with_context(|| "Failed to generate CreateFolder table")?;
    }
    create_install_execute_sequence_table(
        &mut package,
        !bindings.services.is_empty(),
        !gui_executables.is_empty(),
    )
    .with_context(|| "Failed to generate InstallExecuteSequence table")?;
    create_install_ui_sequence_table(&mut package, &cabinets)
        .with_context(|| "Failed to generate InstallUISequence table")?;
    create_dialog_table(&mut package, &cabinets)
        .with_context(|| "Failed to generate Dialog table")?;
    create_control_table(&mut package, &cabinets)
        .with_context(|| "Failed to generate Control table")?;
    create_control_event_table(&mut package, &cabinets)
        .with_context(|| "Failed to generate ControlEvent table")?;
    create_event_mapping_table(&mut package, &cabinets)
        .with_context(|| "Failed to generate EventMapping table")?;
    create_text_style_table(&mut package, &cabinets)
        .with_context(|| "Failed to generate TextStyle table")?;
    // TODO: Create other needed tables.

    // Create the app icon only when a supported source image was encoded.
    // An Icon row with an empty stream makes PublishProduct fail (error 2612).
    let mut icon_data = Vec::new();
    create_app_icon(&mut icon_data, settings)?;
    if !icon_data.is_empty() {
        package.create_table(
            "Icon",
            vec![
                msi::Column::build("Name").primary_key().id_string(72),
                msi::Column::build("Data").binary(),
            ],
        )?;
        let icon_name = app_icon_name(settings);
        let stream_name = format!("Icon.{icon_name}");
        let mut stream = package.write_stream(&stream_name)?;
        stream.write_all(&icon_data)?;
        drop(stream);
        package.insert_rows(
            msi::Insert::into("Icon").row(vec![msi::Value::Str(icon_name), msi::Value::Binary]),
        )?;
    }

    package.flush()?;
    signing::sign_windows_artifact(settings, &msi_path)?;
    Ok(vec![msi_path])
}

fn new_empty_package(msi_path: &Path) -> crate::Result<Package> {
    if let Some(parent) = msi_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory {parent:?}"))?;
    }
    let msi_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(msi_path)
        .with_context(|| format!("Failed to create file {msi_path:?}"))?;
    let mut package = msi::Package::create(msi::PackageType::Installer, msi_file)?;
    // Use the conventional ANSI codepage for Windows Installer databases.
    package.set_database_codepage(msi::CodePage::Windows1252);
    Ok(package)
}

// Generates the ProductCode for the package.
//
// A major upgrade installs a *new* ProductCode, so the GUID is derived from
// both the bundle identity and its version: each released version gets its
// own ProductCode, which is what lets `FindRelatedProducts` recognise the
// previously installed version as a different product.
fn generate_package_guid(settings: &Settings) -> Uuid {
    let namespace = Uuid::from_bytes(UUID_NAMESPACE);
    let seed = format!(
        "{}\u{0}{}",
        settings.bundle_identifier(),
        settings.version_string()
    );
    Uuid::new_v5(&namespace, seed.as_bytes())
}

// Property that `FindRelatedProducts` writes the detected product codes into;
// `RemoveExistingProducts` then removes those products.  Must be a public
// (uppercase) property and is listed in `SecureCustomProperties` so it
// survives when the installer runs elevated.
const UPGRADE_ACTION_PROPERTY: &str = "RELATEDPRODUCTS";

// Generates the UpgradeCode for the package.
//
// The UpgradeCode identifies the product line across versions and is what
// `FindRelatedProducts` matches on, so it must stay stable for the lifetime
// of the product: an explicitly configured `[package.metadata.bundle.msi]
// upgrade_code` is used verbatim, otherwise the GUID is derived from the
// bundle identity alone.  The derived seed matches the `wxsmsi` backend so
// both formats agree on the UpgradeCode.
fn generate_upgrade_code(settings: &Settings) -> Uuid {
    if let Some(upgrade_code) = settings.msi_upgrade_code() {
        return upgrade_code;
    }
    let namespace = Uuid::from_bytes(UUID_NAMESPACE);
    let product_name = settings.bundle_name();
    let manufacturer = settings
        .authors_comma_separated()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| product_name.to_string());
    let name = product_name.to_string() + manufacturer.as_str();
    Uuid::new_v5(&namespace, name.as_bytes())
}

// Whether the bundled binary targets a 64-bit architecture.  This decides
// both the summary `Template` and which Program Files directory the package
// installs into.
fn is_64bit(settings: &Settings) -> bool {
    matches!(settings.binary_arch(), "x86_64" | "aarch64")
}

// The Directory table parent matching the package architecture.  An x64
// package must install into `ProgramFiles64Folder`, otherwise it lands in
// `Program Files (x86)`.
fn program_files_directory(settings: &Settings) -> &'static str {
    if is_64bit(settings) {
        "ProgramFiles64Folder"
    } else {
        "ProgramFilesFolder"
    }
}

// Populates the summary metadata for the package from the bundle settings.
fn set_summary_info(package: &mut Package, package_guid: Uuid, settings: &Settings) {
    let summary_info = package.summary_info_mut();
    // The code page must be set before any string properties (MSDN).
    summary_info.set_codepage(msi::CodePage::Windows1252);
    summary_info.set_creation_time_to_now();
    summary_info.set_subject(settings.bundle_name().to_string());
    summary_info.set_uuid(package_guid);
    summary_info.set_comments(settings.short_description().to_string());
    if let Some(authors) = settings.authors_comma_separated() {
        summary_info.set_author(authors);
    }
    let creating_app = crate::version_info!();
    summary_info.set_creating_application(creating_app);
    summary_info.set_word_count(2);
    // REQUIRED summary properties: Template (platform;language) and Page
    // Count, which carries the minimum Windows Installer version the
    // package needs (x100: 200 = installer 2.0).  Windows Installer
    // rejects packages that lack it with error 1613 ("install a service
    // pack that contains a newer version of the Windows Installer
    // service").
    summary_info.set_arch(if is_64bit(settings) { "x64" } else { "x86" });
    summary_info.set_languages(&[msi::LanguageId::from_id(1033)]);
    summary_info.set_page_count(200);
    summary_info.set_doc_security(2);
}

// Creates and populates the `Property` database table for the package.
fn create_property_table(
    package: &mut Package,
    package_guid: Uuid,
    settings: &Settings,
) -> crate::Result<()> {
    let authors = settings.authors_comma_separated().unwrap_or_default();
    package.create_table(
        "Property",
        vec![
            msi::Column::build("Property").primary_key().id_string(72),
            msi::Column::build("Value").text_string(0),
        ],
    )?;
    let mut insert = msi::Insert::into("Property")
        .row(vec![
            msi::Value::from("Manufacturer"),
            msi::Value::Str(authors),
        ])
        .row(vec![
            msi::Value::from("ProductCode"),
            msi::Value::from(package_guid),
        ])
        .row(vec![
            msi::Value::from("ProductLanguage"),
            msi::Value::from(msi::LanguageId::from_tag("en-US")),
        ])
        .row(vec![
            msi::Value::from("ProductName"),
            msi::Value::from(settings.bundle_name()),
        ])
        .row(vec![
            msi::Value::from("ProductVersion"),
            msi::Value::from(settings.version_string().to_string()),
        ])
        .row(vec![
            msi::Value::from("DefaultUIFont"),
            msi::Value::from("DefaultFont"),
        ])
        .row(vec![msi::Value::from("Mode"), msi::Value::from("Install")])
        .row(vec![
            msi::Value::from("Text_action"),
            msi::Value::from("installation"),
        ])
        .row(vec![
            msi::Value::from("Text_agent"),
            msi::Value::from("installer"),
        ])
        .row(vec![
            msi::Value::from("Text_Doing"),
            msi::Value::from("installing"),
        ])
        .row(vec![
            msi::Value::from("Text_done"),
            msi::Value::from("installed"),
        ]);

    // `ALLUSERS=1` declares a per-machine install, which is what Windows
    // Installer elevates (the UAC prompt).  Without it the installer falls
    // back to the per-user context, which cannot write to Program Files or
    // register services: the install then fails with 1303 and reports 1603.
    if settings.msi_elevate() {
        insert = insert.row(vec![msi::Value::from("ALLUSERS"), msi::Value::from("1")]);
    }

    // The stable UpgradeCode plus the property that receives the product
    // codes found by `FindRelatedProducts`.
    insert = insert
        .row(vec![
            msi::Value::from("UpgradeCode"),
            msi::Value::from(generate_upgrade_code(settings)),
        ])
        .row(vec![
            msi::Value::from("SecureCustomProperties"),
            msi::Value::from(UPGRADE_ACTION_PROPERTY),
        ]);

    package.insert_rows(insert)?;
    Ok(())
}

// Creates and populates the `Upgrade` table, which is what
// `FindRelatedProducts` and `RemoveExistingProducts` act on.
//
// The single row matches every installed product carrying our UpgradeCode:
// the version bounds bracket every version Windows Installer can express
// (inclusive on both ends), `Language` is null so all languages match, and
// `Remove` is null so the whole related product is removed (`REMOVE=ALL`)
// rather than just some of its features.
fn create_upgrade_table(package: &mut Package, settings: &Settings) -> crate::Result<()> {
    package.create_table(
        "Upgrade",
        vec![
            msi::Column::build("UpgradeCode")
                .primary_key()
                .category(msi::Category::Guid)
                .string(38),
            msi::Column::build("VersionMin")
                .primary_key()
                .nullable()
                .string(20),
            msi::Column::build("VersionMax")
                .primary_key()
                .nullable()
                .string(20),
            msi::Column::build("Language")
                .primary_key()
                .nullable()
                .string(255),
            msi::Column::build("Attributes").primary_key().int16(),
            msi::Column::build("Remove")
                .nullable()
                .formatted_string(255),
            msi::Column::build("ActionProperty").id_string(72),
        ],
    )?;
    package.insert_rows(msi::Insert::into("Upgrade").row(vec![
        msi::Value::from(generate_upgrade_code(settings)),
        msi::Value::from("0.0.0.0"),
        msi::Value::from("255.255.65535"),
        msi::Value::Null,
        // msidbUpgradeAttributesVersionMinInclusive |
        // msidbUpgradeAttributesVersionMaxInclusive.
        msi::Value::Int(0x100 | 0x200),
        msi::Value::Null,
        msi::Value::from(UPGRADE_ACTION_PROPERTY),
    ]))?;
    Ok(())
}

// Returns a list of `ResourceInfo` structs for every executable in the
// bundle and all the resource files that should be included in the package.
fn collect_resource_info(settings: &Settings) -> crate::Result<Vec<ResourceInfo>> {
    let bundle_version = settings.version_string().to_string();
    let mut resources = Vec::<ResourceInfo>::new();
    for executable in settings.executables() {
        resources.push(ResourceInfo {
            source_path: executable.path().to_path_buf(),
            dest_path: PathBuf::from(executable.file_name()),
            filename: executable.file_name().to_string(),
            file_key: String::new(),
            size: executable.path().metadata()?.len(),
            version: bundled_file_version(executable.path(), &bundle_version)?,
            component_key: String::new(),
        });
    }
    let root_rsrc_dir = PathBuf::from("Resources");
    for source_path in settings.resource_files() {
        let source_path = source_path?;
        let metadata = source_path.metadata()?;
        let size = metadata.len();
        let version = bundled_file_version(&source_path, &bundle_version)?;
        // Runtime libraries (DLLs) must land next to the executables:
        // Windows resolves implicit DLL dependencies from the
        // application directory, not from Resources/.
        let dest_path = if source_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        {
            PathBuf::from(source_path.file_name().unwrap())
        } else {
            root_rsrc_dir.join(common::resource_relpath(&source_path))
        };
        let filename = dest_path.file_name().unwrap().to_string_lossy().to_string();
        let info = ResourceInfo {
            source_path,
            dest_path,
            filename,
            file_key: String::new(),
            size,
            version,
            component_key: String::new(),
        };
        resources.push(info);
    }
    assign_file_keys(&mut resources);
    Ok(resources)
}

// Windows Installer compares key-file versions before RemoveExistingProducts
// uninstalls the old package.  Use a PE file's real FileVersion when it has
// one.  Rust executables often have no version resource, so fall back to the
// bundle version for program binaries; otherwise every Cargo version would
// produce another unversioned file and an early major upgrade could remove
// the old files without installing their replacements.
fn bundled_file_version(source_path: &Path, bundle_version: &str) -> crate::Result<Option<String>> {
    if let Some(version) = pe_file_version(source_path)? {
        return Ok(Some(version));
    }
    let is_program_binary = source_path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("dll")
    });
    Ok(is_program_binary.then(|| msi_file_version(bundle_version)))
}

// Extract VS_FIXEDFILEINFO's numeric FileVersion, on any host.  Non-PE
// resources and PE files without version resources remain unversioned.
fn pe_file_version(source_path: &Path) -> crate::Result<Option<String>> {
    let bytes = fs::read(source_path)
        .with_context(|| format!("Failed to read {:?} for version information", source_path))?;
    let Ok(pe) = goblin::pe::PE::parse(&bytes) else {
        return Ok(None);
    };
    let fixed_info = pe
        .resource_data
        .and_then(|resources| resources.version_info)
        .and_then(|version_info| version_info.fixed_info);
    let Some(fixed_info) = fixed_info.filter(|info| info.is_valid()) else {
        return Ok(None);
    };
    Ok(Some(format_windows_version(
        fixed_info.file_version_ms,
        fixed_info.file_version_ls,
    )))
}

fn format_windows_version(ms: u32, ls: u32) -> String {
    format!("{}.{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff)
}

// MSI file versions consist of four numeric, 16-bit components.  Ignore
// semver pre-release/build metadata, as the Windows version resource does.
fn msi_file_version(version: &str) -> String {
    let mut components = version
        .split(['-', '+'])
        .next()
        .unwrap_or(version)
        .split('.')
        .map(|component| component.parse::<u16>().unwrap_or(0));
    let major = components.next().unwrap_or(0) as u32;
    let minor = components.next().unwrap_or(0) as u32;
    let patch = components.next().unwrap_or(0) as u32;
    let revision = components.next().unwrap_or(0) as u32;
    format_windows_version((major << 16) | minor, (patch << 16) | revision)
}

// Gives every resource a unique, identifier-safe `File` table key.
fn assign_file_keys(resources: &mut [ResourceInfo]) {
    let mut used = HashSet::new();
    for resource in resources.iter_mut() {
        let base = sanitize_file_key(&resource.filename);
        let mut key = base.clone();
        let mut suffix = 1;
        while !used.insert(key.clone()) {
            suffix += 1;
            key = format!("{base}_{suffix}");
        }
        resource.file_key = key;
    }
}

// Sanitizes a file name into an MSI identifier: it must start with a letter
// or underscore and may only contain letters, digits, underscores and
// periods, and it may not exceed the 72 character key limit.
fn sanitize_file_key(file_name: &str) -> String {
    let mut key: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if key.is_empty() || !key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        key.insert(0, '_');
    }
    key
}

// Based on the list of all resource files to be bundled, returns a list of
// all the directories that need to be created during installation.  Also,
// modifies each `ResourceInfo` object to populate its `component_key` field
// with the database key of the Component that the resource will be associated
// with.
fn collect_directory_info(
    settings: &Settings,
    resources: &mut [ResourceInfo],
) -> crate::Result<Vec<DirectoryInfo>> {
    let mut dir_map = BTreeMap::<PathBuf, DirectoryInfo>::new();
    let mut dir_index: i32 = 0;
    dir_map.insert(
        PathBuf::new(),
        DirectoryInfo {
            key: "INSTALLDIR".to_string(),
            parent_key: program_files_directory(settings).to_string(),
            name: settings.bundle_name().to_string(),
            files: Vec::new(),
        },
    );
    for resource in resources.iter_mut() {
        let mut dir_key = "INSTALLDIR".to_string();
        let mut dir_path = PathBuf::new();
        for component in resource.dest_path.parent().unwrap().components() {
            if let std::path::Component::Normal(name) = component {
                dir_path.push(name);
                if dir_map.contains_key(&dir_path) {
                    dir_key.clone_from(&dir_map.get(&dir_path).unwrap().key);
                } else {
                    let new_key = format!("RDIR{dir_index:04}");
                    dir_map.insert(
                        dir_path.clone(),
                        DirectoryInfo {
                            key: new_key.clone(),
                            parent_key: dir_key.clone(),
                            name: name.to_string_lossy().to_string(),
                            files: Vec::new(),
                        },
                    );
                    dir_key = new_key;
                    dir_index += 1;
                }
            }
        }
        let directory = dir_map.get_mut(&dir_path).unwrap();
        debug_assert_eq!(directory.key, dir_key);
        directory.files.push(resource.file_key.clone());
        resource.component_key = dir_key.to_string();
    }
    Ok(dir_map.into_values().collect())
}

// Component assignments for the executables that need one of their own:
// GUI executables, whose shortcuts are tied to the component, and the
// executables that host Windows services, because `ServiceInstall.Component_`
// must be the key path of the service executable.
struct ComponentBindings {
    // The Windows services bound to the component of their executable.
    services: Vec<ServiceBinding>,
    // Components created for individual executables.
    extras: Vec<ExtraComponentInfo>,
    // The component key of every executable that has one of its own.
    executables: HashMap<String, String>,
    // The `File` table key of every executable, by file name.
    file_keys: HashMap<String, String>,
}

fn collect_component_bindings(
    settings: &Settings,
    resources: &mut [ResourceInfo],
    directories: &[DirectoryInfo],
) -> crate::Result<ComponentBindings> {
    let mut bindings = ComponentBindings {
        services: Vec::new(),
        extras: Vec::new(),
        executables: HashMap::new(),
        file_keys: HashMap::new(),
    };
    for executable in settings.executables() {
        let file_key = resources
            .iter()
            .find(|resource| resource.filename == executable.file_name())
            .map(|resource| resource.file_key.clone())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Bundled executable `{}` was not found",
                    executable.file_name()
                )
            })?;
        bindings
            .file_keys
            .insert(executable.file_name().to_string(), file_key);
    }
    let mut service_hosts = Vec::<String>::new();
    if let Some(services) = settings.services() {
        for service in services.values() {
            service_hosts.push(settings.service_executable(service)?);
        }
    }
    for executable in settings.executables() {
        let file_name = executable.file_name();
        if !executable.is_gui() && !service_hosts.iter().any(|host| host == file_name) {
            continue;
        }
        let component =
            ensure_executable_component(file_name, resources, directories, &mut bindings.extras)?;
        bindings
            .executables
            .insert(file_name.to_string(), component);
    }
    for (index, (key, service)) in settings.services().into_iter().flatten().enumerate() {
        let service_name = service.service_name(key);
        if service_name.contains('/') || service_name.contains('\\') {
            anyhow::bail!(
                "Invalid service name `{service_name}`: `/` and `\\` are not allowed in service \
                 names",
            );
        }
        let executable = settings.service_executable(service)?;
        let component = bindings
            .executables
            .get(&executable)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Executable `{executable}` has no component"))?;
        let sanitized_name: String = service_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .take(48)
            .collect();
        bindings.services.push(ServiceBinding {
            id: format!("Svc{index}_{sanitized_name}"),
            key: key.clone(),
            service: service.clone(),
            component,
        });
    }
    Ok(bindings)
}

// Returns the component key of `file_name`, reusing the executable's
// directory component when that component already uses the executable as its
// key path, and creating a dedicated component otherwise.
fn ensure_executable_component(
    file_name: &str,
    resources: &mut [ResourceInfo],
    directories: &[DirectoryInfo],
    extras: &mut Vec<ExtraComponentInfo>,
) -> crate::Result<String> {
    let resource = resources
        .iter_mut()
        .find(|resource| resource.filename == file_name)
        .ok_or_else(|| anyhow::anyhow!("Bundled executable `{file_name}` was not found"))?;
    let file_key = resource.file_key.clone();
    if let Some(existing) = extras.iter().find(|extra| extra.key_path == file_key) {
        return Ok(existing.key.clone());
    }
    // Until a dedicated component is created, `component_key` holds the key
    // of the executable's directory.
    let directory_key = resource.component_key.clone();
    let directory = directories
        .iter()
        .find(|directory| directory.key == directory_key)
        .ok_or_else(|| anyhow::anyhow!("Directory `{directory_key}` was not found"))?;
    if directory.files.first().map(String::as_str) == Some(file_key.as_str()) {
        return Ok(directory_key);
    }
    let mut component_key = extra_component_id(&file_key, 0);
    let mut attempt = 0;
    while directories
        .iter()
        .any(|directory| directory.key == component_key)
        || extras.iter().any(|extra| extra.key == component_key)
    {
        attempt += 1;
        component_key = extra_component_id(&file_key, attempt);
    }
    resource.component_key = component_key.clone();
    extras.push(ExtraComponentInfo {
        key: component_key.clone(),
        directory_key,
        key_path: file_key,
    });
    Ok(component_key)
}

// Generates the database key of the component that gives `file_name` its
// own key path.
fn extra_component_id(file_name: &str, attempt: usize) -> String {
    let sanitized: String = file_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if attempt == 0 {
        format!("BIN_{sanitized}")
    } else {
        format!("BIN_{sanitized}_{attempt}")
    }
}

// Divides up the list of resource into some number of cabinets, subject to a
// few constraints: 1) no one cabinet will have two resources with the same
// filename, 2) no one cabinet will have more than `CABINET_MAX_FILES` files
// in it, and 3) no one cabinet will contain more than `CABINET_MAX_SIZE`
// bytes of data (unless that cabinet consists of a single file that is
// already bigger than that).
fn divide_resources_into_cabinets(mut resources: Vec<ResourceInfo>) -> Vec<CabinetInfo> {
    let mut cabinets = Vec::new();
    while !resources.is_empty() {
        let mut filenames = HashSet::<String>::new();
        let mut total_size = 0;
        let mut leftovers = Vec::<ResourceInfo>::new();
        let mut cabinet = CabinetInfo {
            name: format!("rsrc{:04}.cab", cabinets.len()),
            resources: Vec::new(),
        };
        for resource in resources.into_iter() {
            if cabinet.resources.len() >= CABINET_MAX_FILES
                || (!cabinet.resources.is_empty() && total_size + resource.size > CABINET_MAX_SIZE)
                || filenames.contains(&resource.filename)
            {
                leftovers.push(resource);
            } else {
                filenames.insert(resource.filename.clone());
                total_size += resource.size;
                cabinet.resources.push(resource);
            }
        }
        cabinets.push(cabinet);
        resources = leftovers;
    }
    cabinets
}

// Creates the CAB archives within the package that contain the binary
// executable and all the resource files.
fn generate_resource_cabinets(
    package: &mut Package,
    cabinets: &[CabinetInfo],
) -> crate::Result<()> {
    for cabinet_info in cabinets.iter() {
        let mut builder = cab::CabinetBuilder::new();
        let mut file_map = HashMap::<String, &Path>::new();
        let mut resource_index: usize = 0;
        while resource_index < cabinet_info.resources.len() {
            let folder = builder.add_folder(cab::CompressionType::MsZip);
            let mut folder_size: u64 = 0;
            while resource_index < cabinet_info.resources.len()
                && folder_size < CABINET_FOLDER_SIZE_LIMIT
            {
                let resource = &cabinet_info.resources[resource_index];
                folder_size += resource.size;
                // Cabinet entries are named after the `File` table key.
                folder.add_file(resource.file_key.as_str());
                debug_assert!(!file_map.contains_key(&resource.file_key));
                file_map.insert(resource.file_key.clone(), &resource.source_path);
                resource_index += 1;
            }
        }
        let stream = package.write_stream(cabinet_info.name.as_str())?;
        let mut cabinet_writer = builder.build(stream)?;
        while let Some(mut file_writer) = cabinet_writer.next_file()? {
            debug_assert!(file_map.contains_key(file_writer.file_name()));
            let file_path = file_map.get(file_writer.file_name()).unwrap();
            let mut file = fs::File::open(file_path)?;
            io::copy(&mut file, &mut file_writer)?;
        }
        cabinet_writer.finish()?;
    }
    Ok(())
}

// The name of the directory that holds this product's Start Menu shortcuts.
const PROGRAM_MENU_DIR: &str = "ProgramMenuDir";

// Creates and populates the `Directory` database table for the package.
// `start_menu_folder` is the name of the Start Menu subfolder that holds the
// product's shortcuts, or `None` when the package creates no shortcuts.
fn create_directory_table(
    package: &mut Package,
    directories: &[DirectoryInfo],
    start_menu_folder: Option<String>,
    settings: &Settings,
) -> crate::Result<()> {
    package.create_table(
        "Directory",
        vec![
            msi::Column::build("Directory").primary_key().id_string(72),
            msi::Column::build("Directory_Parent")
                .nullable()
                .foreign_key("Directory", 1)
                .id_string(72),
            msi::Column::build("DefaultDir")
                .category(msi::Category::DefaultDir)
                .string(255),
        ],
    )?;
    let mut rows = Vec::new();
    for directory in directories.iter() {
        rows.push(vec![
            msi::Value::Str(directory.key.clone()),
            msi::Value::Str(directory.parent_key.clone()),
            msi::Value::Str(directory.name.clone()),
        ]);
    }
    let mut insert = msi::Insert::into("Directory")
        .row(vec![
            msi::Value::from("TARGETDIR"),
            msi::Value::Null,
            msi::Value::from("SourceDir"),
        ])
        .row(vec![
            msi::Value::from(program_files_directory(settings)),
            msi::Value::from("TARGETDIR"),
            msi::Value::from("."),
        ]);
    if let Some(folder) = start_menu_folder {
        // The standard directories the shortcuts are created in, plus the
        // per-product Start Menu subfolder.
        insert = insert
            .row(vec![
                msi::Value::from("ProgramMenuFolder"),
                msi::Value::from("TARGETDIR"),
                msi::Value::from("."),
            ])
            .row(vec![
                msi::Value::from("DesktopFolder"),
                msi::Value::from("TARGETDIR"),
                msi::Value::from("."),
            ])
            .row(vec![
                msi::Value::from(PROGRAM_MENU_DIR),
                msi::Value::from("ProgramMenuFolder"),
                msi::Value::Str(folder),
            ]);
    }
    package.insert_rows(insert.rows(rows))?;
    Ok(())
}

// The Start Menu subfolder that receives this product's shortcuts.  Directory
// names must not contain the `|` short|long separator or characters that are
// invalid in file names.
fn start_menu_folder_name(settings: &Settings) -> String {
    settings
        .bundle_name()
        .chars()
        .map(|c| match c {
            '|' | ':' | '*' | '?' | '"' | '<' | '>' | '/' | '\\' => '_',
            c => c,
        })
        .collect()
}

// The name of the application icon in the `Icon` database table.  Icon names
// are identifiers, so they are sanitized like file keys.
fn app_icon_name(settings: &Settings) -> String {
    sanitize_file_key(&format!("{}.ico", settings.binary_name()))
}

// Creates and populates the `Feature` database table for the package.  The
// package will have a single main feature that installs everything.
fn create_feature_table(package: &mut Package, settings: &Settings) -> crate::Result<()> {
    package.create_table(
        "Feature",
        vec![
            msi::Column::build("Feature").primary_key().id_string(38),
            msi::Column::build("Feature_Parent")
                .nullable()
                .foreign_key("Feature", 1)
                .id_string(38),
            msi::Column::build("Title").nullable().text_string(64),
            msi::Column::build("Description")
                .nullable()
                .text_string(255),
            msi::Column::build("Display")
                .nullable()
                .range(0, 0x7fff)
                .int16(),
            msi::Column::build("Level").range(0, 0x7fff).int16(),
            msi::Column::build("Directory_")
                .nullable()
                .foreign_key("Directory", 1)
                .id_string(72),
            msi::Column::build("Attributes").int16(),
        ],
    )?;
    package.insert_rows(msi::Insert::into("Feature").row(vec![
        msi::Value::from(MAIN_FEATURE_NAME),
        msi::Value::Null,
        msi::Value::from(settings.bundle_name()),
        msi::Value::Null,
        msi::Value::Int(1),
        msi::Value::Int(1),
        msi::Value::from("INSTALLDIR"),
        msi::Value::Int(24),
    ]))?;
    Ok(())
}

// Creates and populates the `Component` database table for the package.  One
// component is created for each subdirectory under in the install dir.
fn create_component_table(
    package: &mut Package,
    package_guid: Uuid,
    directories: &[DirectoryInfo],
    extra_components: &[ExtraComponentInfo],
) -> crate::Result<()> {
    package.create_table(
        "Component",
        vec![
            msi::Column::build("Component").primary_key().id_string(72),
            msi::Column::build("ComponentId")
                .nullable()
                .category(msi::Category::Guid)
                .string(38),
            msi::Column::build("Directory_")
                .nullable()
                .foreign_key("Directory", 1)
                .id_string(72),
            msi::Column::build("Attributes").int16(),
            msi::Column::build("Condition")
                .nullable()
                .category(msi::Category::Condition)
                .string(255),
            msi::Column::build("KeyPath").nullable().id_string(72),
        ],
    )?;
    let mut rows = Vec::new();
    for directory in directories.iter() {
        if !directory.files.is_empty() {
            let hash_input = directory.files.join("/");
            let uuid = Uuid::new_v5(&package_guid, hash_input.as_bytes());
            rows.push(vec![
                msi::Value::Str(directory.key.clone()),
                msi::Value::from(uuid),
                msi::Value::Str(directory.key.clone()),
                msi::Value::Int(0),
                msi::Value::Null,
                msi::Value::Str(directory.files[0].clone()),
            ]);
        }
    }
    for extra in extra_components.iter() {
        let uuid = Uuid::new_v5(&package_guid, extra.key.as_bytes());
        rows.push(vec![
            msi::Value::Str(extra.key.clone()),
            msi::Value::from(uuid),
            msi::Value::Str(extra.directory_key.clone()),
            msi::Value::Int(0),
            msi::Value::Null,
            msi::Value::Str(extra.key_path.clone()),
        ]);
    }
    package.insert_rows(msi::Insert::into("Component").rows(rows))?;
    Ok(())
}

// Creates and populates the `FeatureComponents` database table for the
// package.  All components are added to the package's single main feature.
fn create_feature_components_table(
    package: &mut Package,
    directories: &[DirectoryInfo],
    extra_components: &[ExtraComponentInfo],
) -> crate::Result<()> {
    package.create_table(
        "FeatureComponents",
        vec![
            msi::Column::build("Feature_")
                .primary_key()
                .foreign_key("Component", 1)
                .id_string(38),
            msi::Column::build("Component_")
                .primary_key()
                .foreign_key("Component", 1)
                .id_string(72),
        ],
    )?;
    let mut rows = Vec::new();
    for directory in directories.iter() {
        if !directory.files.is_empty() {
            rows.push(vec![
                msi::Value::from(MAIN_FEATURE_NAME),
                msi::Value::Str(directory.key.clone()),
            ]);
        }
    }
    for extra in extra_components.iter() {
        rows.push(vec![
            msi::Value::from(MAIN_FEATURE_NAME),
            msi::Value::Str(extra.key.clone()),
        ]);
    }
    package.insert_rows(msi::Insert::into("FeatureComponents").rows(rows))?;
    Ok(())
}

// Creates and populates the `Media` database table for the package, with one
// entry for each CAB archive within the package.
fn create_media_table(package: &mut Package, cabinets: &[CabinetInfo]) -> crate::Result<()> {
    package.create_table(
        "Media",
        vec![
            msi::Column::build("DiskId")
                .primary_key()
                .range(1, 0x7fff)
                .int16(),
            msi::Column::build("LastSequence").range(0, 0x7fff).int16(),
            msi::Column::build("DiskPrompt").nullable().text_string(64),
            msi::Column::build("Cabinet")
                .nullable()
                .category(msi::Category::Cabinet)
                .string(255),
            msi::Column::build("VolumeLabel").nullable().text_string(32),
            msi::Column::build("Source")
                .nullable()
                .category(msi::Category::Property)
                .string(32),
        ],
    )?;
    let mut disk_id: i32 = 0;
    let mut last_seq: i32 = 0;
    let mut rows = Vec::new();
    for cabinet in cabinets.iter() {
        disk_id += 1;
        last_seq += cabinet.resources.len() as i32;
        rows.push(vec![
            msi::Value::Int(disk_id),
            msi::Value::Int(last_seq),
            msi::Value::Null,
            msi::Value::Str(format!("#{}", cabinet.name)),
            msi::Value::Null,
            msi::Value::Null,
        ]);
    }
    package.insert_rows(msi::Insert::into("Media").rows(rows))?;
    Ok(())
}

// Creates and populates the `File` database table for the package, with one
// entry for each resource file to be installed (including the main
// executable).
fn create_file_table(package: &mut Package, cabinets: &[CabinetInfo]) -> crate::Result<()> {
    package.create_table(
        "File",
        vec![
            msi::Column::build("File").primary_key().id_string(72),
            msi::Column::build("Component_")
                .foreign_key("Component", 1)
                .id_string(72),
            msi::Column::build("FileName")
                .category(msi::Category::Filename)
                .string(255),
            msi::Column::build("FileSize").range(0, 0x7fffffff).int32(),
            msi::Column::build("Version")
                .nullable()
                .category(msi::Category::Version)
                .string(72),
            msi::Column::build("Language")
                .nullable()
                .category(msi::Category::Language)
                .string(20),
            msi::Column::build("Attributes")
                .nullable()
                .range(0, 0x7fff)
                .int16(),
            msi::Column::build("Sequence").range(1, 0x7fff).int16(),
        ],
    )?;
    let mut rows = Vec::new();
    let mut sequence: i32 = 1;
    for cabinet in cabinets.iter() {
        for resource in cabinet.resources.iter() {
            rows.push(vec![
                msi::Value::Str(resource.file_key.clone()),
                msi::Value::Str(resource.component_key.clone()),
                msi::Value::Str(resource.filename.clone()),
                msi::Value::Int(resource.size as i32),
                resource
                    .version
                    .as_ref()
                    .map_or(msi::Value::Null, |version| msi::Value::Str(version.clone())),
                msi::Value::Null,
                msi::Value::from(FILE_ATTR_VITAL),
                msi::Value::Int(sequence),
            ]);
            sequence += 1;
        }
    }
    package.insert_rows(msi::Insert::into("File").rows(rows))?;
    Ok(())
}

// Creates and populates the `ServiceInstall` database table, with one entry
// for each configured Windows service.
fn create_service_install_table(
    package: &mut Package,
    bindings: &[ServiceBinding],
) -> crate::Result<()> {
    package.create_table(
        "ServiceInstall",
        vec![
            msi::Column::build("ServiceInstall")
                .primary_key()
                .id_string(72),
            msi::Column::build("Name").formatted_string(256),
            msi::Column::build("DisplayName")
                .nullable()
                .formatted_string(256),
            msi::Column::build("ServiceType").int32(),
            msi::Column::build("StartType").int32(),
            msi::Column::build("ErrorControl").int32(),
            msi::Column::build("LoadOrderGroup")
                .nullable()
                .formatted_string(255),
            msi::Column::build("Dependencies")
                .nullable()
                .formatted_string(255),
            msi::Column::build("StartName")
                .nullable()
                .formatted_string(255),
            msi::Column::build("Password")
                .nullable()
                .formatted_string(255),
            msi::Column::build("Arguments")
                .nullable()
                .formatted_string(255),
            msi::Column::build("Component_")
                .foreign_key("Component", 1)
                .id_string(72),
            msi::Column::build("Description")
                .nullable()
                .formatted_string(255),
        ],
    )?;
    let mut rows = Vec::new();
    for binding in bindings {
        let service = &binding.service;
        // Dependency lists are separated by nulls, which the IDT format
        // writes as `[~]`, and terminated by an extra empty entry.
        let dependencies = service
            .dependencies
            .as_ref()
            .filter(|dependencies| !dependencies.is_empty())
            .map(|dependencies| format!("{}[~][~]", dependencies.join("[~]")));
        rows.push(vec![
            msi::Value::Str(binding.id.clone()),
            msi::Value::Str(service.service_name(&binding.key).to_string()),
            msi::Value::Str(service.service_display_name(&binding.key).to_string()),
            msi::Value::Int(service.service_type_flags()),
            msi::Value::Int(service.start_type_value()),
            msi::Value::Int(service.error_control_value()),
            optional_string(service.load_order_group.as_deref()),
            optional_string(dependencies.as_deref()),
            optional_string(service.account.as_deref()),
            optional_string(service.password.as_deref()),
            optional_string(service.arguments.as_deref()),
            msi::Value::Str(binding.component.clone()),
            optional_string(service.description.as_deref()),
        ]);
    }
    package.insert_rows(msi::Insert::into("ServiceInstall").rows(rows))?;
    Ok(())
}

// Creates and populates the `ServiceControl` database table, which decides
// when the installer starts, stops and deletes each service.
fn create_service_control_table(
    package: &mut Package,
    bindings: &[ServiceBinding],
) -> crate::Result<()> {
    package.create_table(
        "ServiceControl",
        vec![
            msi::Column::build("ServiceControl")
                .primary_key()
                .id_string(72),
            msi::Column::build("Name").formatted_string(256),
            msi::Column::build("Event").int16(),
            msi::Column::build("Arguments")
                .nullable()
                .formatted_string(255),
            msi::Column::build("Wait").nullable().int16(),
            msi::Column::build("Component_")
                .foreign_key("Component", 1)
                .id_string(72),
        ],
    )?;
    let mut rows = Vec::new();
    for binding in bindings {
        let service = &binding.service;
        rows.push(vec![
            msi::Value::Str(format!("{}_Control", binding.id)),
            msi::Value::Str(service.service_name(&binding.key).to_string()),
            msi::Value::Int(service.service_control_event()),
            msi::Value::Null, // Arguments
            msi::Value::Int(if service.wait() { 1 } else { 0 }),
            msi::Value::Str(binding.component.clone()),
        ]);
    }
    package.insert_rows(msi::Insert::into("ServiceControl").rows(rows))?;
    Ok(())
}

// Creates and populates the `Shortcut` database table, with a Start Menu and
// a Desktop shortcut for every GUI executable.
fn create_shortcut_table(
    package: &mut Package,
    settings: &Settings,
    gui_executables: &[&Executable],
    bindings: &ComponentBindings,
) -> crate::Result<()> {
    package.create_table(
        "Shortcut",
        vec![
            msi::Column::build("Shortcut").primary_key().id_string(72),
            msi::Column::build("Directory_")
                .foreign_key("Directory", 1)
                .id_string(72),
            msi::Column::build("Name")
                .category(msi::Category::Filename)
                .string(255),
            msi::Column::build("Component_")
                .foreign_key("Component", 1)
                .id_string(72),
            msi::Column::build("Target")
                .category(msi::Category::Shortcut)
                .string(255),
            msi::Column::build("Arguments")
                .nullable()
                .formatted_string(255),
            msi::Column::build("Description")
                .nullable()
                .text_string(255),
            msi::Column::build("Hotkey").nullable().int16(),
            msi::Column::build("Icon_")
                .nullable()
                .foreign_key("Icon", 1)
                .id_string(72),
            msi::Column::build("IconIndex").nullable().int16(),
            msi::Column::build("ShowCmd").nullable().int16(),
            msi::Column::build("WkDir")
                .nullable()
                .foreign_key("Directory", 1)
                .id_string(72),
            msi::Column::build("DisplayResourceDLL")
                .nullable()
                .formatted_string(255),
            msi::Column::build("DisplayResourceId").nullable().int16(),
            msi::Column::build("DescriptionResourceDLL")
                .nullable()
                .formatted_string(255),
            msi::Column::build("DescriptionResourceId")
                .nullable()
                .int16(),
        ],
    )?;
    let icon_name = app_icon_name(settings);
    let mut rows = Vec::new();
    for (index, executable) in gui_executables.iter().enumerate() {
        let component = bindings
            .executables
            .get(executable.file_name())
            .ok_or_else(|| anyhow::anyhow!("Executable `{}` has no component", executable.name()))?
            .clone();
        let file_key = bindings
            .file_keys
            .get(executable.file_name())
            .ok_or_else(|| anyhow::anyhow!("Executable `{}` has no file key", executable.name()))?
            .clone();
        let display_name = executable
            .display_name()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| executable.name());
        let name = shortcut_file_name(display_name, executable.file_name());
        let target = format!("[#{file_key}]");
        let description = executable
            .description()
            .filter(|description| !description.is_empty());
        for (suffix, directory) in [("Menu", PROGRAM_MENU_DIR), ("Desktop", "DesktopFolder")] {
            rows.push(vec![
                msi::Value::Str(format!("SHT{index}_{suffix}")),
                msi::Value::Str(directory.to_string()),
                msi::Value::Str(name.clone()),
                msi::Value::Str(component.clone()),
                msi::Value::Str(target.clone()),
                msi::Value::Null, // Arguments
                optional_string(description),
                msi::Value::Null, // Hotkey
                msi::Value::Str(icon_name.clone()),
                msi::Value::Int(0),                        // IconIndex
                msi::Value::Null,                          // ShowCmd
                msi::Value::Str("INSTALLDIR".to_string()), // WkDir
                msi::Value::Null,                          // DisplayResourceDLL
                msi::Value::Null,                          // DisplayResourceId
                msi::Value::Null,                          // DescriptionResourceDLL
                msi::Value::Null,                          // DescriptionResourceId
            ]);
        }
    }
    package.insert_rows(msi::Insert::into("Shortcut").rows(rows))?;
    Ok(())
}

// Creates and populates the `CreateFolder` database table, which links the
// Start Menu folder to a component so that the installer creates it on
// install and removes it, when empty, on uninstall.
fn create_create_folder_table(
    package: &mut Package,
    gui_executables: &[&Executable],
    bindings: &ComponentBindings,
) -> crate::Result<()> {
    let Some(entry) = gui_executables.first() else {
        return Ok(());
    };
    let Some(component) = bindings.executables.get(entry.file_name()) else {
        return Ok(());
    };
    package.create_table(
        "CreateFolder",
        vec![
            msi::Column::build("Directory_")
                .primary_key()
                .foreign_key("Directory", 1)
                .id_string(72),
            msi::Column::build("Component_")
                .primary_key()
                .foreign_key("Component", 1)
                .id_string(72),
        ],
    )?;
    package.insert_rows(msi::Insert::into("CreateFolder").row(vec![
        msi::Value::from(PROGRAM_MENU_DIR),
        msi::Value::Str(component.clone()),
    ]))?;
    Ok(())
}

// A nullable string column value.
fn optional_string(value: Option<&str>) -> msi::Value {
    match value {
        Some(value) => msi::Value::Str(value.to_string()),
        None => msi::Value::Null,
    }
}

// Strips the characters that are invalid in file names from a shortcut name.
// The installer appends the `.lnk` extension itself.
fn shortcut_file_name(display_name: &str, fallback: &str) -> String {
    let sanitized: String = display_name
        .chars()
        .map(|c| match c {
            '\\' | '?' | '|' | '>' | ':' | '/' | '*' | '"' | '<' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = sanitized.trim().trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn create_install_execute_sequence_table(
    package: &mut Package,
    has_services: bool,
    has_shortcuts: bool,
) -> crate::Result<()> {
    package.create_table(
        "InstallExecuteSequence",
        vec![
            msi::Column::build("Action").primary_key().id_string(72),
            msi::Column::build("Condition")
                .nullable()
                .category(msi::Category::Condition)
                .string(255),
            msi::Column::build("Sequence")
                .nullable()
                .range(-4, 0x7fff)
                .int16(),
        ],
    )?;
    let mut rows = Vec::new();
    let mut actions: Vec<(&str, &str, i32)> = vec![
        //("LaunchConditions", "", 100), // Requires a LaunchCondition table
        ("FindRelatedProducts", "NOT Installed", 200),
        //("AppSearch", "", 400), // Requires a Signature table
        //("CCPSearch", "NOT Installed", 500), // Requires a Signature or *Locator table
        //("RMCCPSearch", "NOT Installed", 600), // Requires the CCP_DRIVE property and a DrLocator table
        ("ValidateProductID", "", 700),
        ("CostInitialize", "", 800),
        ("FileCost", "", 900),
        ("CostFinalize", "", 1000),
        ("SetODBCFolders", "", 1100),
        //("MigrateFeatureStates", "", 1200),
        ("InstallValidate", "", 1400),
        // Scheduled between InstallValidate and InstallInitialize so the
        // previous version is uninstalled (stopping its services) before a
        // single byte of the new version is written.
        ("RemoveExistingProducts", "", 1450),
        ("InstallInitialize", "", 1500),
        ("AllocateRegistrySpace", "NOT Installed", 1550),
        ("ProcessComponents", "", 1600),
        ("UnpublishComponents", "", 1700),
        ("UnpublishFeatures", "", 1800),
        ("UnregisterComPlus", "", 2100),
        //("SelfUnregModules", "", 2200), // Requires a SelfReg table
        //("UnregisterTypeLibraries", "", 2300), // Requires a TypeLib table
        //("RemoveODBC", "", 2400), // Requires an ODBC* table
        //("UnregisterFonts", "", 2500), // Requires a Font table
        //("RemoveRegistryValues", "", 2600), // Requires a Registry table
        //("UnregisterClassInfo", "", 2700), // Requires a Class table
        //("UnregisterExtensionInfo", "", 2800), // Requires an Extension table
        //("UnregisterProgIdInfo", "", 2900), // Requires ProgId, Extension or Class table
        //("UnregisterMIMEInfo", "", 3000), // Requires a MIME table
        //("RemoveIniValues", "", 3100), // Requires an IniFile table
        //("RemoveEnvironmentStrings", "", 3300), // Requires an Environment table
        //("RemoveDuplicateFiles", "", 3400), // Requires a DuplicateFile table
        ("RemoveFiles", "", 3500),
        ("RemoveFolders", "", 3600),
        ("CreateFolders", "", 3700),
        ("MoveFiles", "", 3800),
        ("InstallFiles", "", 4000),
        //("PatchFiles", "", 4090), // Requires a Patch table
        //("DuplicateFiles", "", 4210), // Requires a DuplicateFile table
        //("BindImage", "", 4300), // Requires a BindImage table
        //("RegisterClassInfo", "", 4600), // Requires a Class table
        //("RegisterExtensionInfo", "", 4700), // Requires an Extension table
        //("RegisterProgIdInfo", "", 4800), // Requires a ProgId table
        //("RegisterMIMEInfo", "", 4900), // Requires a MIME table
        //("WriteRegistryValues", "", 5000), // Requires a Registry table
        //("WriteIniValues", "", 5100), // Requires an IniFile table
        //("WriteEnvironmentStrings", "", 5200), // Requires an Environment table
        //("RegisterFonts", "", 5300), // Requires a Font table
        //("InstallODBC", "", 5400), // Requires an ODBC* table
        //("RegisterTypeLibraries", "", 5500), // Requires a TypeLib table
        //("SelfRegModules", "", 5600), // Requires a SelfReg table
        ("RegisterComPlus", "", 5700),
        ("RegisterUser", "", 6000),
        ("RegisterProduct", "", 6100),
        ("PublishComponents", "", 6200),
        ("PublishFeatures", "", 6300),
        ("PublishProduct", "", 6400),
        ("InstallFinalize", "", 6600),
    ];
    // These standard actions only run when the table they process exists.
    if has_shortcuts {
        actions.push(("RemoveShortcuts", "", 3200));
        actions.push(("CreateShortcuts", "", 4500));
    }
    if has_services {
        actions.push(("StopServices", "VersionNT", 1900));
        actions.push(("DeleteServices", "VersionNT", 2000));
        actions.push(("InstallServices", "VersionNT", 5800));
        actions.push(("StartServices", "VersionNT", 5900));
    }
    for action in actions {
        rows.push(vec![
            msi::Value::Str(action.0.to_string()),
            if !action.1.is_empty() {
                msi::Value::Str(action.1.to_string())
            } else {
                msi::Value::Null
            },
            msi::Value::Int(action.2),
        ]);
    }
    package.insert_rows(msi::Insert::into("InstallExecuteSequence").rows(rows))?;
    Ok(())
}

fn create_install_ui_sequence_table(
    package: &mut Package,
    _cabinets: &[CabinetInfo],
) -> crate::Result<()> {
    package.create_table(
        "InstallUISequence",
        vec![
            msi::Column::build("Action").primary_key().id_string(72),
            msi::Column::build("Condition")
                .nullable()
                .category(msi::Category::Condition)
                .string(255),
            msi::Column::build("Sequence")
                .nullable()
                .range(-4, 0x7fff)
                .int16(),
        ],
    )?;
    let mut rows = Vec::new();
    let actions: [(&str, &str, i32); 10] = [
        ("FatalErrorDialog", "", -3),
        ("ExitDialog", "", -1),
        //("LaunchConditions", "", 100), // Requires a LaunchCondition table
        ("FindRelatedProducts", "NOT Installed", 200),
        //("AppSearch", "", 400), // Requires a Signature table
        //("CCPSearch", "NOT Installed", 500), // Requires a Signature or *Locator table
        //("RMCCPSearch", "NOT Installed", 600), // Requires the CCP_DRIVE property and a DrLocator table
        ("CostInitialize", "", 800),
        ("FileCost", "", 900),
        ("CostFinalize", "", 1000),
        //("MigrateFeatureStates", "", 1200),
        ("WelcomeDialog", "NOT Installed", 1230),
        ("RemoveDialog", "Installed", 1240),
        ("ProgressDialog", "", 1280),
        ("ExecuteAction", "", 1300),
    ];
    for action in actions {
        rows.push(vec![
            msi::Value::Str(action.0.to_string()),
            if !action.1.is_empty() {
                msi::Value::Str(action.1.to_string())
            } else {
                msi::Value::Null
            },
            msi::Value::Int(action.2),
        ]);
    }
    package.insert_rows(msi::Insert::into("InstallUISequence").rows(rows))?;
    Ok(())
}

fn create_dialog_table(package: &mut Package, _cabinets: &[CabinetInfo]) -> crate::Result<()> {
    package.create_table(
        "Dialog",
        vec![
            msi::Column::build("Dialog").primary_key().id_string(72),
            msi::Column::build("HCentering").range(0, 100).int16(),
            msi::Column::build("VCentering").range(0, 100).int16(),
            msi::Column::build("Width").range(0, 0x7fff).int16(),
            msi::Column::build("Height").range(0, 0x7fff).int16(),
            msi::Column::build("Attributes")
                .nullable()
                .range(-4, 0x7fffffff)
                .int32(),
            msi::Column::build("Title")
                .nullable()
                .category(msi::Category::Formatted)
                .string(128),
            msi::Column::build("Control_First")
                .category(msi::Category::Identifier)
                .string(50),
            msi::Column::build("Control_Default")
                .nullable()
                .category(msi::Category::Identifier)
                .string(50),
            msi::Column::build("Control_Cancel")
                .nullable()
                .category(msi::Category::Identifier)
                .string(50),
        ],
    )?;
    let mut rows = Vec::new();
    type DialogTableEntry<'a> = (
        &'a str,
        i32,
        i32,
        i32,
        i32,
        i32,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
    );
    #[rustfmt::skip]
    let actions: [DialogTableEntry; 6] = [
        ("WelcomeDialog", 50, 50, 370, 270, 3, "[ProductName] Setup", "WelcomeInstall", "WelcomeInstall", "WelcomeInstall"),
        ("RemoveDialog", 50, 50, 370, 270, 3, "[ProductName] Setup", "RemoveRemove", "RemoveRemove", "RemoveRemove"),
        ("CancelDialog", 50, 10, 260, 85, 3, "[ProductName] Setup", "CancelNo", "CancelNo", "CancelNo"),
        ("ProgressDialog", 50, 50, 370, 270, 1, "[ProductName] Setup", "ProgressCancel", "ProgressCancel", "ProgressCancel"),
        ("ExitDialog", 50, 50, 370, 270, 3, "[ProductName] Setup", "ExitFinish", "ExitFinish", "ExitFinish"),
        ("FatalErrorDialog", 50, 50, 370, 270, 3, "[ProductName] Setup", "FatalFinish", "FatalFinish", "FatalFinish"),
    ];
    for action in actions {
        rows.push(vec![
            msi::Value::Str(action.0.to_string()),
            msi::Value::Int(action.1),
            msi::Value::Int(action.2),
            msi::Value::Int(action.3),
            msi::Value::Int(action.4),
            msi::Value::Int(action.5),
            msi::Value::Str(action.6.to_string()),
            msi::Value::Str(action.7.to_string()),
            if !action.8.is_empty() {
                msi::Value::Str(action.8.to_string())
            } else {
                msi::Value::Null
            },
            if !action.9.is_empty() {
                msi::Value::Str(action.9.to_string())
            } else {
                msi::Value::Null
            },
        ]);
    }
    package.insert_rows(msi::Insert::into("Dialog").rows(rows))?;
    Ok(())
}

fn create_control_table(package: &mut Package, _cabinets: &[CabinetInfo]) -> crate::Result<()> {
    package.create_table(
        "Control",
        vec![
            msi::Column::build("Dialog_").primary_key().id_string(72),
            msi::Column::build("Control").primary_key().id_string(50),
            msi::Column::build("Type").id_string(20),
            msi::Column::build("X").range(0, 0x7fff).int16(),
            msi::Column::build("Y").range(0, 0x7fff).int16(),
            msi::Column::build("Width").range(0, 0x7fff).int16(),
            msi::Column::build("Height").range(0, 0x7fff).int16(),
            msi::Column::build("Attributes")
                .nullable()
                .range(-4, 0x7fffffff)
                .int32(),
            msi::Column::build("Property").nullable().id_string(50),
            msi::Column::build("Text")
                .nullable()
                .localizable()
                .formatted_string(0),
            msi::Column::build("Control_Next").nullable().id_string(50),
            msi::Column::build("Help")
                .nullable()
                .localizable()
                .category(msi::Category::Text)
                .string(50),
        ],
    )?;
    let mut rows = Vec::new();
    type ControlTableEntry<'a> = (
        &'a str,
        &'a str,
        &'a str,
        i32,
        i32,
        i32,
        i32,
        i32,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
    );
    #[rustfmt::skip]
    let actions: [ControlTableEntry; 38] = [
        ("WelcomeDialog", "WelcomeDescription", "Text", 135, 70, 220, 50, 196611, "", "{\\DefaultFont}This will install [ProductName] on your computer. Click Install to continue or Cancel to exit the installer.", "", ""),
        ("WelcomeDialog", "WelcomeTitle", "Text", 135, 20, 220, 60, 196611, "", "{\\TitleFont}Welcome to the [ProductName] setup wizard", "", ""),
        ("WelcomeDialog", "WelcomeCancel", "PushButton", 304, 243, 56, 17, 3, "", "Cancel", "WelcomeBack", ""),
        //("WelcomeDialog", "WelcomeBitmap", "Bitmap", 0, 0, 370, 234, 1, "", "[DialogBitmap]", "WelcomeBack", ""),
        ("WelcomeDialog", "WelcomeBack", "PushButton", 180, 243, 56, 17, 1, "", "Back", "WelcomeInstall", ""),
        ("WelcomeDialog", "WelcomeBottomLine", "Line", 0, 234, 370, 0, 1, "", "", "", ""),
        ("WelcomeDialog", "WelcomeInstall", "PushButton", 236, 243, 56, 17, 3, "", "Install", "WelcomeCancel", ""),
        ("RemoveDialog", "RemoveDescription", "Text", 135, 70, 220, 50, 196611, "", "This will remove [ProductName] from your computer. Click Remove to continue or Cancel to exit the uninstaller.", "", ""),
        ("RemoveDialog", "RemoveTitle", "Text", 135, 20, 220, 60, 196611, "", "{\\TitleFont}Uninstall [ProductName]", "", ""),
        ("RemoveDialog", "RemoveCancel", "PushButton", 304, 243, 56, 17, 3, "", "Cancel", "RemoveBack", ""),
        //("RemoveDialog", "RemoveBitmap", "Bitmap", 0, 0, 370, 234, 1, "", "[DialogBitmap]", "RemoveBack", ""),
        ("RemoveDialog", "RemoveBack", "PushButton", 180, 243, 56, 17, 1, "", "Back", "RemoveRemove", ""),
        ("RemoveDialog", "RemoveBottomLine", "Line", 0, 234, 370, 0, 1, "", "", "", ""),
        ("RemoveDialog", "RemoveRemove", "PushButton", 236, 243, 56, 17, 3, "", "Remove", "RemoveCancel", ""),
        //("CancelDialog", "CancelIcon", "Icon", 15, 15, 24, 24, 5242881, "", "[InfoIcon]", "", "Information icon|"),
        ("CancelDialog", "CancelNo", "PushButton", 132, 57, 56, 17, 3, "", "Continue", "CancelYes", ""),
        ("CancelDialog", "CancelText", "Text", 48, 15, 194, 30, 3, "", "Do you want to abort [ProductName] [Text_action]?", "", ""),
        ("CancelDialog", "CancelYes", "PushButton", 72, 57, 56, 17, 3, "", "Abort", "CancelNo", ""),
        ("ProgressDialog", "ProgressTitle", "Text", 20, 15, 200, 15, 196611, "", "{\\BoldFont}[Text_Doing] [ProductName]", "", ""),
        //("ProgressDialog", "ProgressBannerBitmap", "Bitmap", 0, 0, 374, 44, 1, "", "[BannerBitmap]", "ProgressBack", ""),
        ("ProgressDialog", "ProgressCancel", "PushButton", 304, 243, 56, 17, 3, "", "Cancel", "ProgressBack", ""),
        ("ProgressDialog", "ProgressText", "Text", 35, 65, 300, 25, 3, "", "Please wait while [ProductName] is [Text_done]. This may take several minutes.", "", ""),
        ("ProgressDialog", "ProgressActionText", "Text", 70, 105, 265, 15, 3, "", "", "", ""),
        ("ProgressDialog", "ProgressBack", "PushButton", 180, 243, 56, 17, 1, "", "Back", "ProgressNext", ""),
        ("ProgressDialog", "ProgressBottomLine", "Line", 0, 234, 370, 0, 1, "", "", "", ""),
        ("ProgressDialog", "ProgressNext", "PushButton", 236, 243, 56, 17, 1, "", "Next", "ProgressCancel", ""),
        ("ProgressDialog", "ProgressBannerLine", "Line", 0, 44, 370, 0, 1, "", "", "", ""),
        ("ProgressDialog", "ProgressProgressBar", "ProgressBar", 35, 125, 300, 10, 65537, "", "Progress done", "", ""),
        ("ProgressDialog", "ProgressStatusLabel", "Text", 35, 105, 35, 10, 3, "", "Status:", "", ""),
        ("ExitDialog", "ExitDescription", "Text", 135, 70, 220, 20, 196611, "", "Click the Finish button to exit the [Text_agent].", "", ""),
        ("ExitDialog", "ExitTitle", "Text", 135, 20, 220, 60, 196611, "", "{\\TitleFont}[ProductName] [Text_action] complete", "", ""),
        ("ExitDialog", "ExitCancel", "PushButton", 304, 243, 56, 17, 1, "", "Cancel", "ExitBack", ""),
        //("ExitDialog", "ExitBitmap", "Bitmap", 0, 0, 370, 234, 1, "", "[DialogBitmap]", "ExitBack", ""),
        ("ExitDialog", "ExitBack", "PushButton", 180, 243, 56, 17, 1, "", "Back", "ExitFinish", ""),
        ("ExitDialog", "ExitBottomLine", "Line", 0, 234, 370, 0, 1, "", "", "", ""),
        ("ExitDialog", "ExitFinish", "PushButton", 236, 243, 56, 17, 3, "", "Finish", "ExitCancel", ""),
        ("FatalErrorDialog", "FatalTitle", "Text", 135, 20, 220, 60, 196611, "", "{\\TitleFont}[ProductName] [Text_agent] ended prematurely", "", ""),
        ("FatalErrorDialog", "FatalCancel", "PushButton", 304, 243, 56, 17, 1, "", "Cancel", "FatalBack", ""),
        //("FatalErrorDialog", "FatalBitmap", "Bitmap", 0, 0, 370, 234, 1, "", "[DialogBitmap]", "FatalBack", ""),
        ("FatalErrorDialog", "FatalBack", "PushButton", 180, 243, 56, 17, 1, "", "Back", "FatalFinish", ""),
        ("FatalErrorDialog", "FatalBottomLine", "Line", 0, 234, 370, 0, 1, "", "", "", ""),
        ("FatalErrorDialog", "FatalFinish", "PushButton", 236, 243, 56, 17, 3, "", "Finish", "FatalCancel", ""),
        ("FatalErrorDialog", "FatalDescription1", "Text", 135, 70, 220, 40, 196611, "", "[ProductName] [Text_action] ended because of an error. The program has not been installed. This installer can be run again at a later time.", "", ""),
        ("FatalErrorDialog", "FatalDescription2", "Text", 135, 115, 220, 20, 196611, "", "Click the Finish button to exit the [Text_agent].", "", ""),
    ];
    for action in actions {
        rows.push(vec![
            msi::Value::Str(action.0.to_string()),
            msi::Value::Str(action.1.to_string()),
            msi::Value::Str(action.2.to_string()),
            msi::Value::Int(action.3),
            msi::Value::Int(action.4),
            msi::Value::Int(action.5),
            msi::Value::Int(action.6),
            msi::Value::Int(action.7),
            if !action.8.is_empty() {
                msi::Value::Str(action.8.to_string())
            } else {
                msi::Value::Null
            },
            if !action.9.is_empty() {
                msi::Value::Str(action.9.to_string())
            } else {
                msi::Value::Null
            },
            if !action.10.is_empty() {
                msi::Value::Str(action.10.to_string())
            } else {
                msi::Value::Null
            },
            if !action.11.is_empty() {
                msi::Value::Str(action.11.to_string())
            } else {
                msi::Value::Null
            },
        ]);
    }
    package.insert_rows(msi::Insert::into("Control").rows(rows))?;
    Ok(())
}

fn create_control_event_table(
    package: &mut Package,
    _cabinets: &[CabinetInfo],
) -> crate::Result<()> {
    package.create_table(
        "ControlEvent",
        vec![
            msi::Column::build("Dialog_").primary_key().id_string(72),
            msi::Column::build("Control_").primary_key().id_string(50),
            msi::Column::build("Event")
                .primary_key()
                .formatted_string(50),
            msi::Column::build("Argument")
                .primary_key()
                .formatted_string(255),
            msi::Column::build("Condition")
                .primary_key()
                .nullable()
                .category(msi::Category::Condition)
                .string(255),
            msi::Column::build("Ordering")
                .nullable()
                .range(0, 0x7fffffff)
                .int16(),
        ],
    )?;
    let mut rows = Vec::new();
    #[rustfmt::skip]
    let actions: [(&str, &str, &str, &str, &str, i32); 21] = [
        ("WelcomeDialog", "WelcomeCancel", "SpawnDialog", "CancelDialog", "1", 0),
        ("WelcomeDialog", "WelcomeInstall", "[Mode]", "Install", "1", 1),
        ("WelcomeDialog", "WelcomeInstall", "[Text_action]", "installation", "1", 2),
        ("WelcomeDialog", "WelcomeInstall", "[Text_agent]", "installer", "1", 3),
        ("WelcomeDialog", "WelcomeInstall", "[Text_Doing]", "Installing", "1", 4),
        ("WelcomeDialog", "WelcomeInstall", "[Text_done]", "installed", "1", 5),
        ("WelcomeDialog", "WelcomeInstall", "EndDialog", "Return", "1", 6),
        ("RemoveDialog", "RemoveCancel", "[Text_action]", "removal", "1", 7),
        ("RemoveDialog", "RemoveCancel", "SpawnDialog", "CancelDialog", "1", 8),
        ("RemoveDialog", "RemoveRemove", "[REMOVE]", "ALL", "1", 9),
        ("RemoveDialog", "RemoveRemove", "[Mode]", "Remove", "1", 10),
        ("RemoveDialog", "RemoveRemove", "[Text_action]", "removal", "1", 11),
        ("RemoveDialog", "RemoveRemove", "[Text_agent]", "uninstaller", "1", 12),
        ("RemoveDialog", "RemoveRemove", "[Text_Doing]", "Removing", "1", 13),
        ("RemoveDialog", "RemoveRemove", "[Text_done]", "uninstalled", "1", 14),
        ("RemoveDialog", "RemoveRemove", "EndDialog", "Return", "1", 15),
        ("CancelDialog", "CancelNo", "EndDialog", "Return", "1", 16),
        ("CancelDialog", "CancelYes", "EndDialog", "Exit", "1", 17),
        ("ProgressDialog", "ProgressCancel", "SpawnDialog", "CancelDialog", "1", 18),
        ("ExitDialog", "ExitFinish", "EndDialog", "Return", "1", 19),
        ("FatalErrorDialog", "FatalFinish", "EndDialog", "Exit", "1", 20),
    ];
    for action in actions {
        rows.push(vec![
            msi::Value::Str(action.0.to_string()),
            msi::Value::Str(action.1.to_string()),
            msi::Value::Str(action.2.to_string()),
            msi::Value::Str(action.3.to_string()),
            msi::Value::Str(action.4.to_string()),
            msi::Value::Int(action.5),
        ]);
    }
    package.insert_rows(msi::Insert::into("ControlEvent").rows(rows))?;
    Ok(())
}

fn create_event_mapping_table(
    package: &mut Package,
    _cabinets: &[CabinetInfo],
) -> crate::Result<()> {
    package.create_table(
        "EventMapping",
        vec![
            msi::Column::build("Dialog_").primary_key().id_string(72),
            msi::Column::build("Control_").primary_key().id_string(50),
            msi::Column::build("Event").primary_key().id_string(50),
            msi::Column::build("Attribute")
                .category(msi::Category::Identifier)
                .string(50),
        ],
    )?;
    let mut rows = Vec::new();
    #[rustfmt::skip]
    let actions: [(&str, &str, &str, &str); 2] = [
        ("ProgressDialog", "ProgressActionText", "ActionText", "Text"),
        ("ProgressDialog", "ProgressProgressBar", "SetProgress", "Progress"),
    ];
    for action in actions {
        rows.push(vec![
            msi::Value::Str(action.0.to_string()),
            msi::Value::Str(action.1.to_string()),
            msi::Value::Str(action.2.to_string()),
            msi::Value::Str(action.3.to_string()),
        ]);
    }
    package.insert_rows(msi::Insert::into("EventMapping").rows(rows))?;
    Ok(())
}

fn create_text_style_table(package: &mut Package, _cabinets: &[CabinetInfo]) -> crate::Result<()> {
    package.create_table(
        "TextStyle",
        vec![
            msi::Column::build("TextStyle").primary_key().id_string(72),
            msi::Column::build("FaceName")
                .category(msi::Category::Text)
                .string(32),
            msi::Column::build("Size").range(0, 0x7fff).int16(),
            msi::Column::build("Color")
                .nullable()
                .range(0, 0xffffff)
                .int32(),
            msi::Column::build("StyleBits")
                .nullable()
                .range(0, 15)
                .int16(),
        ],
    )?;
    let mut rows = Vec::new();
    let actions: [(&str, &str, i32, i32, i32); 3] = [
        ("DefaultFont", "Tahoma", 10, 0, 0),
        ("BoldFont", "Tahoma", 10, 0, 1),
        ("TitleFont", "Verdana", 14, 0, 1),
    ];
    for action in actions {
        rows.push(vec![
            msi::Value::Str(action.0.to_string()),
            msi::Value::Str(action.1.to_string()),
            msi::Value::Int(action.2),
            msi::Value::Int(action.3),
            msi::Value::Int(action.4),
        ]);
    }
    package.insert_rows(msi::Insert::into("TextStyle").rows(rows))?;
    Ok(())
}

fn create_app_icon<W: Write>(writer: &mut W, settings: &Settings) -> crate::Result<()> {
    // Prefer ICO files.
    for icon_path in settings.icon_files() {
        let icon_path = icon_path?;
        if icon_path.extension() == Some(OsStr::new("ico")) {
            io::copy(&mut fs::File::open(icon_path)?, writer)?;
            return Ok(());
        }
    }
    // Encode PNG (and other formats supported by `image`) as a real ICO.
    for icon_path in settings.icon_files() {
        let icon_path = icon_path?;
        if icon_path.extension() == Some(OsStr::new("png")) {
            use image::ImageEncoder;
            let image = image::open(&icon_path)?;
            image::codecs::ico::IcoEncoder::new(writer).write_image(
                image.as_bytes(),
                image.width(),
                image.height(),
                image.color().into(),
            )?;
            return Ok(());
        }
    }
    // TODO: convert svg to appropriate format?
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cli;
    use clap::Parser;
    use std::path::PathBuf;

    /// `bundle_project` writes to a fixed output path, so a test that builds
    /// the bundle must not overlap with one that reads it: a concurrent
    /// rebuild truncates the file another test is in the middle of reading.
    static BUNDLE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Hold [`BUNDLE_LOCK`] for the duration of a test that builds (or reads)
    /// the shared bundle output.  A poisoned lock only means another test
    /// failed, so carry on with the remaining state.
    fn lock_bundle() -> std::sync::MutexGuard<'static, ()> {
        BUNDLE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Settings for the `multi-bin` fixture, with the dummy executables that
    /// `CARGO_BUNDLE_SKIP_BUILD` expects already in place.
    fn fixture_settings(format: &str) -> Settings {
        fixture_settings_in("multi-bin", format)
    }

    /// Settings for the named fixture under `tests/fixtures`, with the dummy
    /// executables that `CARGO_BUNDLE_SKIP_BUILD` expects already in place.
    fn fixture_settings_in(fixture: &str, format: &str) -> Settings {
        let cli = Cli::try_parse_from(["cargo-bundle", "--format", format]).unwrap();
        let current_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture);
        let settings = Settings::new(current_dir, &cli).unwrap();
        for executable in settings.executables() {
            if !executable.path().exists() {
                if let Some(parent) = executable.path().parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(executable.path(), b"dummy binary content").unwrap();
            }
        }
        settings
    }

    /// One column of a table, rendered as strings.
    fn column(package: &mut Package, table: &str, index: usize) -> Vec<String> {
        package
            .select_rows(msi::Select::table(table))
            .unwrap()
            .map(|row| match &row[index] {
                msi::Value::Str(value) => value.clone(),
                msi::Value::Int(value) => value.to_string(),
                msi::Value::Null => String::new(),
                msi::Value::Binary => String::new(),
            })
            .collect()
    }

    fn cell(row: &msi::Row, index: usize) -> String {
        match &row[index] {
            msi::Value::Str(value) => value.clone(),
            msi::Value::Int(value) => value.to_string(),
            _ => String::new(),
        }
    }

    /// The value of a `Property` table row, if the property is set.
    fn property(package: &mut Package, name: &str) -> Option<String> {
        package
            .select_rows(msi::Select::table("Property"))
            .unwrap()
            .find(|row| cell(row, 0) == name)
            .map(|row| cell(&row, 1))
    }

    /// Action name to sequence number for a sequence table.
    fn sequence(package: &mut Package, table: &str) -> std::collections::HashMap<String, i32> {
        package
            .select_rows(msi::Select::table(table))
            .unwrap()
            .map(|row| (cell(&row, 0), int_cell(&row, 2)))
            .collect()
    }

    fn int_cell(row: &msi::Row, index: usize) -> i32 {
        match &row[index] {
            msi::Value::Int(value) => *value,
            other => panic!("expected an integer, got {other:?}"),
        }
    }

    #[test]
    fn msi_installs_executables_gui_shortcuts_and_services() {
        let _guard = lock_bundle();
        let settings = fixture_settings("msi");
        let paths = bundle_project(&settings).unwrap();
        let msi_path = paths.first().expect("expected an MSI bundle");
        let mut package = msi::open(msi_path).unwrap();

        // Every entry of `bins` is installed: the `File` table keeps the
        // real name in `FileName` and an identifier-safe key in `File`.
        let file_keys = column(&mut package, "File", 0);
        let file_names = column(&mut package, "File", 2);
        for name in ["multibin.exe", "multibin-tool.exe", "multibin-helper.exe"] {
            assert!(
                file_names.iter().any(|file| file == name),
                "{name} missing from the File table: {file_names:?}"
            );
        }
        for key in &file_keys {
            assert!(
                !key.contains('-'),
                "file keys must be valid identifiers: {file_keys:?}"
            );
        }

        // Both GUI executables get a Start Menu and a Desktop shortcut, and
        // the installer appends the `.lnk` extension itself.
        let shortcut_names = column(&mut package, "Shortcut", 2);
        assert_eq!(
            shortcut_names.len(),
            4,
            "expected two shortcuts per GUI executable: {shortcut_names:?}"
        );
        for name in &shortcut_names {
            assert!(
                !name.ends_with(".lnk"),
                "the Shortcut table must not contain the .lnk extension: {name}"
            );
        }
        let shortcut_dirs = column(&mut package, "Shortcut", 1);
        assert_eq!(
            shortcut_dirs
                .iter()
                .filter(|dir| *dir == "ProgramMenuDir")
                .count(),
            2
        );
        assert_eq!(
            shortcut_dirs
                .iter()
                .filter(|dir| *dir == "DesktopFolder")
                .count(),
            2
        );
        let shortcut_targets = column(&mut package, "Shortcut", 4);
        assert!(
            shortcut_targets
                .iter()
                .any(|target| target == "[#multibin.exe]")
        );
        assert!(
            shortcut_targets
                .iter()
                .any(|target| target == "[#multibin_tool.exe]")
        );
        // The non-GUI executable gets no shortcut of its own.
        assert!(
            !shortcut_targets
                .iter()
                .any(|target| target.contains("helper"))
        );

        // The Start Menu subfolder is created and removed again.
        let directories = column(&mut package, "Directory", 0);
        for dir in ["ProgramMenuFolder", "DesktopFolder", "ProgramMenuDir"] {
            assert!(
                directories.iter().any(|entry| entry == dir),
                "{dir} missing from the Directory table"
            );
        }
        let created = column(&mut package, "CreateFolder", 0);
        assert!(created.iter().any(|entry| entry == "ProgramMenuDir"));

        // The service is installed with the values from the manifest.
        assert!(package.has_table("ServiceInstall"));
        assert!(package.has_table("ServiceControl"));
        let service_rows: Vec<_> = package
            .select_rows(msi::Select::table("ServiceInstall"))
            .unwrap()
            .collect();
        assert_eq!(service_rows.len(), 1);
        let service = &service_rows[0];
        assert_eq!(cell(service, 1), "multibin-worker");
        assert_eq!(cell(service, 2), "MultiBin Worker");
        assert_eq!(int_cell(service, 3), 0x10, "ownProcess");
        assert_eq!(int_cell(service, 4), 2, "auto start");
        assert_eq!(int_cell(service, 5), 1 | 0x08000, "normal + vital");
        assert_eq!(
            cell(service, 7),
            "RpcSs[~]+LoadOrderGroup[~][~]",
            "dependencies"
        );
        assert_eq!(cell(service, 10), "--service", "arguments");
        assert_eq!(cell(service, 12), "The MultiBin worker", "description");

        // The service is bound to the component whose key path is the
        // executable that hosts it.
        let component = cell(service, 11);
        let key_paths = column(&mut package, "Component", 5);
        let components = column(&mut package, "Component", 0);
        let index = components
            .iter()
            .position(|entry| entry == &component)
            .unwrap_or_else(|| panic!("component {component} does not exist"));
        assert_eq!(key_paths[index], "multibin_helper.exe");

        let control_rows: Vec<_> = package
            .select_rows(msi::Select::table("ServiceControl"))
            .unwrap()
            .collect();
        assert_eq!(control_rows.len(), 1);
        assert_eq!(cell(&control_rows[0], 1), "multibin-worker");
        assert_eq!(
            int_cell(&control_rows[0], 2),
            0x001 | 0x002 | 0x020 | 0x080,
            "start and stop on install, stop and remove on uninstall"
        );

        // The standard actions that process those tables are sequenced.
        let actions = column(&mut package, "InstallExecuteSequence", 0);
        for action in [
            "StopServices",
            "DeleteServices",
            "InstallServices",
            "StartServices",
            "RemoveShortcuts",
            "CreateShortcuts",
        ] {
            assert!(
                actions.iter().any(|entry| entry == action),
                "{action} missing from the InstallExecuteSequence table"
            );
        }
    }

    #[test]
    fn remove_button_requests_complete_removal() {
        let _guard = lock_bundle();
        let settings = fixture_settings("msi");
        let paths = bundle_project(&settings).unwrap();
        let mut package = msi::open(paths.first().unwrap()).unwrap();
        let events: Vec<_> = package
            .select_rows(msi::Select::table("ControlEvent"))
            .unwrap()
            .filter(|row| cell(row, 0) == "RemoveDialog" && cell(row, 1) == "RemoveRemove")
            .collect();

        let remove = events
            .iter()
            .find(|row| cell(row, 2) == "[REMOVE]")
            .expect("Remove must set the REMOVE property");
        assert_eq!(cell(remove, 3), "ALL");
        let end = events
            .iter()
            .find(|row| cell(row, 2) == "EndDialog")
            .expect("Remove must close its dialog");
        assert!(
            int_cell(remove, 5) < int_cell(end, 5),
            "REMOVE=ALL must be set before ExecuteAction runs"
        );
    }

    #[test]
    fn dialog_controls_fit_within_dialog_bounds() {
        let _guard = lock_bundle();
        let settings = fixture_settings("msi");
        let paths = bundle_project(&settings).unwrap();
        let mut package = msi::open(paths.first().unwrap()).unwrap();
        let dialogs: std::collections::HashMap<_, _> = package
            .select_rows(msi::Select::table("Dialog"))
            .unwrap()
            .map(|row| (cell(&row, 0), (int_cell(&row, 3), int_cell(&row, 4))))
            .collect();

        for row in package.select_rows(msi::Select::table("Control")).unwrap() {
            let dialog = cell(&row, 0);
            let control = cell(&row, 1);
            let (dialog_width, dialog_height) = dialogs[&dialog];
            assert!(
                int_cell(&row, 3) + int_cell(&row, 5) <= dialog_width,
                "{dialog}.{control} extends past the right edge"
            );
            assert!(
                int_cell(&row, 4) + int_cell(&row, 6) <= dialog_height,
                "{dialog}.{control} extends past the bottom edge"
            );
        }
    }

    #[test]
    fn file_versions_have_four_numeric_components() {
        assert_eq!(msi_file_version("1.2.3"), "1.2.3.0");
        assert_eq!(msi_file_version("1.2.3.4-beta.1+build.5"), "1.2.3.4");
        assert_eq!(format_windows_version(0x0001_0002, 0x0003_0004), "1.2.3.4");

        let directory = tempfile::tempdir().unwrap();
        let data_file = directory.path().join("settings.json");
        std::fs::write(&data_file, b"{}").unwrap();
        assert_eq!(bundled_file_version(&data_file, "1.2.3").unwrap(), None);
    }

    #[test]
    fn unversioned_executables_use_the_bundle_version() {
        let _guard = lock_bundle();
        let settings = fixture_settings("msi");
        let paths = bundle_project(&settings).unwrap();
        let mut package = msi::open(paths.first().unwrap()).unwrap();
        let expected = msi_file_version(&settings.version_string().to_string());

        for row in package.select_rows(msi::Select::table("File")).unwrap() {
            assert_eq!(
                cell(&row, 4),
                expected,
                "{} must outrank the previous bundle during a major upgrade",
                cell(&row, 2)
            );
        }
    }

    /// The generated package must be able to upgrade an already installed
    /// version of itself: a stable UpgradeCode, an Upgrade table that matches
    /// any previous version, the find/remove actions scheduled so the old
    /// product (and its services) is gone before the new one installs, and a
    /// ProductCode that changes with the version.
    #[test]
    fn major_upgrade_support() {
        let _guard = lock_bundle();
        let settings = fixture_settings("msi");
        let paths = bundle_project(&settings).unwrap();
        let msi_path = paths.first().expect("expected an MSI bundle");
        let mut package = msi::open(msi_path).unwrap();

        // Per-machine by default: that is what makes the installer prompt for
        // elevation (UAC) instead of failing with 1303/1603.
        assert_eq!(
            property(&mut package, "ALLUSERS").as_deref(),
            Some("1"),
            "MSIs must require elevation unless opted out"
        );

        let upgrade_code =
            property(&mut package, "UpgradeCode").expect("UpgradeCode property missing");

        // With no `upgrade_code` configured, the GUID is derived from the
        // bundle name and its authors - the identity that must not change
        // while the product line is alive.
        let derived = Uuid::new_v5(&Uuid::from_bytes(UUID_NAMESPACE), b"MultiBinMultiBin");
        assert_eq!(
            upgrade_code,
            format!("{{{derived}}}").to_uppercase(),
            "the UpgradeCode must be derived from the bundle identity"
        );

        // The Upgrade table is what FindRelatedProducts matches on.
        assert!(package.has_table("Upgrade"), "Upgrade table missing");
        let upgrade_rows: Vec<_> = package
            .select_rows(msi::Select::table("Upgrade"))
            .unwrap()
            .collect();
        assert_eq!(upgrade_rows.len(), 1, "expected exactly one Upgrade row");
        let row = &upgrade_rows[0];
        assert_eq!(
            cell(row, 0),
            upgrade_code,
            "the Upgrade row must match the UpgradeCode property"
        );
        // Version bounds inclusive on both ends, covering every version.
        assert_eq!(cell(row, 1), "0.0.0.0");
        assert_eq!(cell(row, 2), "255.255.65535");
        assert_eq!(int_cell(row, 4), 0x100 | 0x200);
        // A null `Remove` removes the whole related product (REMOVE=ALL).
        assert!(matches!(row[5], msi::Value::Null));
        let action_property = cell(row, 6);
        assert!(
            !action_property.is_empty(),
            "ActionProperty must name the property FindRelatedProducts fills"
        );
        let secure = property(&mut package, "SecureCustomProperties")
            .expect("SecureCustomProperties property missing");
        assert!(
            secure.split(';').any(|name| name == action_property),
            "{action_property} missing from SecureCustomProperties: {secure}"
        );

        // The ProductCode is scoped to the version: rebuilding after a version
        // bump must yield a different ProductCode, otherwise the new MSI could
        // not recognise the installed one as a related product.
        let namespace = Uuid::from_bytes(UUID_NAMESPACE);
        let identity_only = Uuid::new_v5(&namespace, settings.bundle_identifier().as_bytes());
        let product_code = property(&mut package, "ProductCode").expect("ProductCode missing");
        let product_code = Uuid::parse_str(product_code.trim_matches(['{', '}']))
            .expect("ProductCode must be a GUID");
        assert_ne!(
            product_code, identity_only,
            "ProductCode must change with the version"
        );
        assert_eq!(product_code, generate_package_guid(&settings));

        // Sequence: find related products early, then remove them between
        // InstallValidate and InstallInitialize - i.e. before the new
        // version's services are stopped, installed and started.
        let execute = sequence(&mut package, "InstallExecuteSequence");
        assert_eq!(execute["FindRelatedProducts"], 200);
        let remove = execute["RemoveExistingProducts"];
        let validate = execute["InstallValidate"];
        let initialize = execute["InstallInitialize"];
        assert!(
            validate < remove && remove < initialize,
            "RemoveExistingProducts must run between InstallValidate ({validate}) and \
             InstallInitialize ({initialize}), got {remove}"
        );
        for action in [
            "StopServices",
            "DeleteServices",
            "InstallServices",
            "StartServices",
        ] {
            assert!(
                remove < execute[action],
                "{action} must run after RemoveExistingProducts so the previous \
                 version's services are stopped before the new ones start"
            );
        }
        assert_eq!(
            sequence(&mut package, "InstallUISequence")["FindRelatedProducts"],
            200
        );
    }

    /// `[package.metadata.bundle.msi] elevate = false` writes a per-user
    /// package: without `ALLUSERS` the installer runs in the per-user
    /// context and never prompts for elevation.
    #[test]
    fn msi_can_opt_out_of_elevation() {
        let _guard = lock_bundle();
        let settings = fixture_settings_in("msi-per-user", "msi");
        let paths = bundle_project(&settings).unwrap();
        let msi_path = paths.first().expect("expected an MSI bundle");
        let mut package = msi::open(msi_path).unwrap();

        assert_eq!(
            property(&mut package, "ALLUSERS"),
            None,
            "elevate = false must not set ALLUSERS"
        );
    }

    /// `[package.metadata.bundle.msi] upgrade_code` pins the UpgradeCode
    /// instead of deriving one from the name and authors: both the
    /// `UpgradeCode` property and the `Upgrade` row must carry exactly the
    /// configured GUID, or the package would stop recognising the versions
    /// it is meant to upgrade.
    #[test]
    fn msi_honours_a_configured_upgrade_code() {
        let _guard = lock_bundle();
        let settings = fixture_settings_in("msi-upgrade-code", "msi");
        let paths = bundle_project(&settings).unwrap();
        let msi_path = paths.first().expect("expected an MSI bundle");
        let mut package = msi::open(msi_path).unwrap();

        let configured = "{7C9E6679-70C1-4D86-A234-2A0C8B0A4C9E}";
        assert_eq!(
            property(&mut package, "UpgradeCode").as_deref(),
            Some(configured),
            "the UpgradeCode property must be the configured GUID"
        );

        let rows: Vec<_> = package
            .select_rows(msi::Select::table("Upgrade"))
            .unwrap()
            .collect();
        assert_eq!(rows.len(), 1, "expected exactly one Upgrade row");
        assert_eq!(
            cell(&rows[0], 0),
            configured,
            "the Upgrade row must match the configured UpgradeCode"
        );
    }

    /// Windows Installer rejects standard tables whose composite primary
    /// keys do not match the documented schema (error 2229).  Check the key
    /// bit in `_Columns` directly rather than relying on an external MSI.
    #[test]
    fn standard_dialog_tables_have_the_documented_keys() {
        const KEY_BIT: i32 = 0x2000;
        const LOCALIZABLE_BIT: i32 = 0x0200;

        let _guard = lock_bundle();
        let settings = fixture_settings("msi");
        let paths = bundle_project(&settings).unwrap();
        let mut package = msi::open(paths.first().unwrap()).unwrap();
        let columns: Vec<_> = package
            .select_rows(msi::Select::table("_Columns"))
            .unwrap()
            .map(|row| (cell(&row, 0), cell(&row, 2), int_cell(&row, 3)))
            .collect();

        let tables: [(&str, &[&str]); 4] = [
            ("Control", &["Dialog_", "Control"]),
            (
                "ControlEvent",
                &["Dialog_", "Control_", "Event", "Argument", "Condition"],
            ),
            ("EventMapping", &["Dialog_", "Control_", "Event"]),
            ("CreateFolder", &["Directory_", "Component_"]),
        ];
        for (table, keys) in tables {
            for (_, name, type_bits) in columns.iter().filter(|(t, _, _)| t == table) {
                assert_eq!(
                    type_bits & KEY_BIT != 0,
                    keys.contains(&name.as_str()),
                    "unexpected primary-key flag for {table}.{name}: {type_bits:#x}"
                );
            }
        }

        // Control.Text and Control.Help must also be localizable; omitting
        // this bit still produces error 2229 for the dialog's Control view.
        for name in ["Text", "Help"] {
            let type_bits = columns
                .iter()
                .find(|(table, column, _)| table == "Control" && column == name)
                .map(|(_, _, type_bits)| *type_bits)
                .unwrap_or_else(|| panic!("Control.{name} is missing"));
            assert_ne!(
                type_bits & LOCALIZABLE_BIT,
                0,
                "Control.{name} must be localizable"
            );
        }
    }

    /// Every non-empty Control_Next chain on a dialog must be one complete
    /// cycle.  Broken chains fail at runtime with error 2809; two controls
    /// pointing at the same successor fail with error 2810.
    #[test]
    fn dialog_control_next_pointers_form_single_cycles() {
        let _guard = lock_bundle();
        let settings = fixture_settings("msi");
        let paths = bundle_project(&settings).unwrap();
        let mut package = msi::open(paths.first().unwrap()).unwrap();
        let mut dialogs: std::collections::HashMap<
            String,
            std::collections::HashMap<String, String>,
        > = std::collections::HashMap::new();
        for row in package.select_rows(msi::Select::table("Control")).unwrap() {
            let next = cell(&row, 10);
            if !next.is_empty() {
                dialogs
                    .entry(cell(&row, 0))
                    .or_default()
                    .insert(cell(&row, 1), next);
            }
        }

        assert_eq!(dialogs.len(), 6, "every dialog needs a tab-order cycle");
        for (dialog, pointers) in dialogs {
            let start = pointers.keys().next().expect("dialog has no pointers");
            let mut current = start.clone();
            let mut visited = std::collections::HashSet::new();
            loop {
                assert!(
                    visited.insert(current.clone()),
                    "{dialog}: Control_Next enters a cycle before returning to {start}"
                );
                current = pointers
                    .get(&current)
                    .unwrap_or_else(|| panic!("{dialog}: {current} has no outgoing pointer"))
                    .clone();
                if &current == start {
                    break;
                }
            }
            assert_eq!(
                visited.len(),
                pointers.len(),
                "{dialog}: Control_Next pointers do not form one cycle"
            );
        }
    }
}
