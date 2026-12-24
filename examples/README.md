# cargo-bundle examples

Runnable example projects that together exercise every capability and option
of `cargo-bundle`.  Each directory is a **standalone crate** with its own
`[workspace]`, so you can build and bundle any of them on its own:

```bash
cargo install cargo-bundle
cd examples/<name>
cargo bundle --format deb        # or osx, dmg, msi, appimage, ...
```

Add `--release` for a release bundle, and see each manifest - they are
heavily commented - for the options in play.

## The examples

| Example | Showcases | Typical formats |
| --- | --- | --- |
| [`hello`](hello) | Minimal GUI application: bundle `name`/`identifier`, icon globs (SVG + PNG), `category`, short/long descriptions, a per-executable `gui = true` launcher, `macos.dmg_background`, and a per-user `msi.elevate = false` install | `osx`, `dmg`, `deb`, `msi` |
| [`goodbye`](goodbye) | PNG icons, AppStream metadata (`appimage.metainfo_path`) and localized `.desktop` keys (`executables.<name>.linux.localizations`) | `appimage`, `deb`, `osx` |
| [`suite`](suite) | The full manifest: four **peer executables** (two GUI, two non-GUI), per-executable `name`/`short_description`/`category`/`icon` overrides, `desktop_shortcut`, the complete `linux` launcher table (`exec_args`, `mime_types`, `use_terminal`, `startup_wm_class`, `desktop_actions`, `localizations` with `NameLocalized` and both `Keywords` forms), bundle `resources` (directory + glob), `version`/`copyright` overrides, `deb.depends`, `msi.upgrade_code`, and a service carrying **every** Windows and systemd service key | `deb`, `rpm`, `msi`, `wxsmsi` |
| [`headless`](headless) | Several non-GUI executables with no launcher at all, the **required entry points** for single-application containers (`macos.entrypoint`, `appimage.entrypoint`) and `appimage.compression` | `deb`, `msi`, `osx`, `dmg`, `appimage` |
| [`example-target`](example-target) | Cargo **example targets**: `kind = "example"` ships `[[example]]` targets from the examples output directory, while a `[[bin]]` without an `executables` table stays unselected | `deb`, `msi`, `osx`, `appimage` |
| [`macos`](macos) | Every `[package.metadata.bundle.macos]` key: `frameworks`, `plugins`, `minimum_system_version`, `url_schemes`, `info_plist_exts`, `localizations`, `dmg_background`, `entrypoint` | `osx`, `dmg` (macOS only) |
| [`signing`](signing) | All three signing tables: `apple_signing` (`.p12`, `password_env`, `entitlements`, `hardened_runtime`, `timestamp_url`, `provisioning_profile`), `windows_signing` (`certificate_path`, `certificate_password_env`, `timestamp_url`) and `linux_signing` (`identity_token_env`). **Needs secrets - see below** | `osx`, `dmg`, `ipa`, `msi`, `exe`, `deb`, `rpm`, `appimage` |
| [`android`](android) | The `[package.metadata.bundle.android]` table (`version_code`, `min_sdk`, `target_sdk`, `permissions`, `signing_key`) and the NativeActivity workflow: a `cdylib` named `lib<name>.so` packaged with `--binary-path` | `apk`, `deb`, `msi` |
| [`ios`](ios) | iOS bundling: exactly one GUI executable, a device target and where device signing lives | `ipa`, `osx`, `deb` |
| [`service`](service) | A real Windows service host (`windows-service`), **implicit selection** (no `executables` table: the sole binary is selected as a non-GUI executable) and the full Windows service option set | `msi`, `wxsmsi` (Windows only) |
| [`go-app`](go-app) | Pure Go package: `[[bin]]` targets naming `.go` files, `go build` in place of `cargo build`, and `gui = true` linking Windows releases with `-H=windowsgui` | `deb`, `msi`, `osx` |
| [`mixed`](mixed) | Mixed Rust + Go bundle: each target built by its own compiler and packaged side by side | `deb`, `msi` |

## Where every option lives

**Bundle-level** (`[package.metadata.bundle]`): `name`, `identifier`,
`version`, `icon`, `resources`, `copyright`, `category`, `short_description`,
`long_description` - all in [`suite`](suite); `hello` and `goodbye` show the
smaller variants.

**Executables** (`[package.metadata.bundle.executables.<name>]`): `kind`
([`example-target`](example-target)), `gui`, `name`, `short_description`,
`category`, `icon`, `desktop_shortcut`, the `linux` sub-table and the empty
table form ([`suite`](suite)); implicit selection with no table at all
([`service`](service)).

**Platform tables**: `[deb] depends` ([`suite`](suite));
`[appimage] metainfo_path` ([`goodbye`](goodbye)), `compression`,
`entrypoint` ([`headless`](headless)); all of `[macos]`
([`macos`](macos), with `dmg_background` also in [`hello`](hello) and
`entrypoint` in [`headless`](headless)); `[msi] elevate`
([`hello`](hello), [`suite`](suite)) and `upgrade_code`
([`suite`](suite)); all of `[android]` ([`android`](android)).

**Signing**: `apple_signing`, `windows_signing`, `linux_signing` - all in
[`signing`](signing), which the iOS example points at for device profiles.

**Services** (`[package.metadata.bundle.services.<key>]`): required `binary`
plus the Windows keys (`type`, `error_control`, `account`, `dependencies`,
`arguments`, `vital`, `wait`, the start/stop/remove flags) in
[`service`](service) and [`suite`](suite); the systemd keys (`restart`,
`enable`, `wanted_by`, `after`, `requires`, `wants`) in [`suite`](suite).

## Command-line recipes

Selection and prebuilt binaries:

```bash
cargo bundle --bin acme --bin acmed        # select a set of binaries; order
                                           # and repetition carry no meaning
cargo bundle --example demo                # select an example target
                                           # (conflicts with --bin)
cargo bundle --release --bin my-app \
  --binary-path target/release/my-app      # package an already-built file
                                           # (exactly one executable)
```

Build modes, features and packages:

```bash
cargo bundle                               # host, debug profile
cargo bundle --release
cargo bundle --profile dist                # any custom cargo profile
cargo bundle --features "f1 f2"
cargo bundle --all-features
cargo bundle --no-default-features
cargo bundle -p some-member                # workspace member to bundle
```

Cross-compiling and universal macOS binaries:

```bash
cargo bundle --format msi --target x86_64-pc-windows-msvc
cargo bundle --format apk --target aarch64-linux-android \
  --binary-path target/aarch64-linux-android/debug/libandroid_native.so
cargo bundle --format ipa --target aarch64-apple-ios
cargo bundle --format osx \
  -t aarch64-apple-darwin -t x86_64-apple-darwin   # universal binary
```

Formats: run `cargo bundle --help` for the authoritative list: `apk`,
`deb`, `ios`, `ipa`, `msi`, `wxsmsi`, `osx`, `dmg`, `rpm`, `appimage`,
`exe`.

## Things to know before you build

* **Platform limits.**  `osx`/`dmg` build on macOS; `appimage` downloads its
  runtime for the target architecture; `ios`/`ipa` need an iOS device
  target; `apk` needs an NDK-built `cdylib`; the `service` example's source
  talks to the Windows Service Control Manager and only compiles on
  Windows.
* **Format selection rules.**  `osx`, `dmg` and `appimage` accept at most
  one GUI executable; `ios`, `ipa`, `apk` and `exe` require exactly one
  executable.  `suite` therefore builds only as `deb`/`rpm`/`msi`/`wxsmsi`,
  and violations fail before anything is built, with an error naming the
  format and the offending selection.
* **Signing needs secrets.**  [`signing`](signing) is deliberately not
  bundleable out of the box: delete the tables you do not use, or supply
  `secrets/developer-id.p12`, `secrets/publisher.p12`, the provisioning
  profile and the environment variables they name (`APPLE_SIGNING_PASSWORD`,
  `WINDOWS_CERTIFICATE_PASSWORD`, `SIGSTORE_ID_TOKEN`).  Never commit key
  material.  `[windows_signing]` additionally requires cargo-bundle built
  with `--features windows-signing` (which links GPL-3.0-or-later code).
* **Android signing key.**  [`android`](android) points at
  `release-signing.pem`, which you must provide (or remove the line to get an
  unsigned APK that cannot be installed).
* **Go.**  [`go-app`](go-app) and [`mixed`](mixed) need a Go compiler on
  `PATH` (or the `GO` environment variable).
* **Services and formats.**  `msi`/`wxsmsi` install Windows services, `deb`
  systemd units; every other format warns and ignores the `services` table.
  `desktop_shortcut` is honoured by `msi`/`wxsmsi` only.
