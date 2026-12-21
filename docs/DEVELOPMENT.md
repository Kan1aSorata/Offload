# Offload Development Guide

English · [简体中文](DEVELOPMENT.zh-CN.md) · [日本語](DEVELOPMENT.ja.md)

A lightweight macOS menu bar utility: when a memory card containing `DCIM` is inserted, Offload incrementally backs up photos and videos to your chosen SSD, organizes them by `YYYY/MM/DD`, verifies every file with `xxh3-128`, and automatically ejects the card once everything passes.

- **Lightweight**: ~50 MB resident memory (measured ~48 MB in debug build), no Dock icon
- **Zero-touch**: No clicks needed after inserting a card
- **Fast**: Pipelined reader/writer with 8 MB chunks — total time is roughly `max(read, write)`
- **Safe**: Read-only on the source card; `F_NOCACHE` read-back verification from the destination drive; `.offload-part` + atomic rename; never ejects before verification succeeds
- **Trilingual**: Built-in English, Simplified Chinese, and Japanese support across the UI, tray menu, notifications, and macOS bundle strings

## Project Structure

```text
Offload/
├── crates/core/              # Pure Rust core library, no Tauri dependency
│   ├── platform/mod.rs       # VolumeWatcher / Ejector traits, volume info, F_NOCACHE
│   ├── platform/macos.rs     # DiskArbitration watcher, diskutil eject, IOPMAssertion, F_NOCACHE
│   ├── platform/windows.rs   # WM_DEVICECHANGE watcher, CfgMgr32/IOCTL eject, FILE_FLAG_NO_BUFFERING, SleepGuard
│   ├── i18n.rs               # Language/Locale resolution (CFLocale / GetUserDefaultLocaleName + env)
│   ├── detector.rs           # Card detection: DCIM, not /, not target drive; debounce; UUID / fallback ID
│   ├── planner.rs            # Scanning, EXIF dates, sidecar grouping, skip/rename, space check
│   ├── layout.rs             # Folder template parsing, validation, and rendering
│   ├── copier.rs             # Pipelined copy + xxh3-128 hashing, read-back verification, atomic rename
│   ├── manifest.rs           # SQLite incremental index and job history
│   ├── job.rs                # Job queue, state machine, localized system notifications
│   ├── progress.rs           # Status snapshot, 3-second rolling speed, pause/cancel
│   └── service.rs            # Wires watcher → detector → runner
├── crates/cli/               # Debug CLI: offload-cli watch | plan | copy | backup | volumes
├── src-tauri/                # Tray, windows, notifications, commands, 10 Hz event bridge, .lproj strings
├── ui/                       # Menu bar popover, settings, onboarding (Svelte 5 + i18n.ts)
└── scripts/gen_icons.py      # Generates app icons and menu bar template icons
```

State machine: `Detected → Scanning → Copying → Verifying → Ejecting → Done`. Any error enters `Failed(reason)`. When the destination drive is disconnected, jobs enter `WaitingForTarget` and automatically resume once the drive mounts.

## Development

Requires Rust (stable), Node.js with pnpm, and Xcode Command Line Tools.

```bash
pnpm install
```

```bash
pnpm tauri dev
```

To preview the UI in a regular browser (mocked Tauri IPC, no Rust required):

```bash
pnpm dev
```

Open `http://localhost:1420/?state=copying#/popover`. Supported `state` values: `idle`, `scanning`, `copying`, `checking`, `syncing`, `paused`, `done`, `nonew`, `nospace`, `verify`, `removed`, `waiting`, `notarget`. Replace `#/popover` with `#/settings` or `#/onboarding` to inspect other windows. Add `&density=compact|standard|detailed` to preview popover detail levels, and `&lang=en|zh|ja` to preview any language.

Tests and type checking:

```bash
cargo test --workspace
```

```bash
pnpm check
```

## Release

Offload is not distributed on the Mac App Store because automatic card access and `diskutil` ejection are incompatible with App Sandbox. Instead, it is signed with Developer ID, notarized by Apple, and published to GitHub Releases. Manual releases require a `Developer ID Application` certificate in Keychain and the `asc` CLI (`brew install asc`).

1. Build the signed Universal `.app` (Hardened Runtime is enabled by Tauri by default):

```bash
APPLE_SIGNING_IDENTITY="Developer ID Application: FENGYU HE (6HBNF3C945)" pnpm tauri build --target universal-apple-darwin --bundles app
```

2. Zip, submit for notarization, and staple to `.app`:

```bash
ditto -c -k --keepParent target/universal-apple-darwin/release/bundle/macos/Offload.app Offload-app.zip
```

```bash
asc notarization submit --file Offload-app.zip --wait --timeout 2h
```

```bash
asc notarization staple --file target/universal-apple-darwin/release/bundle/macos/Offload.app --confirm
```

3. Package the stapled `.app` with an `/Applications` symlink into a DMG (`hdiutil create -format UDZO`), sign with `codesign --timestamp`, then notarize and staple the DMG as well so Gatekeeper passes offline after dragging into Applications.

A team's first notarization can take over an hour. If it times out, check status with `asc notarization status --id <ID>` instead of resubmitting.

### Automated Releases (GitHub Actions)

Pushing a `v*` tag triggers `.github/workflows/release.yml`, which builds both platforms in parallel and publishes them together to GitHub Releases:

- **macOS**: Universal binary (`Offload.dmg`), Developer ID signed & notarized
- **Windows**: x64 NSIS installer (`Offload-Setup.exe`), signed via **SignPath Foundation** (`signpath/github-action-submit-signing-request@v3`)
- **In-app Auto-Updater**: Signed `Offload.app.tar.gz`, `Offload-Setup.exe`, and `latest.json` manifest for `tauri-plugin-updater`

Every push and PR runs type checks and tests on both `macos-latest` and `windows-latest` via `.github/workflows/ci.yml`.

**One-time setup (macOS)**: Add these 5 repository secrets in GitHub **Settings › Secrets and variables › Actions**:

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE` | Base64-encoded `.p12` exported from the `Developer ID Application` certificate |
| `APPLE_CERTIFICATE_PASSWORD` | Password set when exporting the `.p12` |
| `APPLE_API_KEY_ID` | App Store Connect API Key ID |
| `APPLE_API_ISSUER` | App Store Connect API Issuer ID |
| `APPLE_API_KEY` | Full text contents of the downloaded `AuthKey_<KeyID>.p8` file |

1. **Certificate**: Open Keychain Access › My Certificates, right-click `Developer ID Application: …` → Export as `.p12` with a password; run `base64 -i cert.p12 | pbcopy` and paste into `APPLE_CERTIFICATE`.
2. **Notarization key**: In App Store Connect › Users and Access › Integrations › App Store Connect API, generate a key (Developer role is sufficient), note the Key ID and Issuer ID, and download `.p8` (one-time download); run `pbcopy < AuthKey_XXXX.p8` and paste into `APPLE_API_KEY`.

**One-time setup (Windows — SignPath Foundation)**: Add these entries in GitHub **Settings › Secrets and variables › Actions**:

| Name | Kind | Value |
| --- | --- | --- |
| `SIGNPATH_API_TOKEN` | Secret | API token of a SignPath CI user with `Submitter` permission |
| `SIGNPATH_ORGANIZATION_ID` | Variable (or Secret) | SignPath Organization ID |
| `SIGNPATH_PROJECT_SLUG` | Variable (optional) | SignPath Project slug (defaults to `offload`) |
| `SIGNPATH_SIGNING_POLICY_SLUG` | Variable (optional) | Signing Policy slug (defaults to `release-signing`) |
| `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG` | Variable (optional) | Artifact Configuration slug (defaults to project default) |

1. Apply for a free open-source subscription at [signpath.org/apply](https://signpath.org/apply) (requires an OSI-approved `LICENSE`, a public release of the installer, MFA enabled, and the **Code signing policy** section in `README.md`).
2. After approval, install the [SignPath GitHub App](https://github.com/apps/signpath) on the repository and link `GitHub.com` as the Trusted Build System in SignPath.
3. Configure the SignPath Artifact Configuration for the uploaded ZIP artifact containing `Offload-Setup.exe` (with `<pe-file path="Offload-Setup.exe">` and `ProductName = Offload` metadata restriction).
4. During `release.yml`, when `SIGNPATH_API_TOKEN` and `SIGNPATH_ORGANIZATION_ID` are set, the workflow submits `Offload-Setup.exe` to SignPath, waits up to 30 minutes for manual approval in the SignPath UI, downloads the signed installer, and verifies it with `signtool verify /pa /v`. If neither is set, the workflow emits a warning and publishes an unsigned installer; if only one is set, the build fails fast.

**One-time setup (In-app Auto-Updater)**: Add these repository secrets in GitHub **Settings › Secrets and variables › Actions** (the matching public key is already committed in `src-tauri/tauri.conf.json`):

| Secret | Value |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | Contents of the Tauri updater minisign private key (generated with `pnpm tauri signer generate`) |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Password for the private key (optional if generated without a password) |

When `TAURI_SIGNING_PRIVATE_KEY` is configured, `release.yml` signs `Offload.app.tar.gz` (after Apple notarization) and `Offload-Setup.exe` (after SignPath signing) with `--app-version`, then generates and uploads `latest.json` so existing installs notify users and update in-app.

**Cutting a release**:

1. Bump the version in `Cargo.toml` (`[workspace.package]`), `package.json`, and `src-tauri/tauri.conf.json`, run `cargo update -w` to sync `Cargo.lock`, and merge to `main`.
2. Tag `main` and push (the tag must match the version):

```bash
git checkout main && git pull
git tag v0.3.0 && git push origin v0.3.0
```

3. Monitor progress in the repository's Actions tab. Once finished, the Release is published with auto-generated release notes (editable afterwards).

If the tag does not match the version, tests fail, or notarization fails, nothing is published; notarization failure details are printed in the workflow log.

## CLI Debug Tool

```bash
cargo run -p offload-cli -- watch
```

Logs UUID, mount path, BSD name, and DCIM status for every disk event — useful for testing docks, sleep/wake, and multi-card insertion.

```bash
cargo run -p offload-cli -- plan /Volumes/EOS_DIGITAL "/Volumes/Photos SSD/Cards" -v
```

Prints the backup plan without copying: date source (EXIF / mtime), destination path, skips, and renames. Pass `--proxies` to include proxy files.

```bash
cargo run --release -p offload-cli -- copy <src> <dst>
```

Copies and read-back verifies a single file with throughput output; Ctrl-C cleanly removes the `.offload-part` temporary file.

```bash
cargo run -p offload-cli -- backup /Volumes/EOS_DIGITAL "/Volumes/Photos SSD/Cards" --eject
```

Runs the full backup flow on a card (uses the app's manifest by default; pass `--manifest` for a test DB).

## Archiving & Incremental Rules

- Default destination path: `<root>/YYYY/MM/DD/<original filename>`. Settings also offers `Camera/YYYY/MM/DD`, `Card/YYYY/MM/DD`, `YYYY/MM/DD/Camera`, `YYYY/MM/DD/Card`, and custom templates (`crates/core/src/layout.rs`).
  - Templates separate levels with `/` and support `{year}`, `{month}`, `{day}`, `{date}` (`2026-10-20`), `{camera}` (EXIF model), and `{card}` (volume name), freely mixed with literal text (e.g., `{year}/{date} {camera}`).
  - Files without an EXIF camera model (such as videos) inherit the most frequent model on the same card, falling back to a localized "Unknown Camera" folder if none exists.
  - Changing the folder layout does not re-copy previously backed-up files (they are skipped via the manifest); only new files use the new structure.
  - CLI: `--layout date|camera|card|date-camera|date-card`, or `--template "{year}/{month}/{day}/{camera}"`.
- Photos use EXIF `DateTimeOriginal` (including CR3/HEIF); videos and files without EXIF use `mtime`.
- Sidecar files (`XMP`, `THM`, `XML`, `LRF`) follow their primary file, including Sony `C0001.MP4` ↔ `C0001M01.XML`.
- Manifest hit with destination still present → skip; destination exists with matching size and matching first/last 64 KB → skip and backfill manifest; otherwise append `_1`, `_2`, … to the whole group (prevents collisions between identical filenames and uncompressed RAW sizes from two bodies).
- Scans everything under `DCIM` plus known media in other folders (such as `PRIVATE/M4ROOT/CLIP`); ignores `._*`, `.Spotlight-V100`, `.Trashes`, `.fseventsd`.
- Skips camera index/thumbnail files: Canon `DCIM/CANONMSC`, Sony `THMBNL`, `MEDIAPRO.XML`, `CUEUP.XML`.
- Proxy files (DJI `.LRF`, GoPro / Insta360 `.LRV`, Sony `PRIVATE/M4ROOT/SUB`) are skipped by default and can be enabled in Settings.
- Multiple cards are queued sequentially; if the destination is disconnected, all cards wait and resume in insertion order upon reconnection; clicking Retry re-queues all failed cards.

## Data Locations

| Data | macOS | Windows |
| --- | --- | --- |
| Settings | `~/Library/Application Support/app.offload.desktop/settings.json` | `%APPDATA%\app.offload.desktop\settings.json` |
| Incremental index | `~/Library/Application Support/Offload/manifest.db` | `%LOCALAPPDATA%\Offload\manifest.db` |

## Permissions & Known Notes

- **macOS**: On first card access, macOS prompts for **Removable Volumes** permission (`NSRemovableVolumesUsageDescription`, localized in `src-tauri/lproj/*.lproj/InfoPlist.strings`). During development, this permission attaches to your terminal app — that is expected. Set **Connecting this camera opens** to **No application** in **Image Capture** so the Photos app does not grab your card.
- **Windows**: No removable-volume permission prompt is needed. In **Settings › Bluetooth & devices › AutoPlay**, set Removable drive and Memory card to **Take no action** to avoid Explorer pop-ups. Target drives are tracked by Volume GUID (`\\?\Volume{...}\`) + relative path so drive-letter changes (`E:\` → `F:\`) recover automatically.
- **Ejection**: macOS uses `diskutil eject`; Windows uses `CM_Request_Device_EjectW` (with multi-slot card reader protection) and falls back to `FSCTL_LOCK_VOLUME` / `FSCTL_DISMOUNT_VOLUME` / `IOCTL_STORAGE_EJECT_MEDIA`. Both retry with 1 / 2 / 4-second backoff.
