# Cargo bundle

[![Crates.io](https://img.shields.io/crates/v/cargo-bundle.svg)](https://crates.io/crates/cargo-bundle)
[![Build Status](https://github.com/burtonageo/cargo-bundle/workflows/CI/badge.svg?branch=master)](https://github.com/burtonageo/cargo-bundle/actions?query=branch%3Amaster)

Wrap Rust and Go executables in OS-specific app bundles

## About

`cargo-bundle` generates installers and app bundles for executables built with
`cargo` or `go`.  It can create `.app` bundles and DMGs for macOS, `.deb`
packages and `.AppImage` bundles for Linux, `.msi` installers for Windows, plus
iOS, Android and bare-executable output (iOS support is still experimental).

To install it, run `cargo install cargo-bundle`.

To start using it, add a `[package.metadata.bundle]` section to your project's
`Cargo.toml`.  This section describes the generated bundle: its name,
identifier, icons, resources, services and per-platform packaging options.  The
full manifest format is described below.

Build a bundle for the OS you are on with `cargo bundle` in the directory that
contains `Cargo.toml`.  Add `--release` to bundle a release build, and an
appropriate `--target` to cross-compile, just as you would for `cargo build`.
On macOS the `--target` flag may be repeated to build every architecture and
combine them into a single universal binary with `lipo`, e.g.
`cargo bundle -t aarch64-apple-darwin -t x86_64-apple-darwin`.

## The executable model

A package contains a **set of peer executables**.  Every executable in the set:

* is built by its own compiler invocation and packaged next to the others;
* is independently GUI or non-GUI — **`gui` defaults to `false` for every
  executable, including the first one**;
* carries its own launcher metadata (name, description, category, icon,
  desktop shortcut and Linux `.desktop` settings).

No executable is "main", "primary" or "default".  Declaration order, the order
of repeated `--bin` flags and Cargo's `default-run` have no effect on
selection, GUI status, metadata, launchers, services or entry-point inference.
Where iteration order could change output, it is the deterministic target-name
order.

A **service** is an independent package component that names its host
executable explicitly.  Service registration is never inferred from `gui`:
a GUI executable may host a service, and a non-GUI executable may ship without
one.

Some formats additionally need a single **launch entry point** (a
`CFBundleExecutable` for `.app`, an `AppRun` for an AppImage).  That is a
narrow, format-specific requirement: resolving it never changes which
launchers or services another format would generate, and never makes the
resolved executable "main" for anything else.

### GUI executables

`gui = true` means the executable is a graphical application eligible for its
own launcher: a `.desktop` file on Linux, and Start Menu / Desktop shortcuts on
Windows.  Non-GUI executables receive no application launcher at all.

```toml
[package.metadata.bundle.executables.acme]
gui = true
name = "Acme"
short_description = "The Acme application"
desktop_shortcut = true   # opt-in, defaults to false, requires gui = true
```

`desktop_shortcut = true` on a non-GUI executable is rejected: there is no
launcher to put on the desktop.

## Bundle manifest format

The manifest is deserialized **strictly**: unknown keys are an error that names
the offending key, so a typo or a key from an older schema fails while the
manifest is read instead of being silently ignored.  In particular `main`,
`bins`, `bin`, `example`, `gui`, `desktop_shortcut`, `linux`, `osx`,
`deb_depends`, `appimage_metainfo_path`, `appimage_compression` and the
`apple_signing_*` keys are no longer accepted — see
[Schema changes](#schema-changes).

### Bundle-level settings

`[package.metadata.bundle]` holds package and artifact settings only.  It must
not contain `main`, `bins`, `bin`, `example`, `gui` or `desktop_shortcut`.

* `identifier`: [**REQUIRED**] A nonempty reverse-DNS identifier
  (`"com.example.appname"`).  It names the product, never an executable, and
  every format derives identity from it: `CFBundleIdentifier` on Apple
  platforms, a hashed GUID on Windows, the Android package name.  There is no
  derivation from a selected build artifact.
* `name`: [OPTIONAL] The name of the generated artifact/product.  Falls back
  to the Cargo package name.  It does not name a main executable.
* `icon`: [OPTIONAL] Icons used as the shared default for launchers.  Paths or
  globs; `cargo-bundle` converts between formats as needed.  SVG (Linux),
  ICNS, ICO, PNG and anything the [`image`](https://crates.io/crates/image)
  crate decodes are supported.  High-resolution icons should have `@2x` just
  before the extension.  An executable's own `icon` overrides this default for
  that launcher.
* `version`: [OPTIONAL] Version of the bundle; falls back to the Cargo
  package version.
* `resources`: [OPTIONAL] Files or directories copied into the bundle's
  resource area.  Globs are supported.  Resources are bundle-wide and land
  under package-derived paths (`usr/lib/<package>`, `Contents/Resources`,
  `Resources/` in the install folder), never under a binary name.
* `copyright`: [OPTIONAL] Copyright string.
* `category`: [OPTIONAL] Default launcher category, inherited by executables
  that do not set their own.  A human-readable string (`"Puzzle game"`), an
  [LSApplicationCategoryType](https://developer.apple.com/documentation/bundleresources/information_property_list/lsapplicationcategorytype#possibleValues)
  value, or a GNOME desktop category name; converted per platform.
* `short_description`: [OPTIONAL] Default one-line description, inherited by
  executables that do not set their own; falls back to the Cargo package
  description.
* `long_description`: [OPTIONAL] Longer, multi-line description of the
  package.

Package metadata that is not listed here still comes from `Cargo.toml`:
`version`, `authors`, `license`/`license-file`, `homepage` and `description`.

### Executables

Each `[package.metadata.bundle.executables.<name>]` table declares one
executable to ship.  **Presence in this map opts the target into the bundle**;
there is no separate `bins` list.  The table is a dedicated, non-recursive
type: resources, signing settings, services, installer settings and nested
executables are rejected inside it.

Supported keys:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `kind` | `"bin"` \| `"example"` | `"bin"` | Which Cargo target kind to build |
| `gui` | boolean | `false` | Graphical application with its own launcher |
| `name` | string | — | Launcher/display name |
| `short_description` | string | — | Launcher description |
| `category` | string | bundle `category` | Launcher category |
| `icon` | list of paths/globs | bundle `icon` | Launcher icon set |
| `desktop_shortcut` | boolean | `false` | Also put a shortcut on the desktop (requires `gui = true`) |
| `linux` | table | — | Per-launcher Linux settings, see below |

An empty table is valid and includes a non-GUI executable with defaults:

```toml
[package.metadata.bundle.executables.acme-cli]
```

`kind = "example"` resolves the name against the package's Cargo example
targets and builds it into the examples output directory
(`target/<profile>/examples/<name>`); `kind = "bin"` resolves against the
binary targets.  Unknown targets, duplicate output file names and ambiguous
resolution fail while the settings are read.

```toml
[package.metadata.bundle.executables.demo]
kind = "example"
gui = true
name = "Demo"
```

### Per-GUI Linux launcher settings

Launcher-specific Linux settings live in each executable's `linux` table, not
in the package table:

```toml
[package.metadata.bundle.executables.acme.linux]
exec_args = "%F"
mime_types = ["application/x-acme"]
use_terminal = false
startup_wm_class = "acme"

[package.metadata.bundle.executables.acme.linux.desktop_actions.new-window]
Name = "New Window"
Exec = "acme --new-window"

[package.metadata.bundle.executables.acme.linux.localizations.fr]
Name = "Acme"
Comment = "Application Acme"
```

* `exec_args`: inserted after the executable name in `Exec=` (e.g. `"%F"`).
  See the [Desktop Entry specification](https://specifications.freedesktop.org/desktop-entry-spec/desktop-entry-spec-latest.html#exec-variables).
* `mime_types`: values of the `MimeType=` key.
* `use_terminal`: `Terminal=`; defaults to `false`.
* `startup_wm_class`: value of `StartupWMClass=`.
* `desktop_actions`: `[Desktop Action <id>]` groups.  Each sub-table key is an
  action id; `Name` is required, `Exec` defaults to this executable, `Icon` and
  per-locale `NameLocalized` are optional.
* `localizations`: per-locale translations of the `.desktop` keys.  Each
  sub-table is a locale code (`fr`, `de`, `pt_BR`, …) with optional
  [localestring](https://specifications.freedesktop.org/desktop-entry-spec/latest/recognized-keys.html)
  keys: `Name`, `GenericName`, `Comment`, `Keywords` (a semicolon-separated
  string or a TOML list) and `Icon`.  An encoding part (`fr.UTF-8`) is
  stripped when rendering.  Unlocalized `Name`/`Comment` come from the
  executable's `name`/`short_description`, falling back to the bundle `name`
  and `short_description`.

Every GUI executable gets its own complete set: settings never leak from one
executable to another.

### Platform and format tables

```toml
[package.metadata.bundle.deb]
depends = ["libssl3"]

[package.metadata.bundle.appimage]
metainfo_path = "assets/metainfo.xml"
compression = "lz4"
# entrypoint = "acme-cli"   # only needed in ambiguous headless cases

[package.metadata.bundle.macos]
frameworks = ["WebKit"]
minimum_system_version = "12.0"
# entrypoint = "acme"       # optional; see inference rules

[package.metadata.bundle.apple_signing]
p12 = "secrets/developer-id.p12"
password_env = "APPLE_SIGNING_PASSWORD"
entitlements = "packaging/entitlements.plist"
hardened_runtime = true
timestamp_url = "https://timestamp.example.com"
provisioning_profile = "profiles/app.provisionprofile"
```

The macOS table is spelled `macos`; there is no `osx` alias.

* **`[deb]`** — `depends`: extra `Depends:` entries of the generated package.
* **`[appimage]`**
  * `metainfo_path`: path to an
    [AppStream metainfo](https://www.freedesktop.org/software/appstream/docs/)
    XML file, copied to `usr/share/metainfo/<identifier>.appdata.xml`.  A
    warning is printed when absent.
  * `compression`: SquashFS codec, `"gzip"` (default), `"lz4"`, `"lzo"` or
    `"none"`.
  * `entrypoint`: the executable `AppRun` points at when inference cannot
    decide, see [Entry points](#entry-points).
  The AppImage runtime is downloaded from the official continuous release for
  the target architecture and cached under the user cache directory.  Shared
  libraries are not auto-collected; stage them under `usr/lib` yourself.
* **`[macos]`**
  * `frameworks`: framework names (searched in the standard locations) or
    paths, copied into `Contents/Frameworks/`.  Linking and the rpath remain
    your responsibility; `cargo-bundle` adds
    `@executable_path/../Frameworks` to each shipped executable when
    frameworks were copied.
  * `plugins`: paths copied into `Contents/PlugIns/`.
  * `minimum_system_version`: e.g. `"12.0"`.
  * `url_schemes`: URL schemes the app handles.
  * `info_plist_exts`: files whose contents are appended to `Info.plist`.
  * `localizations`: per-locale `*.lproj/InfoPlist.strings` entries.
  * `dmg_background`: an SVG (ids `app` and `applications`) used as the Finder
    window background of the DMG; see `examples/hello/dmg-background.svg`.
  * `entrypoint`: the executable a `.app`/DMG launches when inference cannot
    decide, see [Entry points](#entry-points).
* **`[msi]`**
  * `elevate`: whether installation requires elevation (a UAC prompt).
    Defaults to `true` (a per-machine install, `ALLUSERS=1`).  `false` writes
    a per-user install that never prompts — only sensible for bundles that need
    no services, since services cannot be installed per user.
  * `upgrade_code`: the product line's `UpgradeCode` GUID, which Windows
    Installer matches on when it looks for an installed version to upgrade.
    Any UUID spelling is accepted (`with or without braces, hyphens or
    urn:uuid:`).  When unset the GUID is derived from the package name and
    authors, so it stays stable across releases as long as those do not
    change.  Once set it must never change, or new versions install side by
    side instead of upgrading.
* **`[android]`** — `version_code`, `min_sdk`, `target_sdk`, `permissions`,
  `signing_key`.
* **`[apple_signing]`** — `p12`, `password_env`, `entitlements`,
  `hardened_runtime`, `timestamp_url`, `provisioning_profile`; see
  [Code signing](#code-signing).
* **`[windows_signing]`** — `certificate_path`, `certificate_password_env`,
  `timestamp_url`.
* **`[linux_signing]`** — `identity_token_env`.

### Services

`[package.metadata.bundle.services.<key>]` declares a service the installer
manages.  `<key>` is a local identifier used to generate installer rows,
elements and unit file names, and is the default service name.  The `msi` and
`wxsmsi` formats install a **Windows service**, `deb` a **systemd unit**; the
other formats cannot install services and print a warning instead.

* `binary`: [**REQUIRED**] The bundled executable that hosts the service.  It
  must name one of the executables selected for the bundle — a table in
  `executables.<name>`, a `--bin` target, or the implicitly selected sole
  binary.  There is no fallback: a missing, unknown or unselected host fails
  before anything is packaged.

Other fields:

* `name`, `display_name`, `description`, `arguments`, `account`, `start`
  (`"auto"` default, `"demand"`, `"disabled"`), `start_on_install`,
  `stop_on_uninstall`, `remove_on_uninstall`.
* Windows-only: `type` (`ownProcess`/`shareProcess`), `error_control`
  (`ignore`/`normal`/`critical`), `password`, `dependencies`, `load_order_group`,
  `interactive`, `vital`, `wait`, `stop_on_install`, `start_on_uninstall`,
  `remove_on_install`.
* Linux-only: `restart` (`no`, `on-success`, `on-failure`, `on-abnormal`,
  `on-abort`, `on-watchdog`, `always`), `enable`, `wanted_by`, `after`,
  `requires`, `wants`.

```toml
[[bin]]
name = "acme"
path = "src/bin/acme.rs"

[[bin]]
name = "acmed"
path = "src/bin/acmed.rs"

[package.metadata.bundle]
identifier = "com.example.acme"

[package.metadata.bundle.executables.acme]
gui = true
name = "Acme"

[package.metadata.bundle.executables.acmed]

[package.metadata.bundle.services.acmed]
name = "acmed"
display_name = "Acme Daemon"
description = "Processes Acme jobs"
binary = "acmed"
start = "auto"
arguments = "--service"
restart = "on-failure"      # Linux only
dependencies = ["RpcSs"]    # Windows only
```

The `deb` package then contains `usr/lib/systemd/system/acmed.service` plus
`postinst`, `prerm` and `postrm` scripts that daemon-reload, enable, start,
stop and remove the unit.  A service-only package with no `.desktop` file is
valid for `deb`, `msi` and `wxsmsi`.

## Selecting executables

### From the manifest

* If one or more `executables.<name>` tables exist, exactly that set ships.
* If there are no executable tables and the package has exactly one Cargo
  binary target, that target is selected implicitly as a non-GUI executable.
* If there are no executable tables and the package has zero or multiple
  binary targets, `cargo bundle` fails and asks for explicit executable
  tables.

### From the command line

* `--bin NAME` may be repeated: it selects exactly the named binary targets
  **as a set**.  No entry is primary and the order of the flags does not
  matter.
* `--example NAME` selects exactly that example target and conflicts with
  `--bin`.
* CLI selection overrides the manifest-selected set, but matching
  `executables.<name>` tables still supply GUI and launcher metadata.  A
  selected executable without a settings table defaults to non-GUI.
* Building all selected targets never depends on which was named first.

### `--binary-path`

`--binary-path PATH` packages an already-built executable instead of running
the compiler.  It is valid only when **exactly one** executable is selected;
a multi-executable selection is rejected with an error naming the selection.
The path must be a regular file.  Cargo metadata is still read for the
manifest and the selected targets; `--release`, `--profile` and `--target`
still select the bundle output directory.

```bash
cargo build --release --bin my-app
cargo bundle --release --bin my-app --binary-path target/release/my-app
```

## Format capabilities

| Format | GUI executables | Non-GUI executables | Launch entry point | Services |
| --- | --- | --- | --- | --- |
| `deb`, `rpm` | any number, one `.desktop` each | any number | none | systemd units |
| `msi`, `wxsmsi` | any number, one Start Menu entry each (+ opt-in Desktop) | any number | none | Windows services |
| `osx`, `dmg` | **at most one** | any number | `CFBundleExecutable` | no |
| `appimage` | **at most one** | any number | `AppRun` | no |
| `ios`, `ipa` | exactly one, and it must be GUI | — | the application executable | no |
| `apk` | exactly one NativeActivity library, and it must be GUI | — | the application executable | no |
| `exe` | any one executable (GUI or not) | — | the shipped executable | no |

Validation runs before anything is built or copied and produces actionable
errors that name the format, the selected GUI executables and the required fix.

### Entry points

A single-application container resolves its launch target as follows.  The
same rules apply to `.app`/DMG and to AppImage (which needs `AppRun` instead
of `CFBundleExecutable`).

* **One GUI executable** — it is the launch target.  If `macos.entrypoint` or
  `appimage.entrypoint` is set, it must name that same executable.
* **No GUI executable, one selected executable** — that executable is inferred
  as the launch target and marked headless: the `.app` gets
  `LSBackgroundOnly = true`, and the AppImage still runs but synthesizes no
  GUI desktop launcher.
* **No GUI executable, several selected executables** —
  `macos.entrypoint`/`appimage.entrypoint` must name one of them; the app is
  marked headless.
* An entry point that is unknown, not part of the selection, or that conflicts
  with the sole GUI executable is rejected.

Headless AppImage with one binary (entry point inferred):

```toml
[package.metadata.bundle]
name = "Acme Tools"
identifier = "com.example.acme.tools"

[package.metadata.bundle.executables.acme-cli]

[package.metadata.bundle.executables.acme-convert]

[package.metadata.bundle.appimage]
entrypoint = "acme-cli"
```

With a single binary the `entrypoint` may be omitted entirely.

## Go programs

Go projects use the same `Cargo.toml` package and `[package.metadata.bundle]`
metadata as Rust projects.  Add a normal `go.mod` file and declare each Go main
package as a `[[bin]]` target whose `path` names a `.go` file in that package:

```toml
[package]
name = "my-go-app"
version = "0.1.0"
description = "My Go application"

[[bin]]
name = "my-go-app"
path = "main.go"

[package.metadata.bundle]
identifier = "com.example.my-go-app"

[package.metadata.bundle.executables.my-go-app]
gui = true
```

For each selected target with a `.go` source, `cargo bundle` runs `go build`;
Rust targets in the same bundle are built with `cargo build`.  The Go compiler
runs in the source file's parent directory, so all `.go` files in that main
package are included.  Mixed Go/Rust bundles work through the executable
tables:

```toml
[[bin]]
name = "rust-app"
path = "src/main.rs"

[[bin]]
name = "go-helper"
path = "cmd/helper/main.go"

[package.metadata.bundle]
identifier = "com.example.mixed"

[package.metadata.bundle.executables.rust-app]
short_description = "The Rust half"

[package.metadata.bundle.executables.go-helper]
short_description = "The Go half"
```

The output layout is preserved, including `target/debug`, `target/release`,
target-triple directories and universal macOS binaries.  `--target` is
translated to Go's `GOOS` and `GOARCH`.  **GUI executables that target Windows
are linked with `-ldflags=-H=windowsgui`** — this is what makes a Go release
build bundled for Windows a GUI subsystem binary instead of a console program
that flashes a console window next to the application's own window; non-GUI
executables keep the console subsystem.  Cargo feature flags are not applicable
to Go targets and are rejected.  Go profile flags select the bundle output
directory but are not passed to `go build`.  Install Go on `PATH`, or set the
`GO` environment variable to select a different Go compiler executable.

## Flags

  ```plaintext
  -b, --bin <NAME>           Bundle the specified binary; may be repeated to
                             select a set of binary targets
  -e, --example <NAME>       Bundle the specified example target (conflicts with --bin)
  -f, --format <FORMAT>      Which bundle format to produce
                             [possible values: apk, deb, ios, ipa, msi, wxsmsi, osx, dmg,
                              rpm, appimage, exe]
  -r, --release              Build a bundle from a target built in release mode
      --profile <NAME>       Build a bundle from a target build using the given profile
      --binary-path <PATH>   Bundle this already-built executable instead of running the
                             compiler (exactly one executable must be selected)
  -t, --target <TRIPLE>      Build a bundle for the target triple. May be repeated to combine
                             several architectures into a universal binary (macOS only)
      --features <FEATURES>  Set crate features for the bundle. Eg: `--features "f1 f2"`
      --all-features         Build a bundle with all crate features
      --no-default-features  Build a bundle without the default crate features
  -p, --package <SPEC>       The name of the package to bundle. If not specified, the root
                             package will be used
  -h, --help                 Print help
  -V, --version              Print version
  ```

## Targets

  ```bash
  aarch64-unknown-linux-gnu     ARM64 Linux (kernel 4.1, glibc 2.17+) 1
  i686-pc-windows-gnu           32-bit MinGW (Windows 7+) 2 3
  i686-pc-windows-msvc          32-bit MSVC (Windows 7+) 2 3
  i686-unknown-linux-gnu        32-bit Linux (kernel 3.2+, glibc 2.17+) 3
  x86_64-apple-darwin           64-bit macOS (10.12+, Sierra+)
  x86_64-pc-windows-gnu         64-bit MinGW (Windows 7+) 2
  x86_64-pc-windows-msvc        64-bit MSVC (Windows 7+) 2
  x86_64-unknown-linux-gnu      64-bit Linux (kernel 3.2+, glibc 2.17+)
  ```

## Code signing

Apple application bundles and DMGs are signed in-process with the pure-Rust
[`apple-codesign`](https://crates.io/crates/apple-codesign) library.  Export
the Developer ID certificate and private key from Keychain Access as a `.p12`
file and configure it in the `apple_signing` table:

```toml
[package.metadata.bundle.apple_signing]
p12 = "secrets/developer-id.p12"
password_env = "APPLE_SIGNING_PASSWORD"
entitlements = "packaging/entitlements.plist"
hardened_runtime = true
timestamp_url = "https://timestamp.example.com"
provisioning_profile = "profiles/app.provisionprofile"
```

The password is read from the `password_env` variable; when it is omitted the
`.p12` is treated as passwordless.  The provisioning profile is embedded
before signing so the signature seals it.  The same implementation works on
Linux, Windows and macOS; no `codesign` or other signing executable is
spawned.  It signs the finished `.app` before DMG creation and then the final
DMG itself.  It does not notarize artifacts.  Do not modify a signed app or
DMG afterwards: changing an executable, framework, plugin, resource or disk
image invalidates its signature.  Keep the `.p12` file and its password in CI
secrets, never in version control.

Windows `.exe` and `.msi` artifacts can be Authenticode-signed with a PKCS#12
certificate.  This support is **not enabled by default** because it links the
vendored `osslsigncode` implementation, which is GPL-3.0-or-later (with an
OpenSSL linking exception).  Build or install cargo-bundle with the explicit
feature only if those terms are acceptable for the binary you distribute:

```bash
cargo install cargo-bundle --features windows-signing
```

```toml
[package.metadata.bundle.windows_signing]
certificate_path = "secrets/publisher.p12"
certificate_password_env = "WINDOWS_CERTIFICATE_PASSWORD"
timestamp_url = "https://timestamp.example.com"
```

`timestamp_url` is optional and is sent as an RFC 3161 timestamp request.
Supplying Windows signing metadata to a cargo-bundle executable that was not
built with `windows-signing` is an error rather than silently emitting an
unsigned artifact.  Signatures are applied to the final generated `.exe` or
`.msi`, so later changes invalidate them.

Linux artifacts use keyless [Sigstore](https://www.sigstore.dev/) signing when
configured:

```toml
[package.metadata.bundle.linux_signing]
identity_token_env = "SIGSTORE_ID_TOKEN"
```

Every generated `.deb`, `.rpm` or `.AppImage` then receives an adjacent
`<artifact>.sigstore.json` Sigstore bundle containing the signature,
certificate and transparency-log proof.  The original artifact is unchanged;
publish the sidecar bundle with it.  The token must be fresh and normally
comes from your CI provider's OIDC integration.

* note: Github Actions and Bitbucket Pipelines both have Apple MacOS build runners/containers available to use for free

## Examples

Runnable example projects covering every manifest option, format and
command-line flag live in [`examples/`](examples/README.md); the snippets
below are extracts from them.

### Several peer executables, launchers and a service

```toml
[package]
name = "acme-suite"
version = "1.0.0"
edition = "2024"
description = "Acme applications and tools"

[[bin]]
name = "acme"
path = "src/bin/acme.rs"

[[bin]]
name = "acme-admin"
path = "src/bin/acme-admin.rs"

[[bin]]
name = "acme-cli"
path = "src/bin/acme-cli.rs"

[[bin]]
name = "acmed"
path = "src/bin/acmed.rs"

[package.metadata.bundle]
name = "Acme Suite"
identifier = "com.example.acme"
resources = ["assets"]

[package.metadata.bundle.executables.acme]
gui = true
name = "Acme"
short_description = "The Acme application"
icon = ["icons/acme.png"]
category = "Utility"
desktop_shortcut = true

[package.metadata.bundle.executables.acme.linux]
exec_args = "%F"
mime_types = ["application/x-acme"]

[package.metadata.bundle.executables.acme-admin]
gui = true
name = "Acme Administration"
short_description = "Administer Acme"
icon = ["icons/acme-admin.png"]

[package.metadata.bundle.executables.acme-cli]
# Ships as a non-GUI executable without an application launcher.

[package.metadata.bundle.executables.acmed]
# Also non-GUI; service registration is explicit below.

[package.metadata.bundle.services.acmed]
binary = "acmed"
display_name = "Acme Daemon"
description = "Processes Acme jobs"
start = "auto"
arguments = "--service"
restart = "on-failure"

[package.metadata.bundle.deb]
depends = ["libssl3"]

[package.metadata.bundle.macos]
# A `.app` cannot represent two GUI launchers, so this selection is only
# buildable as `deb`/`msi`/`wxsmsi`; building those from it remains valid.
```

A headless AppImage of the same idea:

```toml
[package.metadata.bundle]
name = "Acme Tools"
identifier = "com.example.acme.tools"

[package.metadata.bundle.executables.acme-cli]

[package.metadata.bundle.executables.acme-convert]

[package.metadata.bundle.appimage]
entrypoint = "acme-cli"
```

### A Cargo example target

```toml
[[example]]
name = "demo"
path = "examples/demo.rs"

[package.metadata.bundle.executables.demo]
kind = "example"
gui = true
name = "Demo"
```

### Mixed Rust and Go

```toml
[[bin]]
name = "mixed-rust"
path = "src/main.rs"

[[bin]]
name = "mixed-go"
path = "cmd/helper/main.go"

[package.metadata.bundle]
identifier = "com.example.mixed-app"

[package.metadata.bundle.executables.mixed-rust]
short_description = "The Rust half of a mixed-language bundle"

[package.metadata.bundle.executables.mixed-go]
short_description = "The Go half of a mixed-language bundle"
```

### Signing

```toml
[package.metadata.bundle]
name = "Signed App"
identifier = "com.example.signed"

[package.metadata.bundle.executables.signed-app]
gui = true

[package.metadata.bundle.apple_signing]
p12 = "secrets/developer-id.p12"
password_env = "APPLE_SIGNING_PASSWORD"
provisioning_profile = "profiles/app.provisionprofile"
entitlements = "packaging/entitlements.plist"
hardened_runtime = true
timestamp_url = "https://timestamp.example.com"

[package.metadata.bundle.windows_signing]
certificate_path = "secrets/publisher.p12"
certificate_password_env = "WINDOWS_CERTIFICATE_PASSWORD"
timestamp_url = "https://timestamp.example.com"
```

## Schema changes

The clean-sheet schema replaced the previous primary-executable model.  Old
keys fail with an error naming the key rather than being accepted through
aliases:

| Old | New |
| --- | --- |
| `main`, `bins` (list) | `[package.metadata.bundle.executables.<name>]` tables |
| `[package.metadata.bundle.bin.<name>]` | `[package.metadata.bundle.executables.<name>]` |
| `[package.metadata.bundle.example.<name>]` | same table with `kind = "example"` |
| bundle-level `gui`, `desktop_shortcut` | per-executable `gui`, `desktop_shortcut` |
| `[package.metadata.bundle.linux]` | `[...executables.<name>.linux]` |
| `[package.metadata.bundle.osx]` | `[package.metadata.bundle.macos]` |
| `deb_depends` | `[package.metadata.bundle.deb] depends` |
| `appimage_metainfo_path`, `appimage_compression` | `[package.metadata.bundle.appimage]` |
| `apple_signing_*`, `apple_provisioning_profile` | `[package.metadata.bundle.apple_signing]` |
| service `binary` optional, defaulting to the main executable | `binary` required, naming a selected executable |

## Contributing

`cargo-bundle` has ambitions to be inclusive project and welcome contributions
from anyone.  Please abide by the Rust code of conduct.

## Status

Very early alpha. Expect the format of the `[package.metadata.bundle]` section
to change, and there is no guarantee of stability.

## License

This program is licensed either under the terms of the
[Apache Software License](http://www.apache.org/licenses/LICENSE-2.0), or the
[MIT License](https://opensource.org/licenses/MIT).
