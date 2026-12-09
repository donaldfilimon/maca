# maca

[![CI](https://github.com/donaldfilimon/maca/workflows/CI/badge.svg)](https://github.com/donaldfilimon/maca/actions)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![Rust](https://img.shields.io/badge/rust-1.100.1%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![Docs](https://img.shields.io/badge/docs-GitHub%20Pages-3fb950?logo=github)](https://donaldfilimon.github.io/maca/)

Cross-platform package manager for **macOS** and **Linux**, written in **Rust 2024** (MSRV 1.100.1).

<p align="center">
  <img src="docs/assets/banner.png" alt="maca — one binary, five ecosystems: Homebrew, winget, GitHub Releases, Aqua, and custom, with no shellouts" width="100%">
</p>

> **Live documentation & demo site:** [https://donaldfilimon.github.io/maca/](https://donaldfilimon.github.io/maca/)

maca installs packages from five sources **without shelling out to the native
package manager** (or to `gh` or `aqua`) for catalog or install work:

| Backend  | Catalog                                                                 | Installs                                                                                                   |
| -------- | ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `brew`   | Homebrew formula JSON API (`formulae.brew.sh`)                          | Bottles (OCI blobs from GHCR) **or source builds**                                                         |
| `winget` | `api.winget.run` search + `microsoft/winget-pkgs` manifests             | Windows installers (MSI/EXE) on Windows; dry-run plans everywhere                                          |
| `custom` | Local JSON registry + optional HTTP mirrors                             | `tar.gz`, single binaries, or source trees with build steps                                                |
| `github` | GitHub Releases API (`owner/repo` or `owner--repo`)                     | Host-matching `.tar.gz`, `.zip`, or a raw binary. `MACA_GITHUB_API` overrides the API origin               |
| `aqua`   | aqua standard registry (`name/name`, `name--name`, or `aqua:name/name`) | `github_release` assets and concrete `http` URLs. `MACA_AQUA_INDEX` and `MACA_AQUA_RAW` override the index |
| `tap`    | Third-party Homebrew taps (`owner/repo/formula`), read with a restricted Ruby formula parser | Bottles, or source builds of simple formulae. Registered with `maca tap add`; see [Taps](#taps) |

`--backend auto` (the default) searches custom, brew, winget, github, aqua and
any registered taps at once and ranks the merged result. Install treats a
three-part `owner/repo/formula` as a tap formula; otherwise it uses the first
of custom, brew, then an `owner/repo` or `aqua:` spec, then winget. Select a
source by name with `--backend github`, `--backend aqua` or `--backend tap`.

## Why maca

One machine. Several catalogs. One binary. maca installs from Homebrew, winget,
GitHub Releases, the Aqua registry, and a registry of your own without making
you install a package manager for each of them first.

|                                             | maca                                           | Homebrew                            | winget         | aqua                    | Nix                                     |
| ------------------------------------------- | ---------------------------------------------- | ----------------------------------- | -------------- | ----------------------- | --------------------------------------- |
| Runs on                                     | macOS and Linux, Windows in progress           | macOS (Linux is a separate install) | Windows        | macOS, Linux, Windows   | macOS, Linux                            |
| Installs without the other tool present     | yes                                            | it is the tool                      | it is the tool | it is the tool          | it is the tool                          |
| Catalogs from one binary                    | five, and growing                              | one                                 | one            | one                     | one, from source descriptions           |
| A failed install puts the machine back      | automatic snapshot and rollback                | no                                  | no             | no                      | the store waits for a generation switch |
| Two installs at once stay consistent        | exclusive prefix lock                          | no                                  | no             | no                      | builds are isolated                     |
| An environment you can hand to someone else | fetched where the catalog serves the version, checked otherwise | `Brewfile`                          | no             | version-pinned registry | fully hermetic                          |

**Five catalogs, zero extra tools.** Homebrew formula JSON, the winget catalog,
GitHub Releases, the Aqua registry, and a local registry are HTTP APIs maca
calls itself. Nothing has to be installed first — not `brew`, not `winget`, not
`gh`, not `aqua`. Each of those tools does one catalog. maca does all five, and
a sixth is a backend, not a new product.

**Installs that fail undo themselves.** Every mutating command snapshots the
prefix before it touches anything. If it fails, the kegs, links, and ledger
entries it created come back out and the previous ones go back in. Homebrew
keeps old kegs but leaves a failed multi-package install where it stopped.
winget and aqua install forward and stop. Two maca processes share one exclusive
prefix lock, so they cannot race the cellar or the ledger.

**Verified before it lands, and nothing of yours gets overwritten.** Every
artifact that declares a SHA-256 is checked before it is unpacked. On macOS and
Linux a binary or man page that already belongs to you, or to another package,
is left alone and reported instead of replaced.

**An environment you can commit.** Groups name a set of packages. Pins hold one
at the version you installed. `maca.lock.json` records the whole prefix, and
`maca sync` installs exactly what it names — and rolls back if the version it
gets is not the one the lock recorded. A locked version is fetched where the
catalog still serves it (see below) and refused where it does not; source
builds are sandboxed, but this is not Nix-style hermeticity.

### On the way

The gaps against the specialists were features in progress. Most have landed;
each one's caveats are in [Limits](#limits-honest-scope).

- **Pinned versions, fetched where the catalog can serve them.** `--version`,
  a group version, and a lockfile version fetch that release instead of the
  current one. GitHub Releases and the Aqua registry name a tag (tried with and
  without its leading `v`); Homebrew resolves a versioned formula (`python@3.12`)
  or its current version when that satisfies the request; winget resolves an
  older manifest directory; a custom entry keeps its earlier registrations. A
  catalog that cannot serve the request is refused, never rounded to a nearby
  version. `maca sync` still rolls back if what comes back is not what the lock
  named.
- **Per-directory versions.** asdf and mise switch language versions per
  project. A `maca.toml` in a directory (or any parent) scopes the prefix, and
  optionally the cellar, for every command run below it; see
  [Project files](#project-files). The ledger records packages per prefix, so
  two prefixes can hold different versions of one package, including prefixes
  that share one cellar.
- **Casks.** Zip and tar casks install from the Homebrew cask API
  (`maca install cask:<token>`), checksummed, with their binaries linked and
  the app bundle left in the cellar. On macOS, disk images (`.dmg`) and
  installer packages (`.pkg`) are unpacked too, and `--link-apps` links the
  `.app` bundles into `~/Applications`; see [Casks](#casks).
- **Taps.** `maca tap add owner/repo` registers a third-party Homebrew tap and
  `maca install owner/repo/formula` installs from it; see [Taps](#taps).
- **Bottle text files.** `@@HOMEBREW_*@@` placeholders in the text files of a
  bottle (`.pc`, scripts, `.cmake`, `.la`) are rewritten, as `mach_o` and `elf`
  already did for compiled files.
- **Hermetic builds.** A source build inherits only its search path, locale,
  and temporary directory. Tokens, `CFLAGS`, and anything else in the caller's
  environment are dropped, and `SOURCE_DATE_EPOCH` is fixed. On macOS the build
  also runs under a `sandbox-exec` profile; see
  [Source builds](#source-builds). It is a write-confinement sandbox, not a Nix
  one.
- **Services are a non-goal for now.** `maca services` needs launchd and
  systemd integration that cannot be verified here, so it is deferred past 1.0.
- **Windows installs, not just Windows plans.** The winget catalog, manifest
  resolution, checksum verification, and dry-run plans run today. The installer
  launch path is written and compile-gated to Windows, and is waiting on a
  Windows host to be exercised — see [Limits](#limits-honest-scope) for exactly
  what has and has not run.

## Install

With the install script, which picks the archive for this machine, verifies
its checksum and puts `maca` in `~/.local/bin` (`MACA_INSTALL_DIR` to change,
`MACA_VERSION` to pin a tag):

```sh
curl -fsSL https://raw.githubusercontent.com/donaldfilimon/maca/main/scripts/install.sh | sh
```

Or by hand, from a release archive (macOS arm64 and x86_64, Linux arm64 and x86_64; see
the [releases page](https://github.com/donaldfilimon/maca/releases)). Each
archive holds the single `maca` binary and has a `.sha256` next to it. The
Linux archives are built on Ubuntu 24.04 and need glibc 2.39 or newer. A
Windows `.zip` is part of the release workflow but no published release
carries one yet (see [Limits](#limits-honest-scope)):

```sh
triple=aarch64-apple-darwin   # or x86_64-apple-darwin, aarch64-unknown-linux-gnu, x86_64-unknown-linux-gnu
base=https://github.com/donaldfilimon/maca/releases/download/v0.1.0-alpha.2
curl -fsSLO "$base/maca-$triple.tar.gz" -O "$base/maca-$triple.tar.gz.sha256"
shasum -a 256 -c "maca-$triple.tar.gz.sha256"   # sha256sum -c on Linux
tar -xzf "maca-$triple.tar.gz" && ./maca --version
```

Or from source:

```sh
cargo build --release
eval "$(./target/release/maca shellenv)"
```

Override the prefix with `--prefix` or `MACA_PREFIX`. Set `MACA_HOME` to move
the whole data directory (ledger, pins, snapshots, groups, registry, cache,
logs and the default prefix) somewhere other than `~/.maca`. `MACA_APPS_DIR`
sets where `--link-apps` links `.app` bundles, and `MACA_SANDBOX` (or
`--sandbox`) sets the source-build sandbox policy; both also have `config.toml`
keys (`apps_dir`, `sandbox`).

## Commands

```sh
maca shellenv                      # export PATH, MACA_PREFIX, MANPATH, INFOPATH
maca shellenv --shell fish         # fish shell configuration
maca completions zsh > ~/.zfunc/_maca # shell completions (bash, zsh, fish, elvish, powershell)
maca search jq                     # search all backends (cached brew index)
maca search jq --json              # machine-readable
maca info jq
maca install jq                    # installs dependencies too
maca install jq tree --jobs 4      # concurrent installs
maca install owner/repo --backend github --version 14.1.0
maca install cask:iterm2 --backend brew   # zip/tar casks; dmg and pkg too on macOS
maca install cask:rectangle --backend brew --link-apps   # also link the .app into ~/Applications
maca install jq --build-from-source
maca --sandbox strict install jq --build-from-source   # off | confined (default) | strict
maca tap add owner/repo             # a third-party Homebrew tap
maca tap list
maca install owner/repo/formula     # installs from that tap
maca tap remove owner/repo
maca install code --kind app       # kind: app|plugin|cli|library|other
maca app install code              # kind-specific aliases
maca plugin install ...
maca cli install jq
maca list --kind cli
maca outdated                      # check for newer versions without upgrading
maca outdated --json
maca upgrade                       # honours pins
maca remove jq
maca why oniguruma                 # reverse dependencies
maca leaves                        # installed packages nothing else depends on
maca drift                         # pins that differ from the installed version
maca gaps dev                      # group members missing or at the wrong version
maca conflicts                     # two packages claiming the same binary

maca group create dev
maca group add dev jq --backend brew --kind cli
maca group install dev             # concurrent
maca group export dev              # writes a lockfile
maca lock                          # lockfile from the ledger
maca sync                          # install what the lock names; fails if a version differs
maca sync --prune                  # also remove packages the lock does not name

maca pin jq                        # pin to the installed version
maca unpin jq

maca snapshot create --note "before upgrade"
maca snapshot list
maca snapshot diff <older> <newer> # added, removed, and version changes
maca snapshot restore <id>
maca snapshot delete <id>
maca snapshot prune --keep 5       # keep N latest snapshots
maca clean                         # clean logs, tempdirs, prune snapshots
maca clean --all                   # also clean 31 MiB catalog cache

maca self-update --check
maca self-update
maca self-update --auto on          # check at most once a day, before a command
maca self-update --auto status
maca self-update --auto off
maca tui                           # interactive terminal UI
maca doctor                        # diagnostics: prefix, toolchain, network, symlinks
maca custom add --name hello --version 1.0.0 \
  --url https://example.com/hello.tar.gz --sha256 <hex>
maca custom add --name hello --version 1.0.0 --needs-network \
  --url https://example.com/hello-src.tar.gz --sha256 <hex> \
  --build-step 'make install PREFIX={{prefix}}'   # refused under --sandbox strict
maca custom list
maca custom remove hello
```

## Safety

- **Exclusive prefix lock** (`<prefix>/.maca.lock`, `flock`/`LockFileEx`) so
  concurrent maca processes cannot race the ledger or cellar. `upgrade` (CLI
  and TUI) checks catalog versions **without** the lock, then takes it only to
  change state and re-validates each planned upgrade against the ledger and
  pins at that point, so a plan that went stale (another upgrade, a new pin,
  a removal) is skipped rather than applied. This holds by construction; the
  CLI orchestration is unit-tested with fakes (lock free during checks, held
  during apply, stale plans skipped), the TUI path only by a source-ordering
  test, and no test runs two real processes. Packages recorded under another
  prefix are reported as skipped, not upgraded.
- **Concurrent installs** with a bounded job pool (`--jobs`, default 4); ledger
  writes are serialized.
- **Automatic snapshot** before `install`/`remove`/`upgrade`/`sync`/`group
install` and before each TUI action (disable
  with `--no-snapshot` where offered). A failed operation rolls the prefix back
  automatically: kegs, links and ledger entries created after the snapshot are
  removed, and the snapshotted ones are put back.
- **SHA-256 verification** of every artifact that declares a checksum. Bottles
  always do. A custom registry entry without `sha256` is installed with a
  loud warning; the hash guards against a corrupted or swapped download, not
  against a registry you should not trust.
- **Nothing foreign is overwritten** (macOS and Linux): a `bin/` or `share/`
  entry that belongs to another package or is a file of your own is left in
  place and reported. On Windows these entries are copies, which carry no
  owner, so an existing one is replaced; uninstall removes only copies that
  are still identical to the package's files.
- **Staged extraction and atomic state writes**: a keg appears at its final
  path only after a complete unpack, and the ledger, pins, lockfile and
  snapshot manifests are written through a temp file and a rename.
- **Custom registry mirrors** must be `https://` (plain `http://` is accepted
  only for localhost). Package names and versions that are not plain path
  components are refused.
- **Mach-O relocation**: bottles are rewritten with `install_name_tool`
  (`@@HOMEBREW_CELLAR@@`, `@@HOMEBREW_PREFIX@@`) and ad-hoc re-signed with
  `codesign`, so they run on Apple Silicon. These are Apple developer tools,
  not package managers; no `brew` binary is required.
- **Text-file relocation**: the `@@HOMEBREW_PREFIX@@`, `@@HOMEBREW_CELLAR@@`,
  `@@HOMEBREW_REPOSITORY@@` and `@@HOMEBREW_LIBRARY@@` tokens in a bottle's
  text files are replaced too. Only regular files up to 8 MiB with no NUL byte
  in their first 8 KiB are touched; each is rewritten atomically with its mode
  kept, and symlinks are skipped. A prefix or cellar path with whitespace is
  refused when a file needs it.
- **Source-build sandbox** (default `confined`): see
  [Source builds](#source-builds).
- **Casks never run an installer.** A disk image is mounted read-only and
  detached again, a `.pkg` is expanded and only its payload kept. Nothing is
  written outside the keg unless `--link-apps` is given, and then only to the
  apps directory.
- **Space-free default prefix** (`~/.maca/prefix`) so source build recipes that
  split on whitespace work.

## Source builds

`maca install <formula> --build-from-source` downloads the formula's source
tarball, verifies its checksum, installs dependencies, detects the build system
(`configure`, CMake, Meson, Make, Cargo, Python), compiles, and installs into
the cellar. Build logs land in `<data>/logs/`.

The custom backend supports build steps directly:

```sh
maca custom add --name hello --version 1.0.0 \
  --url https://example.com/hello-src.tar.gz --sha256 <hex> \
  --build-step 'make install PREFIX={{prefix}}'
```

Steps are split with shell-style quoting, so paths with spaces work; `{{prefix}}`
expands to the install destination.

### Build sandbox

A build runs code from a tarball, so every build step goes through a sandbox
policy: `--sandbox off|confined|strict`, or `MACA_SANDBOX`, or `sandbox` in
`config.toml`, in that order. The default is `confined`.

| Policy     | macOS (`sandbox-exec`)                                                                                   | Elsewhere                          |
| ---------- | -------------------------------------------------------------------------------------------------------- | ---------------------------------- |
| `off`      | no confinement                                                                                           | no confinement                     |
| `confined` | writes only to the source tree, the keg, a private temp dir and `~/.cargo`, `~/.cache`, `~/Library/Caches`; network allowed | a private `TMPDIR` only, no filesystem confinement |
| `strict`   | `confined`, plus no network and a private `HOME`; Cargo and Python builds and custom entries added with `--needs-network` are refused | refused (it cannot be enforced)    |

If `sandbox-exec` does not work on the machine (for example when maca already
runs inside a sandbox), `confined` warns and builds unconfined and `strict`
refuses. See [Limits](#limits-honest-scope).

## Casks

`maca install cask:<token>` (or `--cask`) reads the Homebrew cask API, checks
the SHA-256, and unpacks into the cellar. Zip and tar archives work on every
host. On macOS a `.dmg` is attached read-only with `hdiutil`, its visible
top-level entries are copied into the keg with `ditto`, and it is detached
again. A `.pkg` is expanded with `pkgutil --expand-full` and only its payload is
kept, under `<keg>/payload/<component>/`; the installer and its scripts never
run. Other formats are refused before anything is downloaded, and so are disk
images and packages on Linux.

`--link-apps` links the keg's `.app` bundles into the apps directory:
`MACA_APPS_DIR`, then `apps_dir` in `config.toml`, then `~/Applications`. It
never uses `/Applications`. A link maca did not make is left alone and
reported. Once a package has been linked, an upgrade keeps the link pointing at
the new version, and `remove` and a snapshot restore clean it up.

## Taps

```sh
maca tap add owner/repo                # GitHub repository owner/homebrew-repo
maca tap add owner/repo --url https://example.com/tap   # another base serving Formula/<name>.rb
maca install owner/repo/formula
maca tap list
maca tap remove owner/repo             # installed packages stay installed
```

A formula is read, never run: maca does not execute Ruby. A restricted
line-based parser understands the declarative part of the formula DSL (`desc`,
`homepage`, `url`, `sha256`, `version`, `revision`, `depends_on`,
`uses_from_macos`, and the `bottle do` block) and turns it into the shape of
Homebrew's formula JSON, so the bottle pipeline (checksum, extraction,
relocation, links, rollback) is shared with `brew`. A package is recorded as
`owner--repo--formula` with backend `tap`, which is how `upgrade` finds it
again. Search lists a tap's formulae through the GitHub contents API for taps
at their default location, and looks up an exact name for any tap. Anything the
parser cannot express is refused with the construct named, not guessed; the
list is in [Limits](#limits-honest-scope).

## Groups, kinds, and lockfiles

- **Kinds** — `app`, `plugin`, `cli`, `library`, `other` — recorded per package
  and filterable (`maca list --kind cli`).
- **Groups** — named profiles of packages with optional versions, installed as
  a unit. `group install` exits non-zero if any member fails or resolves to a
  different version than the group names.
- **Lockfiles** — `<prefix>/maca.lock.json` records name, version, backend and
  kind. `maca sync` asks the backend for the locked version. GitHub Releases
  and Aqua install that release; Homebrew resolves a versioned formula or its
  current version, winget an older manifest, and a custom entry its
  registration history. A catalog that cannot serve the locked version refuses
  the request. In every case `sync` **fails, rolling back, if the version
  it gets differs from the lock**. Packages already at the locked version are
  skipped. `--prune` runs last and only if every install succeeded.
- **Pins** — `maca pin <pkg>` holds a package at its installed version:
  `upgrade` (CLI and TUI) skips it. A pin cannot name a different version, and
  an unreadable `pins.json` stops `upgrade` rather than releasing the pins.

## Project files

A `maca.toml` in the working directory or any parent scopes maca to that
tree. The nearest file that names the key wins. Precedence for the prefix is
`--prefix` / `MACA_PREFIX`, then the project file, then `config.toml`, then
`<data>/prefix`.

```toml
prefix = "prefix"        # relative paths resolve against the file's directory
cellar = "/opt/maca-kegs" # optional: share kegs between several prefixes
```

The cellar resolves as `MACA_CELLAR`, then the project file, then
`config.toml`, then `<prefix>/cellar`. A project file that does not parse is an
error, not a fallback to the global prefix. Only `prefix` and `cellar` are read
from a project file, so entering a directory can relocate installs but cannot
change backends, mirrors or the update repository.

## Layout

```
~/.maca/config.toml                 # optional user config
~/.maca/installed.json              # install ledger, one record per (package, prefix)
~/.maca/custom-registry.json        # custom backend registry
~/.maca/taps.json                   # registered taps
~/.maca/groups/<name>.json          # groups
~/.maca/snapshots/<id>/             # snapshots
~/.maca/cache/brew-index.json       # cached catalog index (1h TTL)
~/.maca/logs/                       # source build logs
~/.maca/prefix/cellar/<name>/<ver>/ # extracted artifacts
~/.maca/prefix/opt/<name>           # Homebrew-style keg symlink
~/.maca/prefix/bin/<exe>            # symlinks into the cellar
~/.maca/prefix/share/...            # symlinks for man pages, info docs, completions
~/Applications/<name>.app           # only with --link-apps (MACA_APPS_DIR or apps_dir to move)
```

The ledger is shared by every prefix under one `MACA_HOME`, but a record names
the prefix it belongs to. Commands that list or change packages (`list`,
`outdated`, `why`, `info`, `upgrade`, `sync`, `lock`, snapshots, the TUI) see only
the current prefix's records. Pins and groups stay per data dir and are keyed
by package name.

## TUI

`maca tui` opens a full-screen console: a masthead with the version and prefix
counts, numbered tabs, a list, and an inspector. The Installed tab lists the
current prefix's packages. `?` opens a help overlay.

| Tab       | Keys                                                                                      |
| --------- | ----------------------------------------------------------------------------------------- |
| Installed | `j`/`k` move · `f` kind filter · `p` pin toggle · `u` upgrade · `r` remove · `s` snapshot |
| Search    | `/` edit query · `Enter` search · `i` install                                             |
| Groups    | `g` install group                                                                         |
| Snapshots | `z` restore                                                                               |

`q` or `Ctrl-C` quits. `1`–`4` switch tabs. Remove and snapshot restore ask
for confirmation (`y` to proceed, `n`, `Esc`, or `q` to cancel). While the
help or confirm overlay is open, `q` does not quit. Each mutating action
locks the prefix only while it runs (an upgrade's version check runs before
the lock; a pin toggle does not take a snapshot), so other `maca` commands
work while the TUI is open. If one is running, the action reports "prefix
busy" instead of waiting.

## Self-update

`maca self-update` fetches the latest GitHub release of the configured repo
(`MACA_UPDATE_REPO` or `update_repo` in config, default `donaldfilimon/maca`),
downloads the asset for the host target, verifies its `.sha256` companion,
backs up the current binary, and replaces itself. A release without the
`.sha256` file is refused unless `--force` is given.

`maca self-update --auto on` turns on a daily check (written to `config.toml`
as `auto_update`; the interval is `auto_update_hours`, default 24). The next
command other than `self-update`, `shellenv`, or `completions` runs that check
when `<data>/auto-update.stamp` is older than the interval, then continues.
A failed check is a warning on stderr and does not fail the command. The
process that installed an update is still the previous binary; the new one
is what the next command runs. `MACA_AUTO_UPDATE=on|off` and
`MACA_AUTO_UPDATE_HOURS` override the config for one process. The check is
off until you turn it on. `scripts/install.sh` turns it on unless
`MACA_AUTO_UPDATE` is `0` or `off`.

A stable build tracks the latest stable release. `--prerelease` also
considers prereleases and picks the highest version among the published,
non-draft releases; a build that is itself a prerelease (an alpha) does this
without the flag, since it has no stable release to move to. One backup of
the previous binary, `maca.bak.<timestamp>`, is kept next to the binary;
earlier backups are removed after a successful update.

Release asset convention: `maca-<target>.tar.gz` plus
`maca-<target>.tar.gz.sha256`, where `<target>` is a Rust target
triple such as `aarch64-apple-darwin`.

On Windows the asset is `maca-<target>.zip` (plus `.sha256`) holding
`maca.exe`. The checksum is verified on the archive before extraction. The
extractor rejects any entry with an absolute or `..` path, takes only
`maca.exe` (one regular file at the archive root or one directory down; more
than one is an error), reads at most 256 MiB of it, and fails with a typed
error if the binary is missing or the archive is corrupt. The `.tar.gz` path
follows the same rules. The running
`maca.exe` is replaced by renaming it to a `maca.bak.<timestamp>` backup and
renaming the new file into place. The repository's `release.yml` and
`scripts/package-release.ps1` are written to produce this `.zip`, but no
workflow run has happened, so no published release carries a Windows asset
yet.

## Limits (honest scope)

- **Windows installer execution is implemented but unverified.** No Windows
  host was available to execute MSI/EXE installers. The winget catalog,
  manifest resolution, checksum verification, and `--dry-run` plans are
  verified on macOS; the installer launch path is compile-gated to Windows.
- **Self-update has run against a real release on macOS arm64, Linux and,
  under Rosetta, the `x86_64-apple-darwin` build.** `self-update --force`
  replaced a copy of the binary from a published prerelease on each, and an
  end-to-end test drives the whole path against a loopback server. The Intel
  run was emulated on an Apple Silicon Mac; it has not run on Intel hardware.
  `0.1.0-alpha.1` predates
  the prerelease channel and only looks for a stable release, so it cannot
  update itself; install a later build over it.
- **Windows self-update has never run on Windows.** The `.zip` extraction and
  the rename-based replacement helper are platform-independent code that is
  unit-tested on macOS only (zip archives built in the tests). The Windows
  call path that feeds them, and replacing a running `maca.exe`, are
  compile-checked at most (`scripts/cross-check.sh`), not executed.
- **Homebrew bottles on Linux need `patchelf`.** A bottle's binaries name a
  placeholder loader and library path that must be rewritten for the maca
  prefix, as `brew` does. maca uses `patchelf` for that (`apt install
  patchelf`); without it an install of such a bottle is refused and rolled
  back, and `maca doctor` warns. Checked on arm64 Linux (Ubuntu 24.04) with
  `jq`, `tree`, `fd` and `sqlite`. Text files inside a bottle are rewritten
  on both OSes (see below); binaries rely on `mach_o` and `elf`.
- **Text relocation is a token replacement, not a parse.** It rewrites the four
  `@@HOMEBREW_*@@` tokens in plain-text files up to 8 MiB. A text file larger
  than that, a file with a NUL in its first 8 KiB, and a symlink are skipped.
  A prefix or cellar path that contains whitespace is refused when a file
  needs it. Tokens inside compiled files are only handled by `mach_o` and
  `elf`. Exercised by an end-to-end test against a loopback server, not
  against a broad sample of real bottles.
- **Source-build sandboxing is macOS only and uses a deprecated tool.**
  `sandbox-exec` is deprecated by Apple; it works on the Mac this was developed
  on, but Apple can remove it. maca probes it once: if it does not work
  (for example inside another sandbox) `confined` warns and builds unconfined,
  and `strict` refuses. On Linux and Windows `confined` only gives the build a
  private `TMPDIR`, and `strict` is refused. Under `confined` the network is
  open and `~/.cargo`, `~/.cache` and `~/Library/Caches` are writable. It
  confines build steps, not what a fetched archive contains. It is not a Nix
  sandbox.
- **Disk-image and package casks are macOS only.** A `.dmg` or `.pkg` cask on
  Linux is refused before download. The macOS path shells out to `hdiutil`,
  `ditto` and `pkgutil`, which are system tools, not package managers. Tests
  build their own disk images and packages (`hdiutil`, `pkgbuild`). A disk
  image that presents a software licence agreement is an error: maca does not
  accept one non-interactively, and `hdiutil`, `ditto` and `pkgutil` are run
  with a closed stdin. A `.pkg` payload is stored but its installer scripts
  are never run, so a cask that depends on them will not be set up as the
  vendor intends. Only the visible top-level entries of a disk image are
  copied (symlinks such as the `Applications` alias are skipped).
  `--link-apps` never writes to `/Applications`. Declared font files are
  linked under `<prefix>/share/fonts`, never into `~/Library/Fonts`. On Intel,
  a cask variation is used only for the host macOS codename and older
  releases, so a newer key cannot replace the host artifact; arm64 uses only
  the exact `arm64_<codename>` key, and Linux only the exact `x86_64_linux` or
  `arm64_linux` key. Which real casks this has been run against is recorded
  in `docs/plans/2026-12-09-live-testing.md`.
- **The tap reader understands a subset of the formula DSL.** It reads the
  declarative lines and the `bottle do` block, and refuses what it cannot
  express: interpolated urls, `depends_on` inside `stable` or an unknown
  `on_*` block, and dependencies on other taps. `depends_on` and
  `uses_from_macos` inside `on_macos`, `on_linux`, `on_arm` and `on_intel`
  are kept only when that condition matches the host. A bottle `root_url` of
  `https://ghcr.io/v2/<org>/<repo>` is an OCI blob. Install fetches that
  formula's image index (tag `version`, or `version-rebuild` when the bottle
  was rebuilt) and uses `sh.brew.bottle.digest`; a tag the index does not
  list is omitted, so that host has no bottle. Any other `ghcr.io` root still
  yields no bottle URL.
  Search does not call the registry. A source build is refused for formulae
  with resources, patches, `stable` blocks, a matching `on_*` block that
  contains more than dependencies, an unknown `on_*` block that does the
  same, or no `sha256`. A tap formula can ship an older version only if it
  says so: `--version` must equal what the tap publishes. Tap search lists
  formulae through the GitHub contents API, which is rate limited, and only
  for taps at their default location.
- **Source builds are best-effort.** Autotools, CMake, Meson, Make, Cargo, and
  Python projects are detected; projects with bespoke build systems fail with a
  clear message and a log path.
- **Homebrew dependency resolution** uses the formula `variations` entry for
  this host when it has one (`arm64_<codename>`, `<codename>`, `x86_64_linux`,
  or `arm64_linux`; exact key only). A `dependencies` field on that entry
  replaces the top-level list, and an `executables` field is the command list
  linked into `bin/`. With no dependency variation, `uses_from_macos` is
  system-provided on macOS when the bound is satisfied (`since:` is that
  release or newer; an empty bound always is) and is a normal dependency on
  Linux.
- **Snapshots cover the packages installed in their prefix** (or only the
  `--only` ones), and restoring one changes nothing outside that scope. On
  APFS they are copy-on-write clones (`cp -c`), so they take no extra space
  until files change; elsewhere they are full recursive copies, so a snapshot
  of a large prefix is not free.
- **Per-prefix ledger and shared cellars.** One `installed.json` serves every
  prefix under a `MACA_HOME`; a record is identified by package name and
  prefix, so two prefixes can hold different versions of one package, also
  over a shared cellar (`MACA_CELLAR`). A keg shared that way is deleted only
  when the last record using it is removed. Records written before this
  change carry no prefix and are assigned by the cellar that holds their keg.
  Pins and groups are still per data dir and keyed by package name, so a pin
  made in one prefix applies to a same-named package in another. Covered by
  unit tests and two end-to-end tests (separate and shared cellar); concurrent
  processes in two prefixes are covered only by the ledger's file lock, not by
  a test that runs them.
- **Older versions only where the catalog serves them.** `--version`, a group
  version and a lockfile version are honoured by GitHub Releases, Aqua,
  Homebrew (versioned formulae), winget (older manifests) and the custom
  registry (registration history). A request no catalog can serve is refused,
  never rounded to a nearby version.
- **Release and CI workflows are written but have never run.** Pushing a
  `v<version>` tag is meant to build five targets (Linux x86_64 and arm64,
  macOS arm64 and Intel, Windows `.zip`) and an aggregate `SHA256SUMS`;
  `ci.yml` has a Windows job (`continue-on-error`) for a live winget install and
  `.zip` self-update, and `smoke.yml` is a nightly live-network install check.
  GitHub Actions has not run a job for this repository (the account is
  billing-locked), so none of this, the new runner labels (`ubuntu-24.04-arm`,
  `macos-15-intel`), `scripts/package-release.ps1` or the Windows asset has
  been executed. The published archives were built locally:
  `scripts/package-release.sh` for the macOS ones (it cross-builds the other
  macOS architecture, never another OS) and `scripts/linux-vm-check.sh` for
  the Linux ones, which runs `./check.sh` on a clean export inside a Linux VM
  first. Nothing has been verified on GitHub's runners.

## Development

```sh
./check.sh
```

Runs `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, a
release build, and `maca doctor`.

See [CONTRIBUTING.md](CONTRIBUTING.md) for build instructions, testing, and
how to contribute.

## Security

See [SECURITY.md](SECURITY.md) for reporting vulnerabilities.

## Code of Conduct

See [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

Apache-2.0 — see [LICENSE](LICENSE).
