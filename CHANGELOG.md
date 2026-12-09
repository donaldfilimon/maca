# Changelog

All notable changes to maca are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Automatic self-update. `maca self-update --auto on` (also `off` and
  `status`) writes `auto_update` in `config.toml`. When it is on, a command
  other than `self-update`, `shellenv`, or `completions` checks for a newer
  release at most once per `auto_update_hours` (default 24; override with
  `MACA_AUTO_UPDATE` and `MACA_AUTO_UPDATE_HOURS`) and installs it through the
  existing self-update path. The attempt is recorded in
  `<data>/auto-update.stamp` before the request. A failure is a warning; the
  command still runs. `scripts/install.sh` turns the check on unless
  `MACA_AUTO_UPDATE` is `0` or `off`. It stays off until enabled.
- Third-party Homebrew taps: `maca tap add owner/repo [--url <base>]`,
  `tap list`, `tap remove`, and installs as `owner/repo/formula` (recorded as
  `owner--repo--formula`, backend `tap`). Formulae are read with a restricted
  line-based parser (the declarative DSL subset and `bottle do`), never run as
  Ruby. A formula that uses interpolated urls, conditional `depends_on`,
  dependencies on other taps or a `ghcr.io` bottle root is refused; a source
  build is refused for `resource`, `patch`, `stable`, `on_*` blocks or a
  missing `sha256`. `upgrade` and search cover taps.
- `.dmg` and `.pkg` casks on macOS. A disk image is attached read-only with
  `hdiutil`, copied with `ditto` and detached; a package is expanded with
  `pkgutil --expand-full` and only its payload is kept under
  `<keg>/payload/<component>/`. The installer never runs. Other platforms
  still refuse them before download.
- `maca install --link-apps` links a cask's `.app` bundles into the apps
  directory (`MACA_APPS_DIR`, then `apps_dir` in `config.toml`, then
  `~/Applications`; never `/Applications`). An existing link follows an
  upgrade to the new version, and `remove` and snapshot restore clean links up.
- Source-build sandbox: global `--sandbox off|confined|strict` (also
  `MACA_SANDBOX` and `sandbox` in `config.toml`), default `confined`. On macOS
  it runs build commands under `sandbox-exec`: writes only to the source tree,
  the keg, a private temp dir and tool caches; `strict` also denies the network,
  uses a private `HOME`, and refuses Cargo and Python builds. Elsewhere
  `confined` only gives a private `TMPDIR` and `strict` is refused.
- `maca custom add --needs-network` marks a build that fetches something, so
  `--sandbox strict` refuses it.
- Release workflow for five targets (Linux x86_64 and arm64, macOS arm64 and
  Intel, Windows `.zip` via `scripts/package-release.ps1`) with an aggregate
  `SHA256SUMS`, a `windows-live` CI job, and a nightly `smoke.yml`. **Written
  but never run**: GitHub Actions has been billing-locked, so the release
  matrix has never run.
- `maca services` stays a non-goal. Windows installer execution and Windows
  self-update are implemented and have never run on Windows.

### Changed
- Minimum supported Rust is 1.100.1, the stable release current on 2026-11-25.
  `std::fs::File::lock` has been available since 1.89.
- `maca tui` draws a full-screen console: masthead, numbered tabs, a list, an
  inspector, and a keycap footer. The key map, confirmation overlays, and the
  upgrade lock order are unchanged.
- The install ledger is per prefix: a record is identified by (package name,
  prefix). Two prefixes can hold different versions of one package, including
  prefixes that share a cellar (`MACA_CELLAR`); a shared keg is deleted only
  when its last record is removed. `list`, `outdated`, `why`, `info`, `pin`,
  `upgrade`, `sync`, `lock`, snapshots and the TUI are scoped to the current
  prefix. Records written by earlier versions have no prefix and are scoped by
  the cellar that holds their keg.
- The refusal to install a package into a second prefix is gone.
- `--backend auto` treats a three-part `owner/repo/formula` as a tap formula
  and includes registered taps in search.
- The documentation describes per-directory versions, taps, hermetic builds,
  and `.dmg`/`.pkg` casks as implemented, and lists their limits.

### Fixed
- `Cargo.lock` no longer carries advisories or yanked releases found since
  alpha.2: `url` 2.5.9, `serde_json` 1.0.157, `serde`/`serde_core`/`serde_derive`
  1.0.230, `pin-project-lite` 0.2.19. `cargo deny check` is clean again.
- The three install fan-outs no longer panic when their queue is closed; they
  return an error. `maca doctor` reports the source-build sandbox.
- Text files in Homebrew bottles that name `@@HOMEBREW_PREFIX@@`,
  `@@HOMEBREW_CELLAR@@`, `@@HOMEBREW_REPOSITORY@@` or `@@HOMEBREW_LIBRARY@@`
  (`.pc`, scripts, `.cmake`, `.la`) are rewritten. Only plain-text files up to
  8 MiB are touched, atomically with their mode kept, and symlinks are skipped;
  a prefix with whitespace is refused when a file needs it.

## [0.1.0-alpha.2] - 2026-11-10

### Added
- `maca self-update --prerelease` considers prereleases and picks the highest
  published version. A build that is itself a prerelease does this without
  the flag, so an alpha can move to the next alpha.
- `scripts/install.sh` installs a released binary for the host: it downloads
  the archive, refuses a checksum mismatch or a missing `.sha256`, and writes
  only the `maca` binary.
- `scripts/package-release.sh <triple>` cross-builds the other macOS
  architecture (it still refuses another OS), and
  `scripts/linux-vm-check.sh` runs the gate on a clean export inside a Linux
  VM on a Mac and brings back the Linux archive.

### Fixed
- Homebrew bottles installed on Linux could not start: the loader and library
  paths inside their binaries still held Homebrew's placeholders. They are now
  rewritten with `patchelf`, and an install is refused (and rolled back) when
  `patchelf` is missing. `maca doctor` reports whether it is present.

- A failed archive unpack no longer leaves an empty `cellar/<name>` directory.

### Changed
- After a successful self-update only the newest `maca.bak.<timestamp>`
  backup is kept; earlier ones are removed.
- Self-update honours `MACA_GITHUB_API` for the release lookup, like the
  GitHub and Aqua backends.

## [0.1.0-alpha.1] - 2026-11-10

First tagged release, published as an alpha pre-release.

### Added
- Five backends, all over HTTP with no shell-outs: Homebrew (bottles, source
  builds, zip and tar casks; disk images and installer packages are refused), winget (catalog, manifests and dry-run plans
  everywhere, installer execution on Windows), GitHub Releases, the Aqua
  registry, and a custom JSON registry with optional mirrors.
- `--version` and lockfile versions on every backend: GitHub Releases and Aqua
  (release tag), Homebrew (versioned formula `name@x`, or the current version
  when it satisfies the request), winget (older manifest directories), custom
  (registration history). A version no catalog can serve is refused, never
  rounded to a nearby one.
- Exclusive prefix lock, bounded concurrent installs, automatic snapshots and
  rollback on failure, SHA-256 verification, and refusal to overwrite files
  that are not maca's.
- Groups, pins, kinds, lockfiles (`lock`, `sync`, `sync --prune`).
- `shellenv`, `completions`, `doctor`, `outdated`, `clean`, `why`, `leaves`,
  `drift`, `gaps`, `conflicts`, `tui`, and `self-update`.
- Per-directory prefix and cellar through `maca.toml`.

### Fixed
- A GitHub archive with no linkable executables no longer deletes a keg that existed before the install, and the empty package directory is cleaned up when the keg was created by that install.
- `list`, `info` and `outdated` report a corrupt `pins.json` as an error
  instead of treating it as "no pins".
- `outdated` reports packages whose latest-version lookup failed (stderr
  warning, non-zero exit) instead of printing "all packages are up to date".
- `self-update` says that only stable releases are tracked when it finds no
  release; prereleases are not considered.
- winget ids with more than two segments (`Google.Chrome.Beta`,
  `Python.Python.3.12`) resolve to their nested winget-pkgs directories. A
  two-segment package whose directory also holds numeric sub-package
  directories may still list those as versions.
- A "no releases" or "not found" answer is recognised only from an HTTP 404
  status, not from a repo or package name that contains "404".
- Custom build steps expand `{{prefix}}` in the program word as well as in the
  arguments.
- Group names must be a single path component; `maca group create ../x` and
  similar are refused instead of writing or deleting files outside `groups/`.
- `maca upgrade` no longer reports packages as upgraded after the batch
  rollback reverted them, and says so when the rollback itself fails.
- github installs of archives that keep their executables at the archive root
  (not in `bin/`) now link them; an archive with no executables fails instead
  of reporting a successful empty install.
- github and aqua no longer install `.tar.xz`, `.tar.bz2`, `.tar.zst`, `.gz`,
  `.7z` and similar archives as a "raw" executable; they are skipped (github)
  or refused (aqua).
- `maca upgrade` and `outdated` no longer report a github or aqua package as
  up to date when the release lookup fails (rate limit, offline); the failure
  is reported for that package.
- aqua installs no longer link a dangling binary when `files[].src` names the
  archive's top directory; a file that is not in the archive is an error.
- aqua checksum assets using `{{.Asset}}`, `{{.AssetWithoutExt}}` or
  `{{.SemVer}}` now resolve, so those installs are verified.
- aqua http packages refuse a requested version instead of installing "latest".
- aqua `supported_envs: [all]` now matches every platform.
- Homebrew bottles tagged `all` (arch-independent) are now selected on arm64
  macOS and Linux instead of falling back to a source build.
- The cask URL allow-list checked a bare prefix, so `http://localhost.evil.com`
  and `http://localhost:80@evil.com` passed; it now shares the stricter
  loopback check used for custom registry mirrors.
- Versioned Homebrew formulae (`name@x`) request the GHCR token for
  `homebrew/core/name/x`, matching where the bottles are published.
- A source build whose formula declares no checksum now warns that it is
  UNVERIFIED.
- The Homebrew index cache is written atomically, a failed cache write no
  longer aborts `search`, and a corrupt cached index is dropped and refetched.
- Casks ignored `--version` and installed the current one; they now refuse a
  version the catalog does not publish.
- `rust-toolchain.toml` pins `stable`, and CI builds on
  the declared minimum Rust version (1.89).
- Removed reachable `unwrap`/`expect` panics in the winget version sort and the
  custom backend install path.
- Documentation described version pinning as verify-only and per-directory
  prefixes as planned; both describe what the code does.

### Changed
- A `maca.toml` that cannot be read or parsed is an error, so a typo cannot
  send an install into the global prefix.
- `MACA_CELLAR` takes precedence over a project or user `cellar` setting,
  as the documentation always said.

### Security
- Upgraded `zip` 2.6 to 9.5, which clears four RUSTSEC advisories (symlink and
  permission handling in extraction), `ratatui` 0.29 to 0.30 (drops the
  unsound `lru` 0.12), and replaced the unmaintained `serde_yaml` with
  `serde_norway`. `cargo audit` and `cargo deny check` are clean.
- Zip extraction now refuses absolute and drive-prefixed entry names itself
  (the newer `zip` quietly relativises them) and never applies setuid, setgid
  or sticky bits from an archive.
