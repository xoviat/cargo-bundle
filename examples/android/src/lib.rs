//! The NativeActivity library that ships inside the APK.
//!
//! cargo-bundle packages a single executable into `lib/arm64-v8a/` (or the
//! ABI of the requested `--target`), so the input must be a `cdylib` named
//! `lib<name>.so` - pass it with `--binary-path`, as the manifest's comment
//! explains.  A real application uses the [`android-activity`] crate (or
//! `ndk-glue`) so the runtime calls [`android_main`] with an
//! `ANativeActivity`; this stub keeps the example buildable without the
//! Android NDK.
//!
//! [`android-activity`]: https://crates.io/crates/android-activity

/// Entry point the Android runtime invokes for a NativeActivity.
#[no_mangle]
pub extern "C" fn android_main(_activity: *mut std::ffi::c_void) {
    // A real application would create its window here and enter its event
    // loop, typically through `android-activity` + `winit`.
    println!("android-demo: native activity started");
}
