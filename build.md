# Build and test DB Hero

Run commands from the repository root unless a step says otherwise. The built-in SQLite demo is enough to run the app, test the editor and work on the grid. Docker is optional.

[Prerequisites](#prerequisites) · [Local tests](#local-tests) · [Live database tests](#live-database-tests) · [Adding a driver](#adding-a-driver) · [Desktop packages](#desktop-packages) · [CI and releases](#ci-and-releases) · [Troubleshooting](#troubleshooting)

## Quick start

With [stable Rust](https://rustup.rs/) and the [native tools](#prerequisites) installed, use a checkout that includes `vendor/`, `assets/` and `design/icons/`. Skip the first two commands if you already have one.

```sh
git clone https://github.com/dvislobokov/dbhero.git
cd dbhero
cargo build --locked
cargo run --locked -- --version
cargo run --locked
```

The version command prints `DB Hero` followed by the version from [Cargo.toml](Cargo.toml) and exits before opening a window. In the app, open **Demo database**, run `SELECT * FROM main.customers;` and check that the grid shows rows. Open `main.customers` from **Objects** to try editing.

Keep [Cargo.lock](Cargo.lock) in the checkout. `--locked` makes Cargo stop if it would need to update the lockfile. The first build downloads dependencies and compiles GPUI and the bundled DuckDB C++ sources. Subsequent builds reuse Cargo's cache.

## Prerequisites

Use Git and a current stable Rust toolchain installed with rustup. Run `rustc -vV` to inspect the active host and `cargo --version` to check Cargo. The project uses Rust 2024. The [build workflow](.github/workflows/build.yml) uses stable Rust on native runners.

| Target | Rust host | CI runner |
| --- | --- | --- |
| Windows x64 | `x86_64-pc-windows-msvc` | `windows-2025` |
| Linux x64 | `x86_64-unknown-linux-gnu` | `ubuntu-24.04` |
| macOS on Apple silicon | `aarch64-apple-darwin` | `macos-15` |

### Windows build tools

Install Visual Studio Build Tools or Visual Studio with **Desktop development with C++**, the x64 MSVC tools and a Windows SDK. The linker comes from MSVC. [build.rs](build.rs) also compiles the icon and version resources with the SDK. See [Microsoft's Rust setup guide](https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup).

Restart the terminal and IDE after installation. Run these checks in **Developer PowerShell for Visual Studio**.

```powershell
rustc -vV
Get-Command cl.exe, link.exe, rc.exe | Select-Object Name, Source
```

Look for `link.exe` under `VC\Tools\MSVC`. Git for Windows also ships a program named `link.exe`. A path under `Git\usr\bin` points to the wrong one. If rustup selected a GNU host, install the MSVC toolchain and use it explicitly in this checkout.

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
rustup run stable-x86_64-pc-windows-msvc cargo build --locked
```

If Cargo reports `x86_64-w64-mingw32-clang` missing, check which Rust installation PowerShell finds first. With rustup installed at its default location, the following commands select its tools for this terminal session and run the check with MSVC.

```powershell
Get-Command cargo.exe, rustc.exe -All | Select-Object Name, Source
$env:Path = "$HOME\.cargo\bin;$env:Path"
rustup run stable-x86_64-pc-windows-msvc cargo check --locked
```

For local SQL Server connections over Shared Memory, install Microsoft ODBC Driver 17 or 18 for SQL Server (x64). This is only needed for that connection mode.

### Ubuntu 24.04 x64

Install the native dependencies used in CI.

```sh
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential clang cmake pkg-config libssl-dev libfontconfig1-dev \
  libwayland-dev libx11-xcb-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb-xfixes0-dev libxcb-render0-dev libvulkan-dev libzstd-dev
```

Running the desktop app requires a graphical session and a working Vulkan driver. For a headless check use the [Linux smoke test](#linux-x64). Saving credentials requires an unlocked Secret Service provider on the user D-Bus session.

### macOS on Apple silicon

Install Xcode, open it once to finish setup and check that the active developer directory provides the Metal compiler. Run in a native arm64 terminal.

```sh
uname -m
rustc -vV
xcrun --sdk macosx --find metal
xcrun --sdk macosx --find metallib
```

If the Metal tools are missing, install **Metal Toolchain** in Xcode's component settings. Xcode versions with a separate Metal component also support `xcodebuild -downloadComponent metalToolchain`. See [Apple's component installation instructions](https://developer.apple.com/documentation/Xcode/downloading-and-installing-additional-xcode-components).

## Local tests

| Task | Command |
| --- | --- |
| Type-check the application | `cargo check --locked` |
| Check formatting without rewriting files | `cargo fmt --package db-hero -- --check` |
| Lint the default targets | `cargo clippy --locked --all-targets` |
| Run the eight library suites, including SQLite | `cargo test --locked -p dbhero-core -p dbhero-sql -p dbhero-engine -p dbhero-export -p dbhero-ui -p dbhero-palette -p dbhero-editor -p dbhero-grid` |
| Run the application tests | `cargo test --locked --bin db-hero` |
| Include GPUI tests for shortcuts, search and pinned results | `cargo test --locked --bin db-hero --features ui-tests` |
| List app tests that require explicit setup | `cargo test --locked --bin db-hero --features ui-tests -- --ignored --list` |
| List driver tests that require explicit setup | `cargo test --locked -p dbhero-engine --lib -- --ignored --list` |

If your toolchain lacks the formatting or linting components, run `rustup component add rustfmt clippy`. Use `--package` for each crate you want to format to keep vendored dependencies untouched. The UI command reruns the application tests with the `ui-tests` feature enabled. The local suites do not need a database server.

To run just one test and see its measurements, pass a name filter before `--`. This example creates 10,000 SQLite tables in memory and checks the first and last pages of a catalog search.

```sh
cargo test --locked -p dbhero-engine --lib search_pages_in_a_ten_thousand_table_catalog -- --nocapture
```

Check the test count when using a filter. A misspelled name can select zero tests and still exit successfully.

To reproduce the release-mode test step, keep debug symbols for the application's panic-log test. CI adds `--features ui-tests` on Windows.

```sh
cargo test --locked --release --config profile.release.package.db-hero.debug=1 --bin db-hero
```

### Optional credential-store check

```sh
cargo test --locked --bin db-hero native_credentials -- --ignored
```

This test creates, reads and deletes a temporary entry in Windows Credential Manager, macOS Keychain or Linux Secret Service. Run it in an unlocked user session. Other ignored tests can connect to saved profiles or modify a test database. Select the specific test you intend to run.

## Live database tests

Use the isolated scripts for repeatable driver tests. They start disposable containers on loopback ports, prepare fixtures, run the matching Rust tests and remove their own test resources on exit. Run them on Linux with Bash, Docker, OpenSSL and the build dependencies above. The ClickHouse script also uses curl. These scripts do not need a running Compose lab.

The [test helper](dev/live-tests.sh) checks each filter against the ignored tests registered in its target before running the group. Driver tests live in `dbhero-engine`. The SQL fixture also runs application tests in `db-hero` with `ui-tests` enabled, including plan confirmation and editor shortcuts. A filter that matches zero tests fails the check.

The Linux fixtures share an engine test binary with the `redis,mongo,cassandra,clickhouse` features. The Windows SQL Server 2019 check enables only `odbc`. Both use `--no-default-features` so these network tests skip compiling embedded DuckDB. The packaged application still includes all drivers.

| Command from the repository root | Coverage |
| --- | --- |
| `bash dev/test-redis.sh` | ACLs, TLS, per-tab sessions, transactions, scan, cancellation and export |
| `bash dev/test-mongodb.sh` | Single-node replica set, TLS, transactions, cursors and document export |
| `bash dev/test-cassandra.sh` | Authentication, TLS, CQL sessions, batches, native paging and export |
| `bash dev/test-clickhouse.sh` | HTTP and HTTPS, catalog, session isolation, cancellation and export |

[The SQL driver suite](dev/test-drivers.sh) starts PostgreSQL, MySQL, MariaDB and SQL Server 2022 Developer. It creates objects, changes permissions and tests rollback in disposable databases. Run this command only after accepting the SQL Server 2022 Developer license for that test environment.

```sh
ACCEPT_EULA=Y bash dev/test-drivers.sh
```

The [SQL Server 2019 Express check](dev/test-sqlserver2019.ps1) installs an instance on a disposable GitHub-hosted Windows runner. It checks Windows Authentication over Shared Memory with TCP/IP and Named Pipes disabled. Use the [manual workflow](#ci-and-releases) for this check.

### Persistent local lab

Use [dev/compose.yaml](dev/compose.yaml) to keep sample data between manual sessions. Create a private `dev/.env` with distinct, nonempty test passwords for `DBHERO_PASSWORD`, `PG_ADMIN`, `MYSQL_ROOT`, `MARIA_ROOT`, `MONGO_ADMIN` and `MSSQL_PASSWORD`. Leave `LAB_BIND=127.0.0.1`. Compose expands variables across the file even when starting one service.

```sh
cd dev
docker compose config --quiet
docker compose up -d postgres
docker compose ps postgres
```

Once PostgreSQL is ready, connect to `127.0.0.1:25432`, database `shop`, user `dbhero`, with the password from `DBHERO_PASSWORD`. Choose **SSL / TLS → disable** for this local fixture. To stop only the database you started and keep its volume, run `docker compose stop postgres` from `dev/`. Return to the repository root with `cd ..`.

The seed scripts run on the first initialization of an empty volume. Editing `.env` does not reset credentials in an existing database. See the [lab notes](dev/README.md) for other services and [SQL Server setup](dev/bootstrap.md) for its optional profile.

## Adding a driver

Network drivers live in `crates/dbhero-engine/src/drivers/`. Adding one means adding its module, a Cargo feature and a registry entry; the connection form, profile storage and console wiring pick it up from there. [ARCHITECTURE.md](ARCHITECTURE.md#dbhero-engine) describes the crate layout.

1. **Feature** — in `crates/dbhero-engine/Cargo.toml` add `<name> = ["dep:<crate>"]`, make the dependency optional and add `<name>` to `all` (`default = ["all"]`).
2. **Driver module** — `crates/dbhero-engine/src/drivers/<name>.rs`, declared as `#[cfg(feature = "<name>")] mod <name>;`, implementing `Connection` from [`crates/dbhero-engine/src/drivers.rs`](crates/dbhero-engine/src/drivers.rs): `check`, `catalog`, `describe`, `objects`, `search`, `symbols`, `columns`, `diagram`, `scan`, `start_session`, `closed` and `run`; override `routine_definition` when the server describes routines. Keep pools and caches in the driver with `profile.state::<T>()` instead of adding fields to `Profile`.
3. **Registry entry** — one `DriverInfo` in `DRIVERS` in [`crates/dbhero-engine/src/drivers.rs`](crates/dbhero-engine/src/drivers.rs), wrapped in `#[cfg(feature = "<name>")]`: stable `id` (also the icon index in [`crates/dbhero-ui/src/lib.rs`](crates/dbhero-ui/src/lib.rs)), `name`, `dialect`, default port, database and user, database field label, `has_auth_source`, credential hint, list position (`order`) and the `connect` constructor. `src/connect.rs` and `src/profiles.rs` need no per-driver branches. Gate the driver's match arms with the same feature.
4. **Dialect** — a `Dialect` variant in [`crates/dbhero-core/src/lib.rs`](crates/dbhero-core/src/lib.rs) with the capability methods that differ from SQL (`default_script`, `has_placeholders`, `checks_syntax`, `can_format`, `flat_schema`, `supports_table_design`) and the existing `highlight_language`, `console_label`, `script_extension`, `label`, `ident`. The compiler lists exhaustive `match` expressions that build dialect-specific SQL.
5. **Profile settings** — drivers that fit `server::Options` reuse the existing `Settings` variants. Add a variant only for extra fields (as `Settings::Mongodb` does) and extend `Settings::driver_id`, `network` and `from_network` in [`src/profiles.rs`](src/profiles.rs) together with the `profile_json_shape_is_stable` test. Saved profiles must keep reading unchanged.
6. **Strings and assets** — English and Russian messages in [`crates/dbhero-core/src/i18n.rs`](crates/dbhero-core/src/i18n.rs), icon in `LOGOS` in [`crates/dbhero-ui/src/lib.rs`](crates/dbhero-ui/src/lib.rs).
7. **Tests and docs** — unit tests in the driver module, a live script `dev/test-<name>.sh`, steps in [`.github/workflows/build.yml`](.github/workflows/build.yml) under the `test_drivers` input, a row in [Live database tests](#live-database-tests), a service in `dev/compose.yaml` when the lab can host it, and rows in the driver tables of PLAN.md, README.md and the release notes. Check that `cargo check --locked -p dbhero-engine --no-default-features --all-targets` and the same check with only the new feature still pass.

Embedded drivers such as SQLite and DuckDB have no network profile. They use a file `Source` (`Source::DuckDb(path)`) and a `Settings` variant with a `file` field, and are wired by hand in `crates/dbhero-engine/src/` instead of the `DRIVERS` registry. DuckDB links the engine through the `bundled` feature of the `duckdb` crate, so the build needs a C++ compiler and no DLL ships with the app. The same steps are available as an agent skill in [`.agents/skills/add-database-driver/SKILL.md`](.agents/skills/add-database-driver/SKILL.md).

## Desktop packages

For a standalone executable on any supported host, run `cargo build --locked --release --bin db-hero`. The default output is `target/release/db-hero` on Linux and macOS or `target\release\db-hero.exe` on Windows. The commands below assume the default target directory. [The packaging script](dev/package-desktop.sh) explicitly builds into `target/`.

### Windows x64

Close a running copy of the executable before rebuilding it at the same path. In PowerShell, check the program and the file properties before packaging.

```powershell
cargo build --locked --release --bin db-hero
if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
.\target\release\db-hero.exe --version
(Get-Item .\target\release\db-hero.exe).VersionInfo | Select-Object ProductVersion, FileVersion
Compress-Archive -LiteralPath .\target\release\db-hero.exe -DestinationPath .\target\dbhero-windows-x86_64.zip -Force
```

### Linux x64

```sh
sh dev/package-desktop.sh
target/desktop/usr/bin/db-hero --version
tar -czf target/dbhero-linux-x86_64.tar.gz -C target/desktop usr
tar -tzf target/dbhero-linux-x86_64.tar.gz
```

The archive contains the binary, desktop entry and icon. To check the packaged UI on a virtual display, run the following on Ubuntu after packaging.

```sh
sudo apt-get install -y --no-install-recommends \
  xvfb xauth xdotool mesa-vulkan-drivers fonts-dejavu-core imagemagick
bash dev/smoke-linux.sh
```

The script uses a temporary home directory, runs a demo query, checks the catalog search, opens the ER diagram through the command palette and saves `target/linux-diagram.png`.

### macOS arm64

```sh
sh dev/package-desktop.sh
"target/desktop/DB Hero.app/Contents/MacOS/db-hero" --version
lipo -archs "target/desktop/DB Hero.app/Contents/MacOS/db-hero"
hdiutil verify target/dbhero-macos-arm64.dmg
```

Expect `arm64`. Local packaging creates an unsigned DMG with the application and an Applications shortcut. Run `bash dev/verify-macos.sh` to mount the image and check its contents.

### Developer ID signing and notarization

To produce a signed DMG without publishing, select **Actions → Build → Run workflow**, choose `main` and enable `sign_macos`. The equivalent CLI command is `gh workflow run build.yml --ref main -f sign_macos=true`. Download **dbhero-macos-arm64-signed** from the completed run. The intermediate `macos-signing-input` archive contains the unsigned app for the signing job.

The GitHub environment `macos-signing` allows the branch `main` and version tags matching `v*.*.*`. Configure these environment secrets for the same Apple Developer team.

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATE_BASE64` | Base64 of a password-protected PKCS#12 archive with the Developer ID Application certificate and its private key |
| `MACOS_CERTIFICATE_PASSWORD` | Password for the archive |
| `APPLE_API_KEY_BASE64` | Base64 of the App Store Connect team API key file (`.p8`) |
| `APPLE_API_KEY_ID` | Key ID from App Store Connect |
| `APPLE_API_ISSUER_ID` | Issuer ID from the Team Keys page |

The build runner packages the application without credentials. A separate macOS runner [signs the app and DMG](dev/sign-macos.sh) using a temporary keychain, then [submits the DMG to Apple](dev/notarize-macos.sh) and staples the ticket after acceptance. [Verification](dev/verify-macos.sh) checks Gatekeeper, both signatures, the ticket and the mounted executable before upload. A signing or notarization failure blocks publication. To retry a transient failure, rerun the failed job while the build artifacts are still available.

## CI and releases

The [Build workflow](.github/workflows/build.yml) uses three native runners. All three compare the executable version with [Cargo.toml](Cargo.toml).

| Trigger | Result |
| --- | --- |
| Pull request, push to `main` or manual run with both options off | Release-mode tests and desktop build artifacts. Windows includes `ui-tests`. The macOS image is unsigned. |
| Manual run on `main` with `sign_macos` on | Signs and notarizes the macOS image. Can be combined with `test_drivers`. |
| **Actions → Build → Run workflow** with `test_drivers` on | Adds the live database suites, Windows authentication test, Linux UI smoke test and package verification. Enabling this input accepts the SQL Server 2022 Developer and 2019 Express licenses for the test runners. A manual run does not publish a release. |
| Push a version tag matching `vMAJOR.MINOR.PATCH` | Runs the full checks, verifies the version, signs and notarizes macOS, then calculates SHA-256 sums and publishes all packages together. |

Before tagging, update the package version and lockfile, check the README download links and add English notes in `docs/releases/MAJOR.MINOR.PATCH.md`. The workflow falls back to generated notes when that file is absent. Use a manual run for a rehearsal.

The [release page](https://github.com/dvislobokov/dbhero/releases) has `dbhero-windows-x86_64.zip`, `dbhero-linux-x86_64.tar.gz`, `dbhero-macos-arm64.dmg` and `SHA256SUMS.txt`. To verify all three downloads on Linux, put the four files in one directory and run `sha256sum -c SHA256SUMS.txt`. For a single Windows download, compare `Get-FileHash .\dbhero-windows-x86_64.zip -Algorithm SHA256` with its entry in the manifest.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| `link.exe` missing, wrong linker or resource compilation error | Check the [MSVC and Windows SDK paths](#windows-build-tools) in Developer PowerShell, then restart the IDE. |
| Linux window is black or fails to open | Verify a Vulkan driver is installed and available to the current graphical session. Compare with the [Xvfb smoke test](#linux-x64). |
| Saving credentials fails | Unlock the OS credential store or use a session-only connection. The Linux smoke test uses an isolated home. |
| A profile or old query reappears after rebuilding | DB Hero stores settings, profiles and workspace drafts under `~/.config/dbhero/`, independently of Cargo's `target/`. SQL drafts are plain text. |

To include debug events from the app and engine on stderr, run `RUST_LOG=db_hero=debug,dbhero_engine=debug cargo run --locked` on Linux or macOS. In PowerShell, set `$env:RUST_LOG = 'db_hero=debug,dbhero_engine=debug'` before running `cargo run --locked`. The default console filter is `db_hero=info,dbhero_engine=info`.

Debug builds append application logs to `crates/dbhero-engine/logs/db-hero.log` under the checkout used to compile the app. Release builds use stderr only. See [crates/dbhero-engine/src/logging.rs](crates/dbhero-engine/src/logging.rs). Review logs for sensitive data before sharing them.
