use super::license_rtf;
use super::settings::{ServiceSettings, Settings};
use super::signing;
use quick_xml::se::Serializer;
use serde::Serialize;
use std::path::{Path, PathBuf};

// A v4 UUID that was generated specifically for cargo-bundle, to be used as a
// namespace for generating v5 UUIDs from bundle identifier strings.
const UUID_NAMESPACE: uuid::Uuid = uuid::Uuid::from_bytes([
    0xfd, 0x85, 0x95, 0xa8, 0x17, 0xa3, 0x47, 0x4e, 0xa6, 0x16, 0x76, 0x14, 0x8d, 0xfa, 0x0c, 0x7b,
]);

pub fn bundle_project(settings: &Settings) -> crate::Result<Vec<PathBuf>> {
    let base_dir = settings
        .project_out_directory()
        .join("bundle")
        .join("wxsmsi");
    std::fs::create_dir_all(&base_dir)?;

    // Generate .wixproj file
    let wixproj_path = base_dir.join("installer.wixproj");
    std::fs::write(&wixproj_path, generate_wixproj_file(settings))?;

    // Generate .wxs file
    let wxs_path = base_dir.join("installer.wxs");
    generate_wxs_file(&wxs_path, settings)?;

    // Run dotnet build to generate MSI
    // For example: `dotnet build path/to/installer.wixproj -c Release`
    let configuration = match settings.build_profile() {
        "release" => "Release",
        _ => "Debug",
    };
    // Run dotnet build from the directory containing the wixproj file
    let output = std::process::Command::new("dotnet")
        .args(["build", "installer.wixproj", "-c", configuration])
        .current_dir(&base_dir)
        .output()?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow::anyhow!(
            "Failed to build MSI.\nWorking directory: {:?}\nStdout: {}\nStderr: {}",
            base_dir,
            stdout,
            stderr
        ));
    }

    let output_name = settings.package_name();
    let msi_path = base_dir
        .join("bin")
        .join(configuration)
        .join(format!("{output_name}.msi"));
    signing::sign_windows_artifact(settings, &msi_path)?;
    Ok(vec![msi_path])
}

fn generate_wixproj_file(settings: &Settings) -> String {
    let output_name = settings.package_name().to_string();

    let wix_project = WixProject {
        sdk: "WixToolset.Sdk/6.0.2".to_string(),
        property_group: PropertyGroup { output_name },
        item_group: ItemGroup {
            package_reference: PackageReference {
                include: "WixToolset.UI.wixext".to_string(),
                version: "6.0.2".to_string(),
            },
        },
    };

    // Serialize to XML
    let mut buffer = String::new();
    let mut serializer = Serializer::new(&mut buffer);
    serializer.indent(' ', 2);
    wix_project.serialize(serializer).unwrap();

    buffer
}

fn generate_wxs_file(wxs_path: &Path, settings: &Settings) -> crate::Result<()> {
    let product_name = settings.package_name();
    let version = sanitize_version_for_wix(&settings.version_string().to_string());
    let manufacturer = settings
        .authors_comma_separated()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| product_name.to_string());
    // An explicitly configured `[package.metadata.bundle.msi] upgrade_code`
    // pins the UpgradeCode; otherwise derive one from the bundle identifier
    // alone, which is required in every manifest.  Keep this in step with
    // the `msi` backend so both formats agree on the UpgradeCode.
    let upgrade_code = settings
        .msi_upgrade_code()
        .unwrap_or_else(|| {
            uuid::Uuid::new_v5(&UUID_NAMESPACE, settings.bundle_identifier().as_bytes())
        })
        .to_string()
        .to_uppercase();

    // Generate license RTF file
    let license_rtf_path = settings.project_out_directory().join("License.rtf");
    generate_license_rtf(&license_rtf_path, settings)?;

    // Build components from binary and resources
    let mut installfolder_components = Vec::new();
    let mut component_refs = Vec::new();
    let mut start_menu_components = Vec::new();
    let mut desktop_components = Vec::new();
    // The product icon is package-wide; shortcuts reference it only when
    // one was configured (otherwise Windows uses the target's own icon).
    let icon_path = get_icon_path(settings);
    let product_icon_id = "product_ico_id";
    let shortcut_icon = icon_path.as_ref().map(|_| product_icon_id.to_string());

    // A component per executable, plus a Start Menu shortcut for every GUI
    // executable so that each of them gets its own entry point, and a
    // Desktop shortcut for the executables whose table asks for one.
    for executable in settings.executables() {
        let file_id = sanitize_identifier(executable.file_name(), '_', false);
        // Every executable gets the same kind of component; none of them is
        // special.
        let component_id = format!("{file_id}_Component");
        installfolder_components.push(Component {
            id: Some(component_id.clone()),
            guid: Some("*".to_string()),
            file: Some(File {
                id: Some(file_id.clone()),
                source: executable.path().to_string_lossy().to_string(),
                key_path: Some("yes".to_string()),
            }),
            ..Component::default()
        });
        component_refs.push(ComponentRef { id: component_id });

        if !executable.is_gui() {
            continue;
        }
        let display_name = executable
            .display_name()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| executable.name())
            .to_string();
        let description = executable
            .description()
            .filter(|description| !description.is_empty())
            .map(str::to_string);
        let target = format!("[#{file_id}]");
        let registry_key = format!("Software\\{manufacturer}\\{product_name}");
        let registry_value = |name: &str| RegistryValue {
            root: "HKCU".to_string(),
            key: registry_key.clone(),
            name: name.to_string(),
            value_type: "integer".to_string(),
            value: "1".to_string(),
            key_path: "yes".to_string(),
        };
        start_menu_components.push(Component {
            id: Some(format!("{file_id}_StartMenuComponent")),
            guid: Some("*".to_string()),
            registry_value: Some(registry_value("installed")),
            shortcut: Some(Shortcut {
                id: format!("{file_id}_StartMenuShortcut"),
                name: display_name.clone(),
                description: description.clone(),
                target: target.clone(),
                icon: shortcut_icon.clone(),
                working_directory: "INSTALLDIR".to_string(),
            }),
            ..Component::default()
        });
        component_refs.push(ComponentRef {
            id: format!("{file_id}_StartMenuComponent"),
        });
        if executable.desktop_shortcut() {
            // A component of its own: the Desktop shortcut cannot share the
            // Start Menu component's registry key path.
            desktop_components.push(Component {
                id: Some(format!("{file_id}_DesktopComponent")),
                guid: Some("*".to_string()),
                registry_value: Some(RegistryValue {
                    root: "HKCU".to_string(),
                    key: registry_key.clone(),
                    name: "installed_desktop".to_string(),
                    value_type: "integer".to_string(),
                    value: "1".to_string(),
                    key_path: "yes".to_string(),
                }),
                shortcut: Some(Shortcut {
                    id: format!("{file_id}_DesktopShortcut"),
                    name: display_name.clone(),
                    description: description.clone(),
                    target: target.clone(),
                    icon: shortcut_icon.clone(),
                    working_directory: "INSTALLDIR".to_string(),
                }),
                ..Component::default()
            });
            component_refs.push(ComponentRef {
                id: format!("{file_id}_DesktopComponent"),
            });
        }
    }

    // Search for DLL files next to the selected executables and add them as
    // components.
    let executable_directories: std::collections::BTreeSet<PathBuf> = settings
        .executables()
        .iter()
        .filter_map(|executable| executable.path().parent().map(Path::to_path_buf))
        .collect();
    let mut dll_components: Vec<Component> = Vec::new();
    for bin_dir in executable_directories {
        dll_components.extend(
            std::fs::read_dir(&bin_dir)
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.file_type().is_ok_and(|ft| ft.is_file()))
                .filter_map(|entry| {
                    let filename = entry.file_name().to_str()?.to_lowercase();
                    if filename.ends_with(".dll") {
                        let dll_path = entry.path();
                        let comp_id =
                            format!("{}_Component", sanitize_identifier(&filename, '_', true));
                        let comp = Component {
                            id: Some(comp_id.clone()),
                            guid: Some("*".to_string()),
                            file: Some(File {
                                source: dll_path.to_str()?.to_string(),
                                ..File::default()
                            }),
                            ..Component::default()
                        };

                        // Add DLL component references to component_refs
                        component_refs.push(ComponentRef { id: comp_id });
                        Some(comp)
                    } else {
                        None
                    }
                }),
        );
    }

    installfolder_components.extend(dll_components.clone());

    let package_dir = settings
        .manifest_path()
        .parent()
        .unwrap_or_else(|| Path::new("."));

    // Build directory structure from resource files
    let mut root_directories = Vec::new();

    for relative_path in settings.resource_files().flatten() {
        let full_path = package_dir.join(&relative_path);

        // Generate component ID based on full relative path with proper capitalization
        let path_str = relative_path.to_str().unwrap_or("");
        let comp_id = generate_component_id_from_path(path_str) + "_Component";

        let comp = Component {
            id: Some(comp_id.clone()),
            guid: Some("*".to_string()),
            file: Some(File {
                source: full_path.to_str().unwrap_or("").to_string(),
                ..File::default()
            }),
            ..Component::default()
        };
        component_refs.push(ComponentRef { id: comp_id });

        // Build directory structure
        build_directory_structure(&mut root_directories, &relative_path, comp);
    }

    // Attach the configured services to the component of the executable
    // that hosts them, since a service's key path must be its executable.
    if let Some(services) = settings.services() {
        for (key, service) in services {
            let executable_name = settings.service_executable(service)?;
            let file_id = sanitize_identifier(&executable_name, '_', false);
            let component_id = format!("{file_id}_Component");
            let component = installfolder_components
                .iter_mut()
                .find(|component| component.id.as_deref() == Some(component_id.as_str()))
                .ok_or_else(|| anyhow::anyhow!("Component `{component_id}` was not generated"))?;
            component
                .service_install
                .push(service_install_element(key, service));
            if let Some(control) = service_control_element(key, service) {
                component.service_control.push(control);
            }
        }
    }

    let package_id = format!(
        "{}_{}",
        settings
            .authors_comma_separated()
            .unwrap_or_default()
            .to_lowercase(),
        settings.package_name()
    );
    let package_id = sanitize_identifier(&package_id, '_', false);

    let icon_path = get_icon_path(settings);

    // ProgramMenuFolder GUID
    let program_menu_folder_guid = uuid::Uuid::new_v5(
        &UUID_NAMESPACE,
        format!("{manufacturer}{product_name}ProgramMenuFolder").as_bytes(),
    );

    let program_files_folder = if !settings.msi_elevate() {
        "LocalAppDataFolder"
    } else if matches!(settings.binary_arch(), "x86_64" | "aarch64") {
        "ProgramFiles64Folder"
    } else {
        "ProgramFilesFolder"
    };

    // Build the complete WiX document structure
    let wix_doc = WixDocument {
        xmlns: "http://wixtoolset.org/schemas/v4/wxs".to_string(),
        xmlns_ui: "http://wixtoolset.org/schemas/v4/wxs/ui".to_string(),
        xmlns_util: "http://wixtoolset.org/schemas/v4/wxs/util".to_string(),
        package: Package {
            id: package_id,
            name: product_name.to_string(),
            manufacturer: manufacturer.clone(),
            comments: "Windows Installer Package".to_string(),
            scope: if settings.msi_elevate() {
                "perMachine".to_string()
            } else {
                "perUser".to_string()
            },
            version: version.to_string(),
            upgrade_code,
            major_upgrade: MajorUpgrade {
                downgrade_error_message: format!(
                    "A newer version of {product_name} is already installed.",
                ),
            },
            media_template: MediaTemplate {
                embed_cab: "yes".to_string(),
            },
            feature: Feature {
                id: "DefaultFeature".to_string(),
                title: product_name.to_string(),
                level: "1".to_string(),
                component_group_ref: ComponentGroupRef {
                    id: "ProductComponents".to_string(),
                },
                component_ref: vec![ComponentRef {
                    id: "RegistryComponent".to_string(),
                }],
            },
            wix_ui: WixUI {
                id: "WixUI_InstallDir".to_string(),
            },
            properties: vec![Property {
                id: "WIXUI_INSTALLDIR".to_string(),
                value: "INSTALLDIR".to_string(),
            }],
            wix_variable: WixVariable {
                id: "WixUILicenseRtf".to_string(),
                value: license_rtf_path.to_str().unwrap_or("").to_string(),
            },
            icon: icon_path.as_ref().map(|path| Icon {
                id: product_icon_id.to_string(),
                source_file: path.to_string_lossy().into_owned(),
            }),
        },
        fragments: vec![
            Fragment {
                standard_directories: Some({
                    let mut directories = vec![
                        StandardDirectory {
                            id: program_files_folder.to_string(),
                            directory: Some(Directory {
                                id: "INSTALLDIR".to_string(),
                                name: product_name.to_string(),
                                directories: root_directories,
                                components: installfolder_components,
                            }),
                            components: vec![],
                        },
                        StandardDirectory {
                            id: "ProgramMenuFolder".to_string(),
                            directory: Some(Directory {
                                id: "ApplicationProgramsFolder".to_string(),
                                name: product_name.to_string(),
                                components: {
                                    let mut components = vec![Component {
                                        id: Some("RegistryComponent".to_string()),
                                        guid: Some(program_menu_folder_guid.to_string()),
                                        registry_value: Some(RegistryValue {
                                            root: "HKCU".to_string(),
                                            key: format!(
                                                "Software\\{}\\{product_name}",
                                                manufacturer,
                                            ),
                                            name: "installed".to_string(),
                                            value_type: "integer".to_string(),
                                            value: "1".to_string(),
                                            key_path: "yes".to_string(),
                                        }),
                                        remove_folder: Some(RemoveFolder {
                                            id: "RemoveAppProgramsFolder".to_string(),
                                            directory: "ApplicationProgramsFolder".to_string(),
                                            on: "uninstall".to_string(),
                                        }),
                                        remove_file: Some(RemoveFile {
                                            id: "RemoveAppPrograms".to_string(),
                                            directory: "ApplicationProgramsFolder".to_string(),
                                            name: "*.*".to_string(),
                                            on: "uninstall".to_string(),
                                        }),
                                        ..Component::default()
                                    }];
                                    components.extend(start_menu_components);
                                    components
                                },
                                directories: vec![],
                            }),
                            components: vec![],
                        },
                    ];
                    if !desktop_components.is_empty() {
                        // The Desktop itself, holding the shortcut of every
                        // executable whose table asked for one.
                        directories.push(StandardDirectory {
                            id: "DesktopFolder".to_string(),
                            directory: Some(Directory {
                                id: "ApplicationDesktopFolder".to_string(),
                                name: product_name.to_string(),
                                components: desktop_components,
                                directories: vec![],
                            }),
                            components: vec![],
                        });
                    }
                    directories
                }),
                component_group: None,
            },
            Fragment {
                standard_directories: None,
                component_group: Some(ComponentGroup {
                    id: "ProductComponents".to_string(),
                    directory: None,
                    components: vec![],
                    component_refs,
                }),
            },
        ],
    };

    // Serialize to XML
    let mut buffer = String::new();
    let mut serializer = Serializer::new(&mut buffer);
    serializer.indent(' ', 2);
    wix_doc.serialize(serializer)?;

    // Add XML declaration
    let xml_content = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{buffer}");

    std::fs::write(wxs_path, xml_content)?;
    Ok(())
}

// WiX XML structure definitions
#[derive(Serialize)]
#[serde(rename = "Wix")]
struct WixDocument {
    #[serde(rename = "@xmlns")]
    xmlns: String,
    #[serde(rename = "@xmlns:ui")]
    xmlns_ui: String,
    #[serde(rename = "@xmlns:util")]
    xmlns_util: String,
    #[serde(rename = "Package")]
    package: Package,
    #[serde(rename = "Fragment")]
    fragments: Vec<Fragment>,
}

#[derive(Serialize)]
struct Package {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Name")]
    name: String,
    #[serde(rename = "@Manufacturer")]
    manufacturer: String,
    #[serde(rename = "@Comments")]
    comments: String,
    #[serde(rename = "@Scope")]
    scope: String,
    #[serde(rename = "@Version")]
    version: String,
    #[serde(rename = "@UpgradeCode")]
    upgrade_code: String,
    #[serde(rename = "MajorUpgrade")]
    major_upgrade: MajorUpgrade,
    #[serde(rename = "MediaTemplate")]
    media_template: MediaTemplate,
    #[serde(rename = "Feature")]
    feature: Feature,
    #[serde(rename = "ui:WixUI")]
    wix_ui: WixUI,
    #[serde(rename = "Property")]
    properties: Vec<Property>,
    #[serde(rename = "WixVariable")]
    wix_variable: WixVariable,
    #[serde(rename = "Icon", skip_serializing_if = "Option::is_none")]
    icon: Option<Icon>,
}

#[derive(Serialize)]
struct MajorUpgrade {
    #[serde(rename = "@DowngradeErrorMessage")]
    downgrade_error_message: String,
}

#[derive(Serialize)]
struct MediaTemplate {
    #[serde(rename = "@EmbedCab")]
    embed_cab: String,
}

#[derive(Serialize)]
struct Feature {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Title")]
    title: String,
    #[serde(rename = "@Level")]
    level: String,
    #[serde(rename = "ComponentGroupRef")]
    component_group_ref: ComponentGroupRef,
    #[serde(rename = "ComponentRef", skip_serializing_if = "Vec::is_empty")]
    component_ref: Vec<ComponentRef>,
}

#[derive(Serialize)]
struct ComponentGroupRef {
    #[serde(rename = "@Id")]
    id: String,
}

#[derive(Serialize)]
struct ComponentRef {
    #[serde(rename = "@Id")]
    id: String,
}

#[derive(Serialize)]
struct WixUI {
    #[serde(rename = "@Id")]
    id: String,
}

#[derive(Serialize)]
struct Property {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Value")]
    value: String,
}

#[derive(Serialize)]
struct WixVariable {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Value")]
    value: String,
}

#[derive(Serialize)]
struct Icon {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@SourceFile")]
    source_file: String,
}

#[derive(Serialize)]
struct Fragment {
    #[serde(rename = "StandardDirectory", skip_serializing_if = "Option::is_none")]
    standard_directories: Option<Vec<StandardDirectory>>,
    #[serde(rename = "ComponentGroup", skip_serializing_if = "Option::is_none")]
    component_group: Option<ComponentGroup>,
}

#[derive(Serialize)]
struct StandardDirectory {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "Directory", skip_serializing_if = "Option::is_none")]
    directory: Option<Directory>,
    #[serde(rename = "Component", skip_serializing_if = "Vec::is_empty")]
    components: Vec<Component>,
}

/// A service installed for the parent component.
#[derive(Clone, Serialize)]
struct ServiceInstall {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Name")]
    name: String,
    #[serde(rename = "@DisplayName", skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(rename = "@Description", skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(rename = "@Type")]
    service_type: String,
    #[serde(rename = "@Start")]
    start: String,
    #[serde(rename = "@ErrorControl")]
    error_control: String,
    #[serde(rename = "@Vital", skip_serializing_if = "Option::is_none")]
    vital: Option<String>,
    #[serde(rename = "@Interactive", skip_serializing_if = "Option::is_none")]
    interactive: Option<String>,
    #[serde(rename = "@Account", skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    #[serde(rename = "@Password", skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    #[serde(rename = "@Arguments", skip_serializing_if = "Option::is_none")]
    arguments: Option<String>,
    #[serde(rename = "@LoadOrderGroup", skip_serializing_if = "Option::is_none")]
    load_order_group: Option<String>,
    #[serde(rename = "ServiceDependency", skip_serializing_if = "Vec::is_empty")]
    dependencies: Vec<ServiceDependency>,
}

/// A service or load-order group a service depends on.
#[derive(Clone, Serialize)]
struct ServiceDependency {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Group", skip_serializing_if = "Option::is_none")]
    group: Option<String>,
}

/// Starts, stops and removes a service for the parent component.
#[derive(Clone, Serialize)]
struct ServiceControl {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Name")]
    name: String,
    #[serde(rename = "@Start", skip_serializing_if = "Option::is_none")]
    start: Option<String>,
    #[serde(rename = "@Stop", skip_serializing_if = "Option::is_none")]
    stop: Option<String>,
    #[serde(rename = "@Remove", skip_serializing_if = "Option::is_none")]
    remove: Option<String>,
    #[serde(rename = "@Wait", skip_serializing_if = "Option::is_none")]
    wait: Option<String>,
}

#[derive(Serialize)]
struct Directory {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Name")]
    name: String,
    #[serde(rename = "Component", skip_serializing_if = "Vec::is_empty")]
    components: Vec<Component>,
    #[serde(rename = "Directory", skip_serializing_if = "Vec::is_empty")]
    directories: Vec<Directory>,
}

#[derive(Default, Clone, Serialize)]
struct Component {
    #[serde(rename = "@Id", skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(rename = "@Guid", skip_serializing_if = "Option::is_none")]
    guid: Option<String>,
    #[serde(rename = "RegistryValue", skip_serializing_if = "Option::is_none")]
    registry_value: Option<RegistryValue>,
    #[serde(rename = "Shortcut", skip_serializing_if = "Option::is_none")]
    shortcut: Option<Shortcut>,
    #[serde(rename = "RemoveFolder", skip_serializing_if = "Option::is_none")]
    remove_folder: Option<RemoveFolder>,
    #[serde(rename = "RemoveFile", skip_serializing_if = "Option::is_none")]
    remove_file: Option<RemoveFile>,
    #[serde(rename = "File", skip_serializing_if = "Option::is_none")]
    file: Option<File>,
    #[serde(rename = "ServiceInstall", skip_serializing_if = "Vec::is_empty")]
    service_install: Vec<ServiceInstall>,
    #[serde(rename = "ServiceControl", skip_serializing_if = "Vec::is_empty")]
    service_control: Vec<ServiceControl>,
}

#[derive(Clone, Serialize)]
struct RegistryValue {
    #[serde(rename = "@Root")]
    root: String,
    #[serde(rename = "@Key")]
    key: String,
    #[serde(rename = "@Name")]
    name: String,
    #[serde(rename = "@Type")]
    value_type: String,
    #[serde(rename = "@Value")]
    value: String,
    #[serde(rename = "@KeyPath")]
    key_path: String,
}

#[derive(Clone, Serialize)]
struct Shortcut {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Name")]
    name: String,
    #[serde(rename = "@Description", skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(rename = "@Target")]
    target: String,
    #[serde(rename = "@Icon", skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(rename = "@WorkingDirectory")]
    working_directory: String,
}

#[derive(Clone, Serialize)]
struct RemoveFolder {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Directory")]
    directory: String,
    #[serde(rename = "@On")]
    on: String,
}

#[derive(Clone, Serialize)]
struct RemoveFile {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Directory")]
    directory: String,
    #[serde(rename = "@Name")]
    name: String,
    #[serde(rename = "@On")]
    on: String,
}

#[derive(Default, Serialize)]
struct ComponentGroup {
    #[serde(rename = "@Id")]
    id: String,
    #[serde(rename = "@Directory", skip_serializing_if = "Option::is_none")]
    directory: Option<String>,
    #[serde(rename = "Component", skip_serializing_if = "Vec::is_empty")]
    components: Vec<Component>,
    #[serde(rename = "ComponentRef", skip_serializing_if = "Vec::is_empty")]
    component_refs: Vec<ComponentRef>,
}

#[derive(Clone, Default, Serialize)]
struct File {
    #[serde(rename = "@Id", skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(rename = "@Source")]
    source: String,
    #[serde(rename = "@KeyPath", skip_serializing_if = "Option::is_none")]
    key_path: Option<String>,
}

// WiX Project XML structure definitions
#[derive(Serialize)]
#[serde(rename = "Project")]
struct WixProject {
    #[serde(rename = "@Sdk")]
    sdk: String,
    #[serde(rename = "PropertyGroup")]
    property_group: PropertyGroup,
    #[serde(rename = "ItemGroup")]
    item_group: ItemGroup,
}

#[derive(Serialize)]
struct PropertyGroup {
    #[serde(rename = "OutputName")]
    output_name: String,
}

#[derive(Serialize)]
struct ItemGroup {
    #[serde(rename = "PackageReference")]
    package_reference: PackageReference,
}

#[derive(Serialize)]
struct PackageReference {
    #[serde(rename = "@Include")]
    include: String,
    #[serde(rename = "@Version")]
    version: String,
}

// Converts a version string to go-msi's three-component ProductVersion.
// Pre-release tags like "-beta1" or "+build" are stripped.
fn sanitize_version_for_wix(version: &str) -> String {
    // Strip pre-release and build metadata (anything after - or +)
    let version = version.split(['-', '+']).next().unwrap_or(version);

    let parts: Vec<&str> = version.split('.').take(3).collect();

    // Parse each part as a number, defaulting to 0 if invalid
    let major = parts
        .first()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .get(1)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let build = parts
        .get(2)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    format!("{major}.{minor}.{build}")
}

fn sanitize_identifier(input: &str, replacement: char, to_lowercase: bool) -> String {
    let result: String = input
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { replacement })
        .collect();
    if to_lowercase {
        result.to_lowercase()
    } else {
        result
    }
}

/// A WiX identifier: sanitized, and never starting with a digit.
fn wix_id(input: &str) -> String {
    let sanitized = sanitize_identifier(input, '_', false);
    if sanitized.starts_with(|c: char| c.is_ascii_digit()) {
        format!("id_{sanitized}")
    } else {
        sanitized
    }
}

/// The `ServiceInstall` element for one configured service.
fn service_install_element(key: &str, service: &ServiceSettings) -> ServiceInstall {
    let dependencies = service
        .dependencies
        .iter()
        .flatten()
        .map(|dependency| {
            // A leading `+` marks a load-order group rather than a service.
            let (id, group) = dependency
                .strip_prefix('+')
                .map(|group| (group, Some("yes".to_string())))
                .unwrap_or((dependency.as_str(), None));
            ServiceDependency {
                id: id.to_string(),
                group,
            }
        })
        .collect();
    ServiceInstall {
        id: wix_id(&format!("ServiceInstall_{}", service.service_name(key))),
        name: service.service_name(key).to_string(),
        display_name: service.display_name.clone(),
        description: service.description.clone(),
        service_type: service.wix_service_type().to_string(),
        start: service.wix_start_type().to_string(),
        error_control: service.wix_error_control().to_string(),
        vital: Some(if service.vital() { "yes" } else { "no" }.to_string()),
        interactive: service.interactive().then(|| "yes".to_string()),
        account: service.account.clone(),
        password: service.password.clone(),
        arguments: service.arguments.clone(),
        load_order_group: service.load_order_group.clone(),
        dependencies,
    }
}

/// The `ServiceControl` element for one configured service, or `None` when
/// the installer neither starts, stops nor removes the service.
fn service_control_element(key: &str, service: &ServiceSettings) -> Option<ServiceControl> {
    let start = service.wix_control_start();
    let stop = service.wix_control_stop();
    let remove = service.wix_control_remove();
    if start.is_none() && stop.is_none() && remove.is_none() {
        return None;
    }
    Some(ServiceControl {
        id: wix_id(&format!("ServiceControl_{}", service.service_name(key))),
        name: service.service_name(key).to_string(),
        start: start.map(str::to_string),
        stop: stop.map(str::to_string),
        remove: remove.map(str::to_string),
        wait: service.wait().then(|| "yes".to_string()),
    })
}

fn generate_component_id_from_path(path_str: &str) -> String {
    path_str
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

fn generate_license_rtf(rtf_path: &Path, settings: &Settings) -> crate::Result<()> {
    let rtf = format!(
        r#"{{\rtf1\ansi\deff0
{{\fonttbl{{\f0 Arial;}}}}
\fs20
{}
}}"#,
        license_rtf::rtf_body(&license_rtf::dialog_text(settings))
    );
    std::fs::write(rtf_path, rtf)?;
    Ok(())
}

/// The product icon of the package: the first configured bundle icon that
/// WiX can consume, converted to `.ico` when necessary.  Returns `None`
/// when the manifest configures no usable icon - shortcuts then fall back
/// to the target executable's own icon.
fn get_icon_path(settings: &Settings) -> Option<PathBuf> {
    let package_dir = settings
        .manifest_path()
        .parent()
        .unwrap_or_else(|| Path::new("."));

    // Try to get the first icon file from BundleSettings.icon
    let icon_result = settings.icon_files().next()?;
    let Ok(icon_path) = icon_result else {
        return None;
    };
    let full_path = package_dir.join(icon_path);

    // Check if the icon file exists
    if !full_path.exists() {
        return None;
    }

    let extension = full_path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_lowercase();

    // WiX supports ICO, EXE, and DLL formats for icons
    if matches!(extension.as_str(), "ico" | "exe" | "dll") {
        return Some(full_path);
    }

    let out_dir = settings.project_out_directory();
    let file_stem = full_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("icon");
    let ico_path = out_dir.join(format!("{file_stem}-generated.ico"));

    if extension == "svg" {
        // TODO: convert svg to appropriate format?
        None
    } else if convert_to_ico(&full_path, &ico_path).is_ok() {
        Some(ico_path)
    } else {
        None
    }
}

// Try to convert other formats to ICO
fn convert_to_ico(input_path: &Path, ico_path: &Path) -> crate::Result<()> {
    // Ensure output directory exists
    std::fs::create_dir_all(ico_path.parent().ok_or(anyhow::anyhow!("Parent dir"))?)?;

    // Load the image
    let img = image::open(input_path)?;

    // Convert and save as ICO
    // ICO format typically uses 256x256, 128x128, 64x64, 32x32, 16x16 sizes
    // We'll resize to 256x256 as the primary size
    let resized = img.resize(256, 256, image::imageops::FilterType::Lanczos3);
    resized.save_with_format(ico_path, image::ImageFormat::Ico)?;

    Ok(())
}

fn build_directory_structure(directories: &mut Vec<Directory>, path: &Path, component: Component) {
    let dir_path = path.parent().unwrap_or(Path::new(""));

    if dir_path.components().count() == 0 {
        // No directories, component goes to root level
        return;
    }

    // Get all directory components from the path
    let mut dir_parts = Vec::new();
    for component in dir_path.components() {
        if let std::path::Component::Normal(name) = component
            && let Some(name_str) = name.to_str()
        {
            dir_parts.push(name_str.to_string());
        }
    }

    if dir_parts.is_empty() {
        return;
    }

    // Build directory structure and add component to final directory
    add_component_to_directory(directories, &dir_parts, component, 0);
}

fn add_component_to_directory(
    directories: &mut Vec<Directory>,
    dir_parts: &[String],
    component: Component,
    depth: usize,
) {
    if depth >= dir_parts.len() {
        return;
    }

    // Build the full path up to this directory
    let full_path = dir_parts[..=depth].join("/");

    // Generate directory ID
    let dir_id = generate_component_id_from_path(&full_path) + "_Dir";

    // Find existing directory or create new one
    let dir_idx = match directories.iter().position(|d| d.id == dir_id) {
        Some(idx) => idx,
        None => {
            let new_dir = Directory {
                id: dir_id,
                name: dir_parts[depth].clone(),
                directories: vec![],
                components: vec![],
            };
            directories.push(new_dir);
            directories.len() - 1
        }
    };

    // If this is the final directory, add the component
    if depth == dir_parts.len() - 1 {
        directories[dir_idx].components.push(component);
    } else {
        // Continue with next level
        add_component_to_directory(
            &mut directories[dir_idx].directories,
            dir_parts,
            component,
            depth + 1,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_service() -> ServiceSettings {
        ServiceSettings {
            name: Some("acme-worker".to_string()),
            display_name: Some("Acme Worker".to_string()),
            description: Some("Processes jobs".to_string()),
            account: Some("LocalSystem".to_string()),
            arguments: Some("--service".to_string()),
            dependencies: Some(vec!["RpcSs".to_string(), "+LoadOrderGroup".to_string()]),
            ..ServiceSettings::default()
        }
    }

    fn serialize(component: &Component) -> String {
        let mut buffer = String::new();
        let mut serializer = Serializer::new(&mut buffer);
        serializer.indent(' ', 2);
        component.serialize(serializer).unwrap();
        buffer
    }

    #[test]
    fn service_install_element_maps_to_wix_attributes() {
        let service = sample_service();
        let element = service_install_element("acme_worker", &service);
        assert_eq!(element.id, "ServiceInstall_acme_worker");
        assert_eq!(element.name, "acme-worker");
        assert_eq!(element.service_type, "ownProcess");
        assert_eq!(element.start, "auto");
        assert_eq!(element.error_control, "normal");
        assert_eq!(element.vital.as_deref(), Some("yes"));
        assert_eq!(element.dependencies.len(), 2);
        assert_eq!(element.dependencies[0].id, "RpcSs");
        assert_eq!(element.dependencies[0].group, None);
        assert_eq!(element.dependencies[1].id, "LoadOrderGroup");
        assert_eq!(element.dependencies[1].group.as_deref(), Some("yes"));
    }

    #[test]
    fn service_elements_serialize_into_a_component() {
        let service = sample_service();
        let component = Component {
            id: Some("MainExecutableComponent".to_string()),
            guid: Some("*".to_string()),
            service_install: vec![service_install_element("acme_worker", &service)],
            service_control: service_control_element("acme_worker", &service)
                .into_iter()
                .collect(),
            ..Component::default()
        };
        let xml = serialize(&component);

        assert!(
            xml.contains(r#"<ServiceInstall Id="ServiceInstall_acme_worker" Name="acme-worker""#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"DisplayName="Acme Worker""#) && xml.contains(r#"Type="ownProcess""#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<ServiceDependency Id="RpcSs""#)
                && xml.contains(r#"Id="LoadOrderGroup" Group="yes""#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<ServiceControl Id="ServiceControl_acme_worker" Name="acme-worker""#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"Start="install""#)
                && xml.contains(r#"Stop="both""#)
                && xml.contains(r#"Remove="uninstall""#),
            "{xml}"
        );
    }

    #[test]
    fn a_service_the_installer_never_touches_has_no_control_element() {
        let service = ServiceSettings {
            start_on_install: Some(false),
            stop_on_install: Some(false),
            stop_on_uninstall: Some(false),
            remove_on_uninstall: Some(false),
            ..ServiceSettings::default()
        };
        assert!(service_control_element("idle", &service).is_none());
    }

    /// Settings for the `multi-bin` fixture, with the dummy executables that
    /// `CARGO_BUNDLE_SKIP_BUILD` expects already in place.
    fn fixture_settings() -> Settings {
        fixture_settings_in("multi-bin")
    }

    /// Settings for the named fixture under `tests/fixtures`, with the dummy
    /// executables that `CARGO_BUNDLE_SKIP_BUILD` expects already in place.
    fn fixture_settings_in(fixture: &str) -> Settings {
        use clap::Parser;

        let cli = crate::Cli::try_parse_from(["cargo-bundle", "--format", "wxsmsi"]).unwrap();
        let current_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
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

    #[test]
    fn wix_document_carries_gui_shortcuts_and_services() {
        let settings = fixture_settings();
        let wxs_path = settings
            .project_out_directory()
            .join("bundle/wxsmsi/cargo-bundle-test.wxs");
        std::fs::create_dir_all(wxs_path.parent().unwrap()).unwrap();
        generate_wxs_file(&wxs_path, &settings).unwrap();
        let xml = std::fs::read_to_string(&wxs_path).unwrap();

        // Every executable becomes a component with its own file.
        for file_id in ["multibin_exe", "multibin_tool_exe", "multibin_helper_exe"] {
            assert!(xml.contains(&format!("Id=\"{file_id}\"")), "{xml}");
        }

        // Like go-msi, both GUI executables get Start Menu shortcuts and no
        // Desktop shortcuts; the non-GUI executable gets none.
        for shortcut in [
            "multibin_exe_StartMenuShortcut",
            "multibin_exe_StartMenuComponent",
            "multibin_tool_exe_StartMenuShortcut",
            "multibin_tool_exe_StartMenuShortcut",
        ] {
            assert!(xml.contains(shortcut), "{shortcut} missing from:\n{xml}");
        }
        assert!(
            !xml.contains("DesktopShortcut"),
            "go-msi creates Start Menu shortcuts only:\n{xml}"
        );
        assert!(
            !xml.contains("multibin_helper_exe_StartMenuShortcut"),
            "a non-GUI executable must not get a shortcut:\n{xml}"
        );
        assert!(xml.contains(r#"Name="multibin""#), "{xml}");
        assert!(xml.contains(r#"Version="0.1.0""#), "{xml}");

        // The service is declared on the component of its executable.
        assert_eq!(
            xml.matches("<ServiceInstall").count(),
            1,
            "exactly one service was configured"
        );
        assert!(
            xml.contains(
                r#"<ServiceInstall Id="ServiceInstall_multibin_worker" Name="multibin-worker""#
            ),
            "{xml}"
        );
        assert!(
            xml.contains(r#"DisplayName="MultiBin Worker""#)
                && xml.contains(r#"Description="The MultiBin worker""#)
                && xml.contains(r#"Arguments="--service""#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<ServiceControl Id="ServiceControl_multibin_worker" Name="multibin-worker" Start="install" Stop="both" Remove="uninstall" Wait="yes""#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<ServiceDependency Id="RpcSs""#)
                && xml.contains(r#"Id="LoadOrderGroup" Group="yes""#),
            "{xml}"
        );

        // The service is hosted by `multibin-helper`, so its component must
        // carry the service elements.
        let helper_component = xml
            .find("Id=\"multibin_helper_exe_Component\"")
            .expect("helper component missing");
        let service_install = xml.find("<ServiceInstall").expect("ServiceInstall missing");
        assert!(
            service_install > helper_component,
            "the service must be declared on the component that hosts it"
        );

        // go-msi's exit dialog has no application-launch custom action.
        assert!(!xml.contains("LaunchApplication"), "{xml}");
        assert!(!xml.contains("WIXUI_EXITDIALOGOPTIONALCHECKBOX"), "{xml}");
    }

    /// `desktop_shortcut` is specified per bin: the executables that ask
    /// for one get a shortcut in a `DesktopFolder` fragment next to their
    /// Start Menu entry, and the others do not.
    #[test]
    fn wix_document_places_desktop_shortcuts_on_the_desktop() {
        let settings = fixture_settings_in("desktop-shortcut");
        let wxs_path = settings
            .project_out_directory()
            .join("bundle/wxsmsi/deskshortcut.wxs");
        std::fs::create_dir_all(wxs_path.parent().unwrap()).unwrap();
        generate_wxs_file(&wxs_path, &settings).unwrap();
        let xml = std::fs::read_to_string(&wxs_path).unwrap();

        assert!(
            xml.contains(r#"Id="DesktopFolder""#),
            "the standard Desktop directory is missing:\n{xml}"
        );
        assert!(xml.contains(r#"Id="ApplicationDesktopFolder""#), "{xml}");
        // One Desktop shortcut per executable that asked for one, each on a
        // component of its own under the Desktop directory.
        for id in [
            "deskshortcut_exe_DesktopShortcut",
            "deskshortcut_tool_exe_DesktopShortcut",
        ] {
            assert!(xml.contains(id), "{id} missing from:\n{xml}");
        }
        assert!(
            !xml.contains("deskshortcut_cli_exe_DesktopShortcut"),
            "an executable without `desktop_shortcut` must not get one:\n{xml}"
        );
        // The Start Menu entries are still there, and the non-GUI
        // executable still has no shortcut of any kind.
        assert!(xml.contains("deskshortcut_exe_StartMenuShortcut"), "{xml}");
        assert!(!xml.contains("deskshortcut_cli_StartMenuShortcut"), "{xml}");
        // Every Desktop component is referenced by the product feature.
        for id in [
            r#"<ComponentRef Id="deskshortcut_exe_DesktopComponent""#,
            r#"<ComponentRef Id="deskshortcut_tool_exe_DesktopComponent""#,
        ] {
            assert!(xml.contains(id), "{id} missing from:\n{xml}");
        }
    }

    /// `[package.metadata.bundle.msi] upgrade_code` pins the `UpgradeCode`
    /// the document declares instead of deriving one, so the WiX package
    /// keeps upgrading the same product line as the `msi` backend does.
    #[test]
    fn wix_document_carries_a_configured_upgrade_code() {
        let settings = fixture_settings_in("msi-upgrade-code");
        let wxs_path = settings
            .project_out_directory()
            .join("bundle/wxsmsi/upgrade-code.wxs");
        std::fs::create_dir_all(wxs_path.parent().unwrap()).unwrap();
        generate_wxs_file(&wxs_path, &settings).unwrap();
        let xml = std::fs::read_to_string(&wxs_path).unwrap();

        assert!(
            xml.contains(r#"UpgradeCode="7C9E6679-70C1-4D86-A234-2A0C8B0A4C9E""#),
            "the configured UpgradeCode must be written to the document:\n{xml}"
        );
    }

    /// Without a configured `upgrade_code`, the WiX document derives the
    /// `UpgradeCode` from the bundle identifier alone, matching the `msi`
    /// backend so both formats upgrade the same product line.
    #[test]
    fn wix_document_derives_the_upgrade_code_from_the_bundle_identifier() {
        let settings = fixture_settings_in("multi-bin");
        let wxs_path = settings
            .project_out_directory()
            .join("bundle/wxsmsi/derived-upgrade-code.wxs");
        std::fs::create_dir_all(wxs_path.parent().unwrap()).unwrap();
        generate_wxs_file(&wxs_path, &settings).unwrap();
        let xml = std::fs::read_to_string(&wxs_path).unwrap();

        let derived = uuid::Uuid::new_v5(&UUID_NAMESPACE, settings.bundle_identifier().as_bytes())
            .to_string()
            .to_uppercase();
        assert!(
            xml.contains(&format!(r#"UpgradeCode="{derived}""#)),
            "the derived UpgradeCode must be written to the document:\n{xml}"
        );
    }

    /// The license dialog carries the standard licenses that the `license`
    /// expression in `Cargo.toml` grants, rather than that expression, with
    /// their blanks completed from the manifest and their own line breaks
    /// dropped so the dialog word-wraps the text itself.
    #[test]
    fn license_rtf_carries_the_standard_licenses_named_by_cargo_toml() {
        let settings = fixture_settings_in("msi-upgrade-code");
        // Every unit test resolves the same output directory, and generating
        // a WiX document writes `License.rtf` there; use a private path so a
        // concurrent test cannot truncate the file under us.
        let output = tempfile::tempdir().unwrap();
        let rtf_path = output.path().join("License.rtf");
        generate_license_rtf(&rtf_path, &settings).unwrap();
        let rtf = std::fs::read_to_string(&rtf_path).unwrap();
        assert!(rtf.starts_with("{\\rtf1\\ansi"), "{rtf}");
        assert!(rtf.contains("MIT License"), "{rtf}");
        assert!(rtf.contains("Apache License"), "{rtf}");
        assert!(
            !rtf.contains("MIT OR Apache-2.0"),
            "the raw expression must be expanded: {rtf}"
        );
        assert!(rtf.contains("Fixture Author"), "{rtf}");
        assert!(!rtf.contains("<year>"), "an unfilled blank: {rtf}");
        assert!(!rtf.contains("<owner>"), "an unfilled blank: {rtf}");
        assert!(
            !rtf.contains("\\line"),
            "the source's line breaks must not hard-break the dialog: {rtf}"
        );
        assert!(
            rtf.contains("\\par"),
            "paragraphs must still be split: {rtf}"
        );
    }
}
