//! systemd unit generation for Linux packages.
//!
//! A service declared in `[package.metadata.bundle.services.<key>]` becomes a
//! `<name>.service` unit under `/usr/lib/systemd/system`, plus the Debian
//! maintainer scripts that enable, start, stop and remove it.

use crate::bundle::Settings;
use crate::bundle::common::print_warning;
use crate::bundle::settings::{ServiceKind, ServiceSettings};
use std::fmt::Write;
use std::path::Path;

/// The unit file name of a service, e.g. `acme-worker.service`.
pub fn unit_file_name(service: &ServiceSettings, key: &str) -> String {
    format!("{}.service", service.service_name(key))
}

/// Writes one unit file per configured service under `data_dir`.
pub fn generate_unit_files(settings: &Settings, data_dir: &Path) -> crate::Result<()> {
    let Some(services) = settings.services() else {
        return Ok(());
    };
    for (key, service) in services {
        let contents = render_unit(settings, key, service, "/usr/bin")?;
        let path = data_dir
            .join("usr/lib/systemd/system")
            .join(unit_file_name(service, key));
        let mut file = crate::bundle::common::create_file(&path)?;
        std::io::Write::write_all(&mut file, contents.as_bytes())?;
        std::io::Write::flush(&mut file)?;
    }
    Ok(())
}

/// Renders the unit file for one service.
///
/// `bin_dir` is the absolute directory the package installs executables into,
/// because systemd requires an absolute `ExecStart`.
pub fn render_unit(
    settings: &Settings,
    key: &str,
    service: &ServiceSettings,
    bin_dir: &str,
) -> crate::Result<String> {
    let service_name = service.service_name(key);
    validate_unit_name(service_name)?;
    let executable = settings.service_executable(service)?;
    if matches!(service.kind(), ServiceKind::ShareProcess) {
        print_warning(&format!(
            "Service `{service_name}` sets `type = \"shareProcess\"`, which systemd has no \
             equivalent for; the unit is rendered with `Type=simple`",
        ))?;
    }

    let description = service
        .description
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            service
                .display_name
                .as_deref()
                .filter(|value| !value.is_empty())
        })
        .unwrap_or(service_name);

    let mut unit = String::new();
    writeln!(unit, "[Unit]")?;
    writeln!(unit, "Description={description}")?;
    for name in service.requires.iter().flatten() {
        writeln!(unit, "Requires={name}")?;
    }
    for name in service.wants.iter().flatten() {
        writeln!(unit, "Wants={name}")?;
    }
    for name in service.after.iter().flatten() {
        writeln!(unit, "After={name}")?;
    }
    writeln!(unit)?;

    writeln!(unit, "[Service]")?;
    writeln!(unit, "Type=simple")?;
    let exec_start = match service.arguments.as_deref().filter(|args| !args.is_empty()) {
        Some(arguments) => format!("{bin_dir}/{executable} {arguments}"),
        None => format!("{bin_dir}/{executable}"),
    };
    writeln!(unit, "ExecStart={exec_start}")?;
    if let Some(account) = service
        .account
        .as_deref()
        .filter(|account| !account.is_empty())
        && !matches!(
            account.to_ascii_lowercase().as_str(),
            "localsystem" | "system" | "nt authority\\system"
        )
    {
        writeln!(unit, "User={account}")?;
    }
    writeln!(unit, "Restart={}", service.systemd_restart().as_str())?;
    writeln!(unit)?;

    writeln!(unit, "[Install]")?;
    for target in service.systemd_wanted_by() {
        writeln!(unit, "WantedBy={target}")?;
    }
    Ok(unit)
}

/// Renders the Debian maintainer scripts that install, stop and remove the
/// configured units, as `(file name, contents)` pairs.  The scripts are
/// written into the `control` directory of the package.
pub fn render_maintainer_scripts(settings: &Settings) -> crate::Result<Vec<(String, String)>> {
    let Some(services) = settings.services() else {
        return Ok(Vec::new());
    };

    let mut postinst = String::from(
        "#!/bin/sh\nset -e\n\ncase \"$1\" in\n    configure)\n        systemctl daemon-reload || true\n",
    );
    let mut prerm = String::from(
        "#!/bin/sh\nset -e\n\ncase \"$1\" in\n    remove|upgrade|deconfigure)\n",
    );
    let mut postrm = String::from("#!/bin/sh\nset -e\n\ncase \"$1\" in\n    purge)\n");
    for (key, service) in services {
        let unit = unit_file_name(service, key);
        if service.systemd_enable() {
            writeln!(postinst, "        systemctl enable {unit} || true")?;
        }
        if service.start_on_install() {
            writeln!(postinst, "        systemctl start {unit} || true")?;
        }
        if service.stop_on_uninstall() {
            writeln!(prerm, "        systemctl stop {unit} || true")?;
        }
        if service.remove_on_uninstall() {
            writeln!(postrm, "        systemctl disable {unit} || true")?;
        }
    }
    postinst.push_str("        ;;\nesac\n\nexit 0\n");
    prerm.push_str("        ;;\nesac\n\nexit 0\n");
    postrm.push_str("        ;;\nesac\n\nsystemctl daemon-reload || true\n\nexit 0\n");

    let mut scripts = vec![("postinst".to_string(), postinst)];
    if prerm.contains("systemctl stop") {
        scripts.push(("prerm".to_string(), prerm));
    }
    scripts.push(("postrm".to_string(), postrm));
    Ok(scripts)
}

/// Systemd unit names may only contain letters, digits and `:_.-@`.
fn validate_unit_name(name: &str) -> crate::Result<()> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-' | '@'));
    if !valid {
        anyhow::bail!(
            "Invalid service name `{name}`: systemd unit names may only contain letters, digits \
             and the characters `:_.-@`"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names_are_validated() {
        assert!(validate_unit_name("acme-worker").is_ok());
        assert!(validate_unit_name("acme.worker:2").is_ok());
        assert!(validate_unit_name("").is_err());
        assert!(validate_unit_name("acme worker").is_err());
        assert!(validate_unit_name("acme/worker").is_err());
    }

    #[test]
    fn unit_name_defaults_to_the_table_key() {
        assert_eq!(
            unit_file_name(&ServiceSettings::default(), "worker"),
            "worker.service"
        );
        let named = ServiceSettings {
            name: Some("acme-worker".to_string()),
            ..ServiceSettings::default()
        };
        assert_eq!(unit_file_name(&named, "worker"), "acme-worker.service");
    }
}
