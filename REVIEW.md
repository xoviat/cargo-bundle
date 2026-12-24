# Implementation prompt: clean-sheet executable and bundle model

Implement the following design in this repository. This is a **clean-sheet redesign**, not a migration: do not preserve the old manifest schema, do not add compatibility aliases, and do not retain primary/main-executable behavior merely to minimize the diff. Update all code, tests, fixtures, examples, and documentation to use the new model.

The design is based on two principles:

1. A package contains a set of peer executables. Each executable is independently GUI or non-GUI, and a service definition explicitly references its host executable.
2. Some artifact formats need a **launch entry point**. That is a narrow, format-specific requirement. An entry point is not a main executable and must not affect metadata inheritance, GUI defaults, executable selection, service defaults, or the status of other executables.

Do not move custom cargo-bundle keys into Cargo's real `[[bin]]` tables. Cargo warns about unknown target keys and does not expose them through `cargo metadata`. Keep cargo-bundle configuration under `[package.metadata.bundle]`.

## 1. Remove the primary/main-executable model

Remove the concept throughout the implementation, including:

- `BuildArtifact::Main` and equivalent special cases;
- treating the first `bins` entry as primary;
- treating the first repeated `--bin` value as primary;
- selecting or overlaying bundle settings according to a primary target;
- making the first executable GUI by default;
- storing the primary executable first and assigning it special metadata;
- defaulting a service's `binary` to the primary executable;
- using the primary binary name for package-wide resources, documentation, icons, output names, or identity;
- format backends reading a global `Settings::binary_name()` or `Settings::binary_path()` when they should operate on the executable set or resolve a format-specific entry point.

Do not introduce a replacement named `main`, `primary`, or `default_executable`. Do not use Cargo's `default-run` to recreate that concept.

It is acceptable to have helpers such as `single_executable()` or `launch_executable()` when a particular backend has a genuine single-target requirement. Their names and use must make that restriction explicit.

Use deterministic target-name ordering where iteration order affects output. Declaration order and CLI argument order must have no semantic significance.

## 2. New manifest schema

### 2.1 Bundle-level settings

`[package.metadata.bundle]` contains package/artifact settings only. It must not contain `main`, `bins`, `bin`, `example`, `gui`, or `desktop_shortcut`.

Retain appropriate bundle-level fields such as:

- `name`;
- `identifier`;
- `version`;
- `resources`;
- `copyright`;
- shared default `icon`, `category`, and description metadata where useful;
- platform, installer, signing, service, and executable subtables described below.

The bundle name identifies the generated artifact/product. It does not name a main executable. Continue to use ordinary Cargo package metadata as the fallback for bundle version, authors, license, homepage, and descriptions. Require a nonempty bundle `identifier`; remove identifier derivation based on the selected build artifact.

Use strict deserialization with unknown-field rejection. Old keys must fail with useful errors rather than being ignored or accepted through aliases.

### 2.2 Executables

Each `[package.metadata.bundle.executables.<name>]` table declares one executable to ship. Presence in this map opts the target into the bundle; there is no separate `bins` list.

Use a dedicated, non-recursive `ExecutableSettings` type. A `BTreeMap<String, ExecutableSettings>` is preferred. Do not deserialize an executable table into another complete `BundleSettings`.

Supported executable fields:

- `kind`: optional, `"bin"` by default or `"example"` for a Cargo example target;
- `gui`: optional boolean, default `false` for **every** executable;
- `name`: optional launcher/display name;
- `short_description`: optional launcher description;
- `category`: optional launcher category;
- `icon`: optional launcher icon set;
- `desktop_shortcut`: optional boolean, default `false`;
- `linux`: optional per-launcher Linux settings described below.

An empty table is valid and includes a non-GUI executable with defaults:

```toml
[package.metadata.bundle.executables.acme-cli]
```

`gui = true` means the executable is a graphical application eligible for its own launcher: a `.desktop` file on Linux and Start Menu/Desktop shortcuts where supported. Non-GUI executables receive no application launcher. Services are configured independently and are not inferred from `gui`.

`desktop_shortcut = true` requires `gui = true`; reject the contradictory configuration. It remains opt-in for every GUI executable.

Per-executable launcher metadata must not contain resources, signing settings, services, installer settings, nested executables, or other bundle-wide fields. Reject misplaced keys.

Resolve `kind = "bin"` against Cargo binary targets and `kind = "example"` against Cargo example targets. This replaces the old recursive `bin.<name>` and `example.<name>` bundle-settings maps. Detect unknown targets, duplicate output file names, and ambiguous target resolution early.

### 2.3 Per-GUI Linux launcher settings

The current bundle-level Linux launcher settings are primary-executable settings in disguise. Move launcher-specific fields into each executable:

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

Move all applicable launcher fields, including localizations, desktop actions, MIME types, arguments, terminal behavior, and startup WM class. Every GUI executable gets its own complete settings; do not give these fields only to the first or entry-point executable.

Linux package dependencies and AppImage container settings are not per-launcher settings and belong in their separate package/format tables.

### 2.4 Platform and format tables

Make the platform-table convention consistent while updating the schema:

```toml
[package.metadata.bundle.deb]
depends = ["libssl3"]

[package.metadata.bundle.appimage]
metainfo_path = "assets/metainfo.xml"
compression = "lz4"
# entrypoint = "acme-cli"  # only needed in ambiguous headless cases

[package.metadata.bundle.macos]
frameworks = ["WebKit.framework"]
minimum_system_version = "12.0"
# entrypoint = "acme"  # optional; see inference rules

[package.metadata.bundle.apple_signing]
p12 = "secrets/developer-id.p12"
password_env = "APPLE_SIGNING_PASSWORD"
entitlements = "packaging/entitlements.plist"
hardened_runtime = true
timestamp_url = "https://timestamp.example.com"
provisioning_profile = "profiles/app.provisionprofile"
```

Use `macos`, not `osx`; do not retain an `osx` alias. Replace top-level `deb_depends`, `appimage_metainfo_path`, `appimage_compression`, `apple_signing_*`, and `apple_provisioning_profile` with these tables. Keep the existing MSI, Android, Windows-signing, and Linux-signing concepts in typed tables, renaming only where needed for consistency.

## 3. Complete manifest example

This illustrates the intended model: two peer GUI applications, one ordinary CLI, and one service host. None is main.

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

[package.metadata.bundle.appimage]
# This AppImage is invalid because it has two GUI applications.
# Building deb/msi from the same selection remains valid.

[package.metadata.bundle.macos]
# Likewise, a .app/DMG cannot represent both GUI launchers.
```

Add a separate valid headless-AppImage example to the documentation:

```toml
[package.metadata.bundle]
name = "Acme Tools"
identifier = "com.example.acme.tools"

[package.metadata.bundle.executables.acme-cli]

[package.metadata.bundle.executables.acme-convert]

[package.metadata.bundle.appimage]
entrypoint = "acme-cli"
```

Update **all** repository examples and fixtures to the new schema. Do not leave old-model examples in `Readme.md`, `examples/`, `tests/fixtures/`, inline test manifests, comments, or error messages.

## 4. Executable selection and building

### Manifest selection

Without CLI target selection:

- If one or more `executables.<name>` tables exist, ship exactly that set.
- If there are no executable tables and the package has exactly one Cargo binary target, select that target implicitly as a non-GUI executable.
- If there are no executable tables and the package has zero or multiple binary targets, fail with an error asking for explicit executable tables.
- Never infer a primary target from declaration order or `default-run`.

### CLI selection

Retain convenient target selection but remove order-dependent behavior:

- Repeated `--bin NAME` selects exactly the named binary targets as a set. No entry is primary.
- `--example NAME` selects exactly that example target and conflicts with `--bin`.
- CLI selection overrides the manifest-selected set, but matching `executables.<name>` tables may still supply GUI and launcher metadata.
- A selected executable without a settings table defaults to non-GUI.
- Building all selected targets must not depend on which was named first.

A singular `--binary-path` is valid only when exactly one executable is selected. Reject it for multi-executable selections with a clear error; do not attach the prebuilt path to an implicitly primary member. Preserve single-target prebuilt behavior, including Android's NativeActivity input requirements.

Refactor build planning so every executable carries its own target kind, source path, output path, and universal-input paths. Build every selected Rust target and every selected Go target. Examples use the examples output directory. Universal binary merging remains per executable.

## 5. Services

A service is an independent package component with an explicit host:

```toml
[package.metadata.bundle.services.acmed]
binary = "acmed"
```

Make `binary` required. Validate that it names an executable in the selected set. Remove every fallback to a main executable or first executable.

Do not infer service registration from `gui = false`, and do not forbid an unusual service host solely because it is marked GUI. GUI status controls launchers; service configuration controls service installation.

Windows services and systemd units must reference the correct executable regardless of declaration order. A bundle containing only non-GUI executables and services must be valid for MSI/WiX MSI and DEB.

## 6. Format capabilities and entry-point resolution

Replace `supports_multiple_gui_apps()` as the sole validation abstraction with explicit format capabilities/rules. Validation must run before building or copying files where possible and must produce actionable errors naming the format, selected GUI executables, and required fix.

### MSI and WiX MSI

- Permit any number of GUI executables, including zero.
- Permit any number of non-GUI executables.
- Create Start Menu entries for every GUI executable and Desktop shortcuts only for those opting in.
- With zero GUI executables, create no application shortcuts or Start Menu application folder solely for shortcuts.
- Product identity, product icons, services, registry entries, and other package metadata must not come from the first GUI executable.

### DEB and RPM

- Permit any number of GUI executables, including zero.
- Generate one `.desktop` file per GUI executable using that executable's own Linux launcher settings.
- Do not designate one desktop file as primary.
- Install resources and documentation under stable package-derived paths, not a selected binary name.
- Install launcher icons under the corresponding executable/launcher names; shared defaults may be inherited, but output naming must not require a primary executable.
- DEB services continue to become systemd units. A service-only DEB with no `.desktop` files is valid.

### macOS `.app` and DMG

- Permit at most one GUI executable.
- `CFBundleExecutable` always identifies a launch target.
- With exactly one GUI executable, use it as the launch target. If `macos.entrypoint` is supplied, it must name that same executable.
- With zero GUI executables and exactly one selected executable, infer that executable as the launch target and mark the app as background-only with `LSBackgroundOnly = true`.
- With zero GUI executables and multiple selected executables, require `macos.entrypoint` to name one selected non-GUI executable; set `LSBackgroundOnly = true`.
- Reject an unknown entry point, one omitted from the selection, or an entry point that conflicts with the sole GUI executable.
- DMG follows the corresponding `.app` rules.
- Do not let the launch target alter which Linux/Windows launchers or services other formats would generate.

### AppImage

- Permit at most one GUI executable.
- `AppRun` always identifies a launch target.
- With exactly one GUI executable, symlink `AppRun` to it. If `appimage.entrypoint` is supplied, it must name that same executable.
- With zero GUI executables and exactly one selected executable, infer it as `AppRun`.
- With zero GUI executables and multiple selected executables, require `appimage.entrypoint` to name one selected non-GUI executable.
- Reject unknown, omitted-from-selection, or sole-GUI-conflicting entry points.
- With one GUI executable, generate its desktop/icon integration and root symlinks from that GUI executable.
- With zero GUI executables, still produce a runnable AppImage through `AppRun`, but do not synthesize a GUI desktop launcher. Skip root desktop/icon integration that only makes sense for a GUI application unless explicitly supplied metadata requires otherwise.

### iOS and IPA

- Require exactly one selected executable and require it to be GUI.
- Use it as the application executable and `CFBundleExecutable` value.
- Reject zero-GUI and multi-executable selections rather than silently choosing one.

### Android APK

- Preserve the current single NativeActivity application model.
- Require exactly one selected executable/library input and require it to be GUI.
- Reject zero-GUI and multi-executable selections rather than silently choosing one.

### Bare Windows executable

If the `exe` backend remains supported, require exactly one selected executable in total. It may be GUI or non-GUI. There are no shortcuts or additional shipped executables.

## 7. Backend refactoring requirements

Audit every use of singular binary settings and every `.first()` on executables or GUI executables. Replace each with one of:

- iteration over all selected executables;
- iteration over GUI executables;
- explicit service-host lookup;
- package-derived artifact/resource identity; or
- the validated entry-point resolver for a format that genuinely requires one.

In particular, update:

- macOS/iOS plist generation and binary copying;
- AppImage `AppRun`, desktop, icon, resource, and shared-library handling;
- Linux desktop generation, removing `is_main` branches;
- Linux icon and resource installation;
- DEB/RPM package layouts;
- MSI/WiX shortcut, registry, icon, component, and service generation;
- bare EXE, APK, IPA, and prebuilt-binary paths;
- build and universal-binary planning;
- warnings and error messages that mention `bin.<name>`, first `bins`, or `cargo bundle --bin` as a primary-target remedy.

Bundle-wide resources remain bundle-wide. Bundle icons may serve as shared defaults, and an executable icon overrides them for that launcher. For a single-application container, use the sole GUI executable's icon as appropriate, falling back to the bundle icon. No first-entry fallback is allowed.

Do not change signing cryptography or unrelated packaging behavior while performing this refactor.

## 8. Documentation and examples

Rewrite `Readme.md` as specification documentation for the new model, including:

- the schema and strict rejection of old keys;
- selection rules and empty executable tables;
- `gui = false` as the universal default;
- GUI/non-GUI/service independence;
- explicit service `binary` references;
- the format-capability table;
- entry-point inference and ambiguous headless examples;
- CLI and `--binary-path` rules;
- per-executable Linux launcher settings;
- the new DEB, AppImage, macOS, and Apple-signing tables;
- updated multi-executable, service, Go, mixed-language, example-target, and signing examples.

Update all example manifests and test fixtures. Examples must demonstrate the new peer-executable model rather than merely translating `bins` into another primary-target convention.

## 9. Required tests

Add or rewrite tests so the following behavior is covered, using unit tests for validation and platform-appropriate integration/fixture tests for generated artifacts:

1. Parse a bundle with several peer executables and verify every executable defaults to `gui = false`, including the first.
2. Verify declaration order and repeated-CLI order do not change selection, GUI status, metadata, launchers, services, or entry-point inference.
3. Verify empty executable tables include non-GUI binaries.
4. Verify implicit selection works for a sole binary and fails for an unconfigured multi-binary package.
5. Verify old `main`, `bins`, `bin`, `example`, `osx`, top-level platform keys, and misplaced executable keys are rejected.
6. Verify `kind = "example"` builds/packages an example and uses the correct output directory.
7. Build an MSI fixture with two GUI executables, one CLI, and one explicit service host; verify both launchers and the service binding, with no primary-target metadata.
8. Build a zero-GUI MSI fixture containing non-GUI executables and a service; verify that installation and service rows exist and application shortcuts do not.
9. Build a multi-GUI DEB fixture; verify one correctly populated `.desktop` file and icons per GUI executable, including independent Linux actions/localization/arguments.
10. Build a zero-GUI service DEB; verify the systemd unit and scripts exist and no desktop launcher is required.
11. Verify AppImage uses the sole GUI executable for `AppRun` and desktop integration.
12. Verify a one-binary headless AppImage infers `AppRun` without synthesizing a GUI launcher.
13. Verify a multi-binary headless AppImage requires `appimage.entrypoint`, then succeeds when it is valid.
14. Verify macOS writes the sole GUI executable to `CFBundleExecutable`.
15. Verify headless macOS entry-point inference/configuration and `LSBackgroundOnly`.
16. Verify `.app`/DMG and AppImage reject multiple GUI executables even when MSI/DEB accept the same selection.
17. Verify unknown, omitted, and sole-GUI-conflicting entry points fail clearly.
18. Verify iOS/IPA/APK and bare-EXE selection constraints.
19. Verify a missing service `binary`, unknown host, or host omitted from the selected set fails before packaging.
20. Verify `desktop_shortcut` on a non-GUI executable fails.
21. Verify singular `--binary-path` is rejected for multiple selected executables.
22. Retain relevant Rust, Go, mixed-language, cross-target, universal-binary, signing, and resource tests under the new model.

Run formatting and the full applicable test suite. Add targeted tests for any backend that cannot run on the host so its validation and generated metadata are still exercised cross-platform where feasible.

## 10. Acceptance criteria

The work is complete only when:

- No executable has primary/main status in the schema, build planner, settings overlays, services, or multi-executable package formats.
- Every executable is an equal peer and defaults to non-GUI.
- MSI and DEB support multiple GUI executables and zero-GUI packages, including service-only packages.
- Single-application containers resolve a launch target using the exact inference and validation rules above.
- Entry-point selection has no effect outside the backend that requires it.
- Services always explicitly name a selected host executable.
- Package metadata and paths are independent of any selected or first binary.
- All examples, fixtures, tests, comments, errors, and documentation use the clean-sheet schema.
- No backward-compatibility aliases, recursive per-executable `BundleSettings`, first-entry special cases, or stale singular-binary assumptions remain.
- Formatting and all applicable tests pass.
