//! WiX-compatible installer UI tables for the native, pure-Rust MSI writer.
//!
//! The static rows mirror `WixUI_InstallDir` as composed by go-msi, including
//! its `LicenseAgreementDlg_HK` license page. They were captured from an MSI
//! built with go-msi and WiX 3.11. go-msi and WiX are development-time
//! references only; neither is needed to build or run cargo-bundle.

use super::license_rtf::{dialog_text, rtf_body};
use super::settings::Settings;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;

type Package = msi::Package<fs::File>;
type UiData = BTreeMap<String, Vec<Vec<String>>>;

pub fn create_tables(
    package: &mut Package,
    settings: &Settings,
    has_shortcuts: bool,
    has_services: bool,
) -> crate::Result<()> {
    let json = include_str!("msi_wix_ui.json")
        .strip_prefix('\u{feff}')
        .unwrap_or(include_str!("msi_wix_ui.json"));
    let data: UiData = serde_json::from_str(json)?;

    create_binary_table(package)?;
    create_install_execute_sequence_table(package, has_shortcuts, has_services)?;
    create_install_ui_sequence_table(package, &data)?;
    create_dialog_table(package, &data)?;
    create_control_table(package, &data, settings)?;
    create_control_condition_table(package, &data)?;
    create_control_event_table(package, &data)?;
    create_event_mapping_table(package, &data)?;
    create_text_style_table(package, &data)?;
    create_checkbox_table(package, &data)?;
    create_listbox_table(package, &data)?;
    create_radio_button_table(package, &data)?;
    create_ui_text_table(package, &data)?;
    create_launch_condition_table(package, &data)?;
    Ok(())
}

fn rows<'a>(data: &'a UiData, table: &str) -> &'a [Vec<String>] {
    data.get(table)
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("missing embedded MSI UI table {table}"))
}

fn string(value: &str) -> msi::Value {
    msi::Value::Str(value.to_string())
}

fn optional_string(value: &str) -> msi::Value {
    if value.is_empty() {
        msi::Value::Null
    } else {
        string(value)
    }
}

fn integer(value: &str) -> msi::Value {
    msi::Value::Int(value.parse().expect("embedded MSI integer"))
}

fn optional_integer(value: &str) -> msi::Value {
    if value.is_empty() {
        msi::Value::Null
    } else {
        integer(value)
    }
}

fn insert(package: &mut Package, table: &str, rows: Vec<Vec<msi::Value>>) -> crate::Result<()> {
    if !rows.is_empty() {
        package.insert_rows(msi::Insert::into(table).rows(rows))?;
    }
    Ok(())
}

fn create_binary_table(package: &mut Package) -> crate::Result<()> {
    package.create_table(
        "Binary",
        vec![
            msi::Column::build("Name").primary_key().id_string(72),
            msi::Column::build("Data")
                .category(msi::Category::Binary)
                .binary(),
        ],
    )?;

    let assets: [(&str, &[u8]); 6] = [
        (
            "WixUI_Bmp_Banner",
            include_bytes!("windows/wix_ui/banner.bmp"),
        ),
        (
            "WixUI_Bmp_Dialog",
            include_bytes!("windows/wix_ui/dialog.bmp"),
        ),
        ("WixUI_Bmp_New", include_bytes!("windows/wix_ui/new.ico")),
        ("WixUI_Bmp_Up", include_bytes!("windows/wix_ui/up.ico")),
        (
            "WixUI_Ico_Exclam",
            include_bytes!("windows/wix_ui/exclamation.ico"),
        ),
        ("WixUI_Ico_Info", include_bytes!("windows/wix_ui/info.ico")),
    ];
    for (name, bytes) in assets {
        let mut stream = package.write_stream(&format!("Binary.{name}"))?;
        stream.write_all(bytes)?;
        drop(stream);
        package
            .insert_rows(msi::Insert::into("Binary").row(vec![string(name), msi::Value::Binary]))?;
    }
    Ok(())
}

fn create_install_execute_sequence_table(
    package: &mut Package,
    has_shortcuts: bool,
    has_services: bool,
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
    let mut actions = vec![
        ("AppSearch", "", 50),
        ("LaunchConditions", "", 100),
        ("FindRelatedProducts", "", 25),
        ("ValidateProductID", "", 700),
        ("CostInitialize", "", 800),
        ("FileCost", "", 900),
        ("CostFinalize", "", 1000),
        ("InstallValidate", "", 1400),
        ("RemoveExistingProducts", "", 1401),
        ("InstallInitialize", "", 1500),
        ("ProcessComponents", "", 1600),
        ("UnpublishFeatures", "", 1800),
        ("RemoveFiles", "", 3500),
        ("InstallFiles", "", 4000),
        ("RegisterUser", "", 6000),
        ("RegisterProduct", "", 6100),
        ("PublishFeatures", "", 6300),
        ("PublishProduct", "", 6400),
        ("InstallFinalize", "", 6600),
    ];
    if has_shortcuts {
        actions.extend([
            ("RemoveRegistryValues", "", 2600),
            ("RemoveShortcuts", "", 3200),
            ("CreateShortcuts", "", 4500),
            ("WriteRegistryValues", "", 5000),
        ]);
    }
    if has_services {
        actions.extend([
            ("StopServices", "VersionNT", 1900),
            ("DeleteServices", "VersionNT", 2000),
            ("InstallServices", "VersionNT", 5800),
            ("StartServices", "VersionNT", 5900),
        ]);
    }
    let rows = actions
        .into_iter()
        .map(|(action, condition, sequence)| {
            vec![
                string(action),
                optional_string(condition),
                msi::Value::Int(sequence),
            ]
        })
        .collect();
    insert(package, "InstallExecuteSequence", rows)
}

fn create_install_ui_sequence_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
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
    let rows = rows(data, "InstallUISequence")
        .iter()
        .map(|row| vec![string(&row[0]), optional_string(&row[1]), integer(&row[2])])
        .collect();
    insert(package, "InstallUISequence", rows)
}

fn create_dialog_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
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
    let rows = rows(data, "Dialog")
        .iter()
        .map(|row| {
            vec![
                string(&row[0]),
                integer(&row[1]),
                integer(&row[2]),
                integer(&row[3]),
                integer(&row[4]),
                optional_integer(&row[5]),
                optional_string(&row[6]),
                string(&row[7]),
                optional_string(&row[8]),
                optional_string(&row[9]),
            ]
        })
        .collect();
    insert(package, "Dialog", rows)
}

fn create_control_table(
    package: &mut Package,
    data: &UiData,
    settings: &Settings,
) -> crate::Result<()> {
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
    let license = license_rtf(settings)?;
    let print_next = rows(data, "Control")
        .iter()
        .find(|row| row[0] == "LicenseAgreementDlg_HK" && row[1] == "Print")
        .map(|row| row[10].clone())
        .unwrap_or_default();
    let rows = rows(data, "Control")
        .iter()
        .filter(|row| !(row[0] == "LicenseAgreementDlg_HK" && row[1] == "Print"))
        .map(|row| {
            let text = if row[0] == "LicenseAgreementDlg_HK" && row[1] == "LicenseText" {
                string(&license)
            } else {
                optional_string(&row[9])
            };
            vec![
                string(&row[0]),
                string(&row[1]),
                string(&row[2]),
                integer(&row[3]),
                integer(&row[4]),
                integer(&row[5]),
                integer(&row[6]),
                optional_integer(&row[7]),
                optional_string(&row[8]),
                text,
                if row[10] == "Print" {
                    optional_string(&print_next)
                } else {
                    optional_string(&row[10])
                },
                optional_string(&row[11]),
            ]
        })
        .collect();
    insert(package, "Control", rows)
}

fn create_control_condition_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
    package.create_table(
        "ControlCondition",
        vec![
            msi::Column::build("Dialog_").primary_key().id_string(72),
            msi::Column::build("Control_").primary_key().id_string(50),
            msi::Column::build("Action").primary_key().id_string(20),
            msi::Column::build("Condition")
                .primary_key()
                .category(msi::Category::Condition)
                .string(255),
        ],
    )?;
    let rows = rows(data, "ControlCondition")
        .iter()
        .map(|row| {
            vec![
                string(&row[0]),
                string(&row[1]),
                string(&row[2]),
                string(&row[3]),
            ]
        })
        .collect();
    insert(package, "ControlCondition", rows)
}

fn create_control_event_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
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
    let rows = rows(data, "ControlEvent")
        .iter()
        .filter(|row| {
            let custom_action = row[2] == "DoAction"
                && matches!(row[3].as_str(), "WixUIValidatePath" | "WixUIPrintEula");
            let invalid_directory = row[2] == "SpawnDialog" && row[3] == "InvalidDirDlg";
            let print = row[0] == "LicenseAgreementDlg_HK" && row[1] == "Print";
            !custom_action && !invalid_directory && !print
        })
        .map(|row| {
            vec![
                string(&row[0]),
                string(&row[1]),
                string(&row[2]),
                string(&row[3]),
                optional_string(&row[4]),
                optional_integer(&row[5]),
            ]
        })
        .collect();
    insert(package, "ControlEvent", rows)
}

fn create_event_mapping_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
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
    let rows = rows(data, "EventMapping")
        .iter()
        .map(|row| {
            vec![
                string(&row[0]),
                string(&row[1]),
                string(&row[2]),
                string(&row[3]),
            ]
        })
        .collect();
    insert(package, "EventMapping", rows)
}

fn create_text_style_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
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
    let rows = rows(data, "TextStyle")
        .iter()
        .map(|row| {
            vec![
                string(&row[0]),
                string(&row[1]),
                integer(&row[2]),
                optional_integer(&row[3]),
                optional_integer(&row[4]),
            ]
        })
        .collect();
    insert(package, "TextStyle", rows)
}

fn create_checkbox_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
    package.create_table(
        "CheckBox",
        vec![
            msi::Column::build("Property").primary_key().id_string(50),
            msi::Column::build("Value").nullable().formatted_string(64),
        ],
    )?;
    let rows = rows(data, "CheckBox")
        .iter()
        .map(|row| vec![string(&row[0]), optional_string(&row[1])])
        .collect();
    insert(package, "CheckBox", rows)
}

fn create_listbox_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
    package.create_table(
        "ListBox",
        vec![
            msi::Column::build("Property").primary_key().id_string(50),
            msi::Column::build("Order").primary_key().int16(),
            msi::Column::build("Value")
                .primary_key()
                .formatted_string(255),
            msi::Column::build("Text").nullable().text_string(255),
            msi::Column::build("Help")
                .nullable()
                .localizable()
                .category(msi::Category::Text)
                .string(50),
        ],
    )?;
    let rows = rows(data, "ListBox")
        .iter()
        .map(|row| {
            vec![
                string(&row[0]),
                integer(&row[1]),
                string(&row[2]),
                optional_string(&row[3]),
                optional_string(&row[4]),
            ]
        })
        .collect();
    insert(package, "ListBox", rows)
}

fn create_radio_button_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
    package.create_table(
        "RadioButton",
        vec![
            msi::Column::build("Property").primary_key().id_string(50),
            msi::Column::build("Order")
                .primary_key()
                .range(1, 0x7fff)
                .int16(),
            msi::Column::build("Value").formatted_string(64),
            msi::Column::build("X").range(0, 0x7fff).int16(),
            msi::Column::build("Y").range(0, 0x7fff).int16(),
            msi::Column::build("Width").range(0, 0x7fff).int16(),
            msi::Column::build("Height").range(0, 0x7fff).int16(),
            msi::Column::build("Text")
                .nullable()
                .localizable()
                .formatted_string(255),
            msi::Column::build("Help")
                .nullable()
                .localizable()
                .category(msi::Category::Text)
                .string(50),
        ],
    )?;
    let rows = rows(data, "RadioButton")
        .iter()
        .map(|row| {
            vec![
                string(&row[0]),
                integer(&row[1]),
                string(&row[2]),
                integer(&row[3]),
                integer(&row[4]),
                integer(&row[5]),
                integer(&row[6]),
                optional_string(&row[7]),
                optional_string(&row[8]),
            ]
        })
        .collect();
    insert(package, "RadioButton", rows)
}

fn create_ui_text_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
    package.create_table(
        "UIText",
        vec![
            msi::Column::build("Key").primary_key().id_string(72),
            msi::Column::build("Text")
                .nullable()
                .localizable()
                .text_string(0),
        ],
    )?;
    let rows = rows(data, "UIText")
        .iter()
        .map(|row| vec![string(&row[0]), optional_string(&row[1])])
        .collect();
    insert(package, "UIText", rows)
}

fn create_launch_condition_table(package: &mut Package, data: &UiData) -> crate::Result<()> {
    package.create_table(
        "LaunchCondition",
        vec![
            msi::Column::build("Condition")
                .primary_key()
                .category(msi::Category::Condition)
                .string(255),
            msi::Column::build("Description")
                .localizable()
                .formatted_string(255),
        ],
    )?;
    let rows = rows(data, "LaunchCondition")
        .iter()
        .map(|row| vec![string(&row[0]), string(&row[1])])
        .collect();
    insert(package, "LaunchCondition", rows)
}

fn license_rtf(settings: &Settings) -> crate::Result<String> {
    let content: String = dialog_text(settings)?
        .chars()
        .map(|character| if character.is_ascii() { character } else { '?' })
        .collect();
    Ok(format!("{{\\rtf1\\ansi\r\n{}\r\n}}", rtf_body(&content)))
}

#[cfg(test)]
mod tests {
    use super::license_rtf;
    use crate::Cli;
    use crate::bundle::settings::Settings;
    use clap::Parser;

    #[test]
    fn license_text_uses_go_msi_rtf_framing() {
        let rtf = license_rtf(&settings()).unwrap();
        assert!(rtf.starts_with("{\\rtf1\\ansi\r\n"));
        assert!(rtf.ends_with("\r\n}"));
        // The dialog shows the standard licenses the manifest's SPDX
        // expression grants, not that expression itself.
        assert!(rtf.contains("MIT License"), "{rtf}");
        assert!(rtf.contains("Apache License"), "{rtf}");
        assert!(
            !rtf.contains("MIT OR Apache-2.0"),
            "the raw expression must be expanded: {rtf}"
        );
    }

    /// The templates the dialog renders are completed from `Cargo.toml`,
    /// and their own line breaks are dropped so that the dialog's word
    /// wrapping — and not the width the source was written at — decides
    /// where the lines end.
    #[test]
    fn license_text_is_filled_in_and_left_for_the_dialog_to_wrap() {
        let rtf = license_rtf(&settings()).unwrap();
        assert!(rtf.contains("Fixture Author"), "{rtf}");
        assert!(!rtf.contains("<year>"), "an unfilled blank: {rtf}");
        assert!(!rtf.contains("<owner>"), "an unfilled blank: {rtf}");
        assert!(!rtf.contains("<description>"), "an unfilled blank: {rtf}");
        assert!(
            !rtf.contains("\\line"),
            "the source's line breaks must not hard-break the dialog: {rtf}"
        );
        assert!(
            rtf.contains("\\par"),
            "paragraphs must still be split: {rtf}"
        );
    }

    /// A package whose manifest declares no license must not reach a
    /// made-up fallback page: generation fails with an error that says how
    /// to fix the manifest.
    #[test]
    fn license_text_requires_a_declared_license() {
        let cli = Cli::try_parse_from(["cargo-bundle", "--format", "msi"]).unwrap();
        let fixture =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/unlicensed");
        let settings = Settings::new(fixture, &cli).unwrap();
        let error = license_rtf(&settings).unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.contains("declares no license"),
            "unexpected error: {message}"
        );
        assert!(
            message.contains("license`") && message.contains("license-file`"),
            "the error must name the manifest keys: {message}"
        );
    }

    fn settings() -> Settings {
        let cli = Cli::try_parse_from(["cargo-bundle", "--format", "msi"]).unwrap();
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/msi-upgrade-code");
        Settings::new(fixture, &cli).unwrap()
    }
}
