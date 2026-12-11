pub(crate) mod appimage;
mod common;
pub(crate) mod deb_bundle;
mod desktop;
mod icons;
pub(crate) mod rpm_bundle;
mod systemd;

// Re-export helpers used by deb/appimage packages.
pub(crate) use common::{create_file_with_data, generate_md5sum, tar_and_gzip_dir, total_dir_size};
pub(crate) use desktop::{DesktopFileOptions, generate_desktop_files};
pub(crate) use icons::{generate_icon_files, install_icon_files};
pub(crate) use systemd::{render_maintainer_scripts, generate_unit_files};
