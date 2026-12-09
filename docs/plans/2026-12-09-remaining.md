# Remaining-work tranche (2026-12-09)

## Objective

Close the feature gaps the earlier plans listed as open (bottle text
relocation, dmg and pkg casks, taps, a build sandbox, a per-prefix ledger, a
wider release matrix) and record, in one place, what is still open. This file
supersedes the "Still open" sections of
[2026-11-10-alpha-completion.md](2026-11-10-alpha-completion.md),
[2026-11-10-versions-casks.md](2026-11-10-versions-casks.md) and
[2026-11-10-production.md](2026-11-10-production.md).

## Delivered

Commits on `main` since `0.1.0-alpha.2` (`59b1dca`) through
`3d03e7a93c6c3010ebba059d98a216847766030a` are on `origin/main`. Nothing is
tagged. `bd42fa9` chooses the host cask artifact, fetches a
`https://ghcr.io/v2/...` tap bottle as an OCI blob, and links declared fonts
under the prefix share directory. `d5681c3` sends a `cask:` spec to Homebrew
under `--backend auto`. The live installs are in
[2026-12-09-live-testing.md](2026-12-09-live-testing.md). The gates at
`6f2252f` are in the evidence table. The Rust floor is 1.100.1, and
`maca tui` is a full-screen console. Automatic self-update
(`maca self-update --auto`) is in `src/autoupdate.rs`; its gate is the last
row of the table. The CI MSRV job was edited to match the Rust floor and has
not run.

- **Text-file placeholder rewrite** (`25fd033`, `src/text_reloc.rs`). The
  `@@HOMEBREW_PREFIX@@`, `@@HOMEBREW_CELLAR@@`, `@@HOMEBREW_REPOSITORY@@` and
  `@@HOMEBREW_LIBRARY@@` tokens are replaced in the text files of a bottle
  (at most 8 MiB, no NUL in the first 8 KiB, atomic, mode kept, symlinks
  skipped). A prefix with whitespace is refused only when a file needs it.
  Tokens in binaries stay with `mach_o` and `elf`.
- **Release and CI workflows** (`41bdb71`, written, never run). `release.yml`
  matrix: ubuntu-latest x86_64, ubuntu-24.04-arm, macos-latest arm64,
  macos-15-intel, windows-latest (zip via `scripts/package-release.ps1`), plus
  a `SHA256SUMS` job; `ci.yml` gains `windows-live` (`continue-on-error`);
  `smoke.yml` is a nightly live-network install check.
- **`.dmg` and `.pkg` casks on macOS, `--link-apps`** (`157b459`,
  `src/cask_media.rs`). A disk image is attached read-only with `hdiutil`,
  copied with `ditto` and detached through a drop guard; a package is expanded
  with `pkgutil --expand-full` and only the payload is kept under
  `<keg>/payload/<component>/`; the installer never runs. `--link-apps` links
  `.app` bundles into `MACA_APPS_DIR`, then `apps_dir`, then `~/Applications`
  (never `/Applications`); earlier links follow an upgrade, and `remove` and
  snapshot restore clean them. Other platforms still refuse dmg and pkg.
- **Third-party taps** (`a2dd52b`, `src/tap.rs`). `maca tap add owner/repo
  [--url base]`, `tap list`, `tap remove`; install as `owner/repo/formula`
  (ledger name `owner--repo--formula`, backend `tap`) through a restricted
  line-based formula parser; `taps.json` in the data dir; search through the
  GitHub contents API for default-base taps plus an exact-name lookup;
  `upgrade` works from the ledger name. `BackendKind::Tap` is dispatched in
  `install_with_backend`, `latest_version`, `auto_install` and
  `suggest_backend`, `search_all`, `cmd_search` and `info_one`.
- **Sandboxed source builds** (`241bd3b`, `src/sandbox.rs`). Global
  `--sandbox off|confined|strict` (`MACA_SANDBOX`, `sandbox` in `config.toml`),
  default `confined`. On macOS, `sandbox-exec` confines writes to the source
  tree, the keg, a private temp dir and tool caches; `strict` also denies the
  network, uses a private `HOME` and refuses Cargo and Python builds and custom
  entries added with `--needs-network`. Elsewhere `strict` is refused and
  `confined` gives a private `TMPDIR` only. A failed probe falls back with a
  warning (`confined`) or refuses (`strict`).
- **Per-prefix ledger** (`d12b157`, `src/state.rs`). Records carry a `prefix`;
  identity is (name, prefix); legacy records without one are scoped by cellar.
  Two prefixes can hold different versions of one package, including prefixes
  sharing a cellar (`MACA_CELLAR`); a shared keg is deleted with its last
  record. `list`, `outdated`, `why`, `info`, `pin` lookups, the TUI, `sync`,
  `lock`, `upgrade` and snapshots are scoped to the current prefix. The
  "already installed in another prefix" refusal is removed. Pins stay per data
  dir by name.

## Evidence

Observed on 2026-12-09 on an Apple M5 Mac (macOS arm64), serialised with
`CARGO_BUILD_JOBS=1`:

| Check | Result |
| --- | --- |
| Full `./check.sh` on `315404a` (macOS arm64) | exit 0: fmt, clippy `-D warnings`, 173 unit + 39 integration tests, `cargo deny` (advisories, bans, licenses, sources ok), release build, `maca doctor` (10 passed, 1 warning, 0 failures) |
| `./scripts/cross-check.sh` at `fcb7bb4` (Linux and Windows clippy, compile only) | exit 0. The first run failed on a macOS-only test constant that was dead code on Linux; gated in `fcb7bb4` |
| `./scripts/linux-vm-check.sh arm64` at `fcb7bb4` (Ubuntu 24.04 VM) | `check.sh: OK`: 173 unit + 34 integration tests (the five macOS-only dmg, pkg and sandbox tests are not compiled there); packaged `maca-aarch64-unknown-linux-gnu.tar.gz` |
| `x86_64-apple-darwin` build via `scripts/package-release.sh` | built and packaged (Mach-O x86_64) |
| `self-update --check --prerelease` then `--prerelease --force` on a *copy* of that binary under Rosetta, against the real `v0.1.0-alpha.2` prerelease | "up to date", then "updated to v0.1.0-alpha.2": the copy's hash changed (`0032d45b...` to `d5e69b37...`), it is still a Mach-O x86_64 executable that runs (`maca 0.1.0-alpha.2`), exactly one `maca-copy.bak.<seconds>` backup remained, and the binary under test was untouched. Emulated on Apple Silicon, not Intel hardware |
| MSRV build with the updated `Cargo.lock`: `rustup run 1.89.0 cargo build --locked` (rustc 1.89.0, `rustup toolchain install 1.89.0 --profile minimal` was added to this machine for it) | exit 0 |
| Full `./check.sh` at `6f2252f` (macOS arm64) | exit 0: fmt, clippy `-D warnings`, 186 unit + 39 integration tests, `cargo deny` (advisories, bans, licenses, sources ok), release build, `maca doctor` (10 passed, 1 warning, 0 failures). The warning is that the real prefix `bin` is not on `PATH` |
| `./scripts/cross-check.sh` at `6f2252f` | exit 0: clippy `-D warnings` for `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc` (compile only) |
| `./scripts/linux-vm-check.sh arm64` at `6f2252f` (Ubuntu 24.04, rustc 1.100.1, clean `git archive`) | `check.sh: OK`: 186 unit + 34 integration tests (the macOS-only dmg, pkg and sandbox tests are not compiled there); `maca doctor` 7 passed, 2 warnings, 0 failures (prefix `bin` not on `PATH`, and `patchelf` is not installed in that VM, so no bottle was installed there); packaged `maca-aarch64-unknown-linux-gnu.tar.gz` |
| Full `./check.sh` on the Rust 1.100.1 and TUI console tree (macOS arm64, rustc 1.100.1) | exit 0: fmt, clippy `-D warnings`, 189 unit + 39 integration tests, `cargo deny` (advisories, bans, licenses, sources ok), release build, `maca doctor` (10 passed, 1 warning, 0 failures). The warning is that the real prefix `bin` is not on `PATH` |
| `./scripts/cross-check.sh` on that same tree | exit 0: clippy `-D warnings` for `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc` (compile only) |
| Full `./check.sh` on the auto-update tree (macOS arm64, rustc 1.100.1) | exit 0: fmt, clippy `-D warnings`, 193 unit + 40 integration tests, `cargo deny` (advisories, bans, licenses, sources ok), release build, `maca doctor` (10 passed, 1 warning, 0 failures; reports `auto-update: off`). The warning is that the real prefix `bin` is not on `PATH`. `./scripts/cross-check.sh` was not run for this change |

The per-milestone commits (`25fd033`, `157b459`, `a2dd52b`, `241bd3b`,
`d12b157`) each ran their own tests and `clippy -D warnings` before commit.
`cargo deny` also found newly published advisories and yanked crates
(`url`, `serde_json`, `serde`, `pin-project-lite`) in the committed
`Cargo.lock`; they are updated in `315404a`.

The new end-to-end tests that cover this tranche are in
`tests/integration_tests.rs`: bottle text relocation, dmg and pkg casks with
`--link-apps` (macOS only), tap add/install/upgrade/remove and refusals,
confined and strict builds (macOS only, return early when `sandbox-exec` does not
work), and two prefixes with and without a shared cellar. Nothing in this
tranche has run on Linux or Windows beyond what the table above will record.

## Still open

Needs GitHub Actions (billing lock; no job has ever started):

- Any CI run and any Release run. The release matrix, the `SHA256SUMS` job,
  `windows-live`, `smoke.yml` and `scripts/package-release.ps1` are written,
  statically checked at most, and never executed. The runner labels
  `ubuntu-24.04-arm` and `macos-15-intel` were confirmed by web search, not by
  a run.
- `cargo deny check` on a runner (it only runs locally when installed).
- Publishing a tag that carries the new archives, including the Windows
  `.zip`.

Needs hardware or a run that has not happened:

- Windows installer execution and Windows self-update (the `.zip` extraction
  and rename-based replacement are unit-tested on macOS only).
- The new release legs: Linux arm64 and Intel macOS built by the workflow
  rather than locally, and the Windows asset.
- The nightly smoke job against live catalogs.
- Self-update on Intel macOS and on Linux beyond what was exercised before
  (arm64 macOS and Linux against a real prerelease).

Not started:

- `maca services` (launchd and systemd integration). A documented non-goal
  before 1.0, because it cannot be verified here.

Known limits of what was delivered (also in the README's Limits):

- `sandbox-exec` is deprecated by Apple and macOS only.
- dmg and pkg casks are macOS only. A licence agreement is refused and
  installer scripts never run. Real-cask results are in
  [2026-12-09-live-testing.md](2026-12-09-live-testing.md).
- The tap parser reads a subset of the formula DSL. A
  `https://ghcr.io/v2/...` bottle root is fetched as an OCI blob; any other
  `ghcr.io` root still yields no bottle.
- Pins and groups are per data dir, so a pin applies across prefixes by name.

## Decisions

The choices below are read from the code and the work order; the stated
reasons are inferences and the owner can correct them.

- Taps are a sixth `BackendKind` that reuses the brew bottle pipeline rather
  than a new install path. The cost is one more arm at each dispatch site;
  introducing a shared backend trait is still deferred.
- A tap formula is addressed with three parts (`owner/repo/formula`) so it is
  never mistaken for a GitHub `owner/repo`; its ledger name is
  `owner--repo--formula`, matching the GitHub and Aqua convention.
- The sandbox default is `confined`, not `strict`: builds that fetch
  dependencies keep working. `strict` refuses what it cannot enforce instead of
  quietly running unconfined; `confined` warns and falls back.
- `--link-apps` is opt-in and never targets `/Applications`.
- Package installers are never run: pkg casks keep their payload only.
- The ledger stays one file, scoped by prefix per record, instead of one
  ledger per prefix, so existing ledgers load unchanged.
- Services are deferred past 1.0 (non-goal).
- Release workflows were written even though they cannot run yet; the docs
  keep saying "written, unrun" until a runner has executed them.
