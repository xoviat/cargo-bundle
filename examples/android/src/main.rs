//! The package's binary target: it makes the crate a normal, host-buildable
//! program (`cargo run` prints the packaging recipe), and its presence in
//! `[package.metadata.bundle.executables]` is what selects the executable
//! set for `cargo bundle`.
//!
//! The `apk` format never ships this file - it packages the NativeActivity
//! library given with `--binary-path` instead.  Every other format (`deb`,
//! `msi`, ...) packages this binary as usual.

fn main() {
    println!("android-demo: host-side build; to package an APK:");
    println!("  cargo build --target aarch64-linux-android --release --lib");
    println!("  cargo bundle --format apk --target aarch64-linux-android --release \\",);
    println!("    --binary-path target/aarch64-linux-android/release/libandroid_native.so",);
}
