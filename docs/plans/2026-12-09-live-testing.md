# Live cask and tap installs (2026-12-09)

Throwaway data dirs only. Nothing here used `~/.maca`. Licence agreements
were not accepted. Package installer scripts were not run. Nothing was
linked into `/Applications`.

Host: Apple Silicon, `sw_vers` ProductVersion 27.3 (codename `golden_gate`
in maca).

## First pass (06:24, prefix gone)

Log: `.work/live/run1.log`. Prefix was `/tmp/maca-live.4YSl2e`, which is
gone, so the kegs cannot be re-checked. Every `exit=` line in that log is
empty: the script did not record the process status. Treat these as the
script's stdout, not as exit codes. The binary predates `2a61a27` and
`bd42fa9`.

| Cask | What the log says landed |
| --- | --- |
| mister-plimsoll 1.1.10 (dmg) | keg, app link `Mister Plimsoll.app` |
| grandperspective 3.8.2 (dmg) | keg, app link `GrandPerspective.app` |
| pika 2.1.1 (dmg) | keg, app link `Pika.app` |
| capsomnia 4.3.6 (pkg) | keg, app link `Capsomnia.app` |
| outset 4.2.0.21973 (pkg) | keg, no app link line |
| proxybridge 4.3.0,4.3.0_Macos (pkg) | keg, no app link line |
| flycut 1.9.6 (zip) | keg, no app link line |
| mater 3.0.3 (zip) | keg, no app link line |
| ccmenu 15.0 (zip) | keg, no app link line |

Not attempted in that pass: a font cask, a GHCR tap formula, and a plain
bottle (`jq`).

## Second pass (debug binary from current `main`)

Prefix: `/tmp/maca-live.0eYwRP` (`MACA_HOME`, `MACA_PREFIX`, and
`MACA_APPS_DIR` all under that directory). Log: `.work/live/run2.log`.

`maca install --cask <token>` with no `--backend` first went to winget
(`winget id 'cask:…' is not in Publisher.Package form`, exit 1, rolled
back) for the font, the dmg, the pkg and the zip. `can_install` only
looked up a formula, so a `cask:` spec missed and auto fell through.
After `cask_token` makes `can_install` true, the same four commands
exited 0. `jq` and the tap formula were installed before that fix and
were still present afterwards.

| Command | Exit | What landed |
| --- | --- | --- |
| `maca install --backend brew jq` | 0 | keg `jq/1.8.2` and `oniguruma/6.9.10`; `prefix/bin/jq` runs `jq-1.8.2` |
| `maca install --backend tap shivammathur/php/bison@2.7` | 0 | keg `shivammathur--php--bison@2.7/2.7.1_1` (GHCR root `https://ghcr.io/v2/shivammathur/php`, host bottle `arm64_golden_gate`); `prefix/bin/bison` is a Mach-O arm64 executable and prints `bison (GNU Bison) 2.7.12-4996`; `yacc` linked |
| `maca install --cask font-google-sans-code` | 0 after the routing fix (1 before it) | keg `7.001`; both declared `.ttf` files linked under `prefix/share/fonts` and `file` reports TrueType (`GoogleSansCode[MONO,wght].ttf` 268264 bytes, italic 284556). Not written to `~/Library/Fonts` |
| `maca install --cask --link-apps mister-plimsoll` | 0 after the routing fix (1 before it) | keg `1.1.10`; `MACA_APPS_DIR/Mister Plimsoll.app` → the keg `.app` |
| `maca install --cask outset` | 0 after the routing fix (1 before it) | keg `4.2.0.21973`; payload tree `payload/Outset-4.2.0.21973/Outset.app`. No `--link-apps`, so no apps-dir link. Installer scripts not run |
| `maca install --cask flycut` | 0 after the routing fix (1 before it) | keg `1.9.6` contains `Flycut.app`. No `--link-apps`, so no apps-dir link |

Not attempted: accepting a disk-image licence, running pkg scripts, linking
into `/Applications`, the other candidates in `.work/live/picked.json`, an
Intel host (variation fallback is unit-tested only), and anything on
Windows or Linux in this pass.
