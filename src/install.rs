//! Download, verify and extract helpers shared by all backends.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::config;
use crate::{Error, Result};

/// SHA-256 hex of in-memory bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

/// Verify bytes against an expected hex digest (case-insensitive).
pub fn verify_sha256(name: &str, bytes: &[u8], expected: Option<&str>) -> Result<()> {
    if let Some(expected) = expected {
        let actual = sha256_hex(bytes);
        if actual.eq_ignore_ascii_case(expected.trim()) {
            Ok(())
        } else {
            Err(Error::Checksum {
                name: name.to_string(),
                expected: expected.to_string(),
                actual,
            })
        }
    } else {
        Ok(())
    }
}

/// Digest for `asset` from a checksum file.
///
/// Accepts `hex  filename`, `hex *filename`, or a file whose only line is the hex.
pub fn sha256_from_sums(text: &str, asset: &str) -> Option<String> {
    let want = std::path::Path::new(asset)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(asset);
    let mut lone = None;
    let mut lines = 0usize;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        lines += 1;
        let mut parts = line.split_whitespace();
        let Some(hex) = parts.next() else {
            continue;
        };
        if !is_sha256_hex(hex) {
            continue;
        }
        match parts.next() {
            Some(name) => {
                let name = name.trim_start_matches('*');
                let base = std::path::Path::new(name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(name);
                if base == want || name == asset {
                    return Some(hex.to_ascii_lowercase());
                }
            }
            None => lone = Some(hex.to_ascii_lowercase()),
        }
    }
    if lines == 1 { lone } else { None }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Download a URL into memory (artifacts are typically < 200 MiB).
pub async fn download(url: &str) -> Result<Vec<u8>> {
    download_with_bearer(url, None).await
}

/// Total timeout for small catalog/API requests made through `http_client`.
const HTTP_TIMEOUT_SECS: u64 = 20;
/// Downloads have no total limit (bottles can be hundreds of MiB); they fail
/// when the connection cannot be made or stalls for this long between reads.
const CONNECT_TIMEOUT_SECS: u64 = 20;
const READ_IDLE_TIMEOUT_SECS: u64 = 60;

pub async fn download_with_bearer(url: &str, bearer: Option<&str>) -> Result<Vec<u8>> {
    download_request(url, bearer, None).await
}

/// Like [`download_with_bearer`], with an `Accept` header. GHCR serves an
/// image index only when the client asks for the OCI index media type.
pub async fn download_with_accept(
    url: &str,
    bearer: Option<&str>,
    accept: &str,
) -> Result<Vec<u8>> {
    download_request(url, bearer, Some(accept)).await
}

async fn download_request(
    url: &str,
    bearer: Option<&str>,
    accept: Option<&str>,
) -> Result<Vec<u8>> {
    let client = reqwest::Client::builder()
        .user_agent(format!("maca/{}", crate::VERSION))
        .connect_timeout(std::time::Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .read_timeout(std::time::Duration::from_secs(READ_IDLE_TIMEOUT_SECS))
        .build()
        .map_err(|e| Error::Network(e.to_string()))?;
    let mut req = client.get(url);
    if let Some(tok) = bearer {
        req = req.bearer_auth(tok);
    }
    if let Some(accept) = accept {
        req = req.header(reqwest::header::ACCEPT, accept);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| Error::Network(format!("GET {url}: {e}")))?;
    if !resp.status().is_success() {
        return Err(Error::Network(format!(
            "GET {url} -> HTTP {}",
            resp.status().as_u16()
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| Error::Network(e.to_string()))?;
    Ok(bytes.to_vec())
}

/// True when a [`download`] error message is an HTTP 404. Matches the exact
/// `GET {url} -> HTTP {status}` suffix, so a URL that merely contains "404"
/// does not count.
pub fn is_http_404(message: &str) -> bool {
    message.ends_with("-> HTTP 404")
}

/// True when `s` is safe to use as a single path component (a package name,
/// version or executable name): exactly one normal component, no separators,
/// no control characters. Rejects ``, `.`, `..`, `a/b`, `/abs` and `C:\x`.
pub fn valid_component(s: &str) -> bool {
    if s.is_empty() || s.contains(['/', '\\']) || s.chars().any(|c| c.is_control()) {
        return false;
    }
    let mut comps = Path::new(s).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(std::path::Component::Normal(c)), None) if c == std::ffi::OsStr::new(s)
    )
}

fn require_component(what: &str, s: &str) -> Result<()> {
    if valid_component(s) {
        Ok(())
    } else {
        Err(Error::Unsupported(format!(
            "{what} {s:?} is not a valid path component"
        )))
    }
}

/// Write `bytes` to `path` through a temp file in the same directory plus a
/// rename, so a crash mid-write never leaves a truncated state file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let tmp = dir.join(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A private staging directory under `<prefix>/cellar`, unique per call so
/// concurrent installs never share or delete each other's work. Removed on
/// drop; the name matches the `.tmp-*` sweep in `maca clean`.
struct Staging(PathBuf);

impl Staging {
    fn new(cellar_root: &Path, name: &str, version: &str) -> Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = cellar_root.join(format!(
            ".tmp-{name}-{version}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unpack_tar_gz(name: &str, bytes: &[u8], into: &Path) -> Result<()> {
    let gz = flate2::read::GzDecoder::new(bytes);
    let mut tar = tar::Archive::new(gz);
    tar.unpack(into)
        .map_err(|e| Error::Other(anyhow::anyhow!("untarring {name}: {e}")))
}

/// Extract a `.tar.gz` bottle archive into `<prefix>/cellar/<name>/<version>/`.
/// Returns the cellar path. The keg appears at its final path only after a
/// complete unpack (staged, then renamed), so an existing keg is always whole.
pub fn extract_bottle(
    name: &str,
    version: &str,
    bytes: &[u8],
    cellar_root: &Path,
) -> Result<PathBuf> {
    extract_bottle_named(name, name, version, bytes, cellar_root)
}

/// Like [`extract_bottle`] for a bottle whose archive directory
/// (`<archive_name>/<version>/...`) is not the name the package is recorded
/// under: a tap formula `owner--repo--tool` ships a `tool/<version>/` tree.
pub fn extract_bottle_named(
    name: &str,
    archive_name: &str,
    version: &str,
    bytes: &[u8],
    cellar_root: &Path,
) -> Result<PathBuf> {
    require_component("package name", name)?;
    require_component("package name", archive_name)?;
    require_component("version", version)?;
    let dest = cellar_root.join(name).join(version);
    if dest.exists() {
        return Ok(dest);
    }
    // Bottle layout is `<name>/<version>/...` inside the archive.
    let staging = Staging::new(cellar_root, name, version)?;
    unpack_tar_gz(name, bytes, &staging.0)?;
    let staged = staging.0.join(archive_name).join(version);
    if !staged.is_dir() {
        return Err(Error::Other(anyhow::anyhow!(
            "bottle for {name} did not contain {archive_name}/{version} at expected path"
        )));
    }
    move_into_place(name, &staged, &dest)
}

/// Build a keg for `name` at `version` by letting `fill(work, keg)` populate
/// `keg`; `work` is scratch space for the image or archive being unpacked.
/// Staged and renamed like [`extract_bottle`], so a failed `fill` leaves
/// nothing behind and an existing keg is returned untouched.
pub fn extract_with(
    name: &str,
    version: &str,
    cellar_root: &Path,
    fill: impl FnOnce(&Path, &Path) -> Result<()>,
) -> Result<PathBuf> {
    require_component("package name", name)?;
    require_component("version", version)?;
    let dest = cellar_root.join(name).join(version);
    if dest.exists() {
        return Ok(dest);
    }
    let staging = Staging::new(cellar_root, name, version)?;
    let work = staging.0.join("work");
    let keg = staging.0.join("keg");
    fill(&work, &keg)?;
    move_into_place(name, &keg, &dest)
}

/// True when `path` is a macOS bundle directory (`.app`, `.framework`, …)
/// that must never be unwrapped when extracting a single-entry archive.
fn is_macos_bundle(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "app"
            | "framework"
            | "prefpane"
            | "qlgenerator"
            | "saver"
            | "plugin"
            | "bundle"
            | "xcframework"
            | "pkg"
            | "mpkg"
    )
}

/// Choose the directory inside `staging` to move into the cellar keg: unwrap a
/// single leading directory (common for release archives), unless it is a
/// macOS bundle like `Foo.app` (which must remain a bundle inside the keg).
/// macOS Finder metadata (`__MACOSX`, `.DS_Store`) is ignored when counting
/// top-level entries.
fn pick_extracted_root(staging: &Path, kind: &str, name: &str) -> Result<PathBuf> {
    let mut visible: Vec<PathBuf> = std::fs::read_dir(staging)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            !matches!(
                p.file_name().and_then(|n| n.to_str()),
                Some("__MACOSX" | ".DS_Store")
            )
        })
        .collect();
    match (visible.pop(), visible.is_empty()) {
        (Some(only), true) if only.is_dir() && !only.is_symlink() && !is_macos_bundle(&only) => {
            Ok(only)
        }
        (None, _) => Err(Error::Other(anyhow::anyhow!("{kind} for {name} is empty"))),
        _ => Ok(staging.to_path_buf()),
    }
}

/// Extract an arbitrary `.tar.gz` into a fresh `<prefix>/cellar/<name>/<version>/`.
/// A single leading directory (common for release tarballs) is stripped unless
/// it is a macOS bundle (e.g. `Foo.app`).
/// Staged and renamed like [`extract_bottle`], which also keeps symlinks and
/// permissions exactly as unpacked.
pub fn extract_tar_gz_to_cellar(
    name: &str,
    version: &str,
    bytes: &[u8],
    cellar_root: &Path,
) -> Result<PathBuf> {
    require_component("package name", name)?;
    require_component("version", version)?;
    let dest = cellar_root.join(name).join(version);
    if dest.exists() {
        return Ok(dest);
    }
    let staging = Staging::new(cellar_root, name, version)?;
    unpack_tar_gz(name, bytes, &staging.0)?;
    let source = pick_extracted_root(&staging.0, "tarball", name)?;
    move_into_place(name, &source, &dest)
}

/// Extract a `.zip` into a fresh `<prefix>/cellar/<name>/<version>/`.
/// A single leading directory is stripped unless it is a macOS bundle,
/// matching [`extract_tar_gz_to_cellar`]. Entries (and symlinks) that escape
/// the archive (`..`, absolute paths) are refused and nothing is published.
pub fn extract_zip_to_cellar(
    name: &str,
    version: &str,
    bytes: &[u8],
    cellar_root: &Path,
) -> Result<PathBuf> {
    require_component("package name", name)?;
    require_component("version", version)?;
    let dest = cellar_root.join(name).join(version);
    if dest.exists() {
        return Ok(dest);
    }
    let staging = Staging::new(cellar_root, name, version)?;
    unpack_zip(name, bytes, &staging.0)?;
    let source = pick_extracted_root(&staging.0, "zip", name)?;
    move_into_place(name, &source, &dest)
}

/// True when a zip entry's raw name is absolute, has a drive prefix, or has a
/// `..` component. Newer `zip` releases quietly turn a leading `/` into a
/// relative path instead of refusing it; maca's rule is to refuse.
pub(crate) fn zip_name_is_unsafe(raw: &str) -> bool {
    raw.is_empty()
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.as_bytes().get(1) == Some(&b':')
        || raw.split(['/', '\\']).any(|c| c == "..")
}

/// True when a symlink at `entry_rel` pointing to `target` cannot escape the
/// archive root: `target` must be relative (not absolute or drive-prefixed)
/// and walking its components from `entry_rel.parent()` must never climb above
/// depth 0. By induction, no chain of such symlinks can escape the archive.
#[cfg_attr(not(unix), allow(dead_code))]
fn zip_symlink_target_safe(entry_rel: &Path, target: &str) -> bool {
    if target.is_empty()
        || target.contains('\0')
        || target.starts_with('/')
        || target.starts_with('\\')
        || target.as_bytes().get(1) == Some(&b':')
    {
        return false;
    }
    let mut depth: isize = entry_rel
        .parent()
        .map(|p| {
            p.components()
                .filter(|c| matches!(c, std::path::Component::Normal(_)))
                .count() as isize
        })
        .unwrap_or(0);
    for comp in Path::new(target).components() {
        match comp {
            std::path::Component::Normal(_) => depth += 1,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return false,
        }
    }
    true
}

/// Refuse to write through a symlink that already exists along `rel`'s parent
/// path inside `dest`.
fn ensure_no_symlink_ancestor(dest: &Path, rel: &Path, name: &str) -> Result<()> {
    let mut cur = dest.to_path_buf();
    let Some(parent) = rel.parent() else {
        return Ok(());
    };
    for comp in parent.components() {
        cur.push(comp);
        if cur
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(Error::Unsupported(format!(
                "zip entry {} in {name} traverses a symlink",
                rel.display()
            )));
        }
    }
    Ok(())
}

fn unpack_zip(name: &str, bytes: &[u8], dest: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| Error::Other(anyhow::anyhow!("zip for {name}: {e}")))?;
    if archive.is_empty() {
        return Err(Error::Other(anyhow::anyhow!("zip for {name} is empty")));
    }
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| Error::Other(anyhow::anyhow!("zip for {name}: {e}")))?;
        let raw = file.name().map(|n| n.into_owned()).unwrap_or_default();
        if zip_name_is_unsafe(&raw) {
            return Err(Error::Unsupported(format!(
                "zip entry {raw:?} in {name} is absolute or escapes the archive"
            )));
        }
        let Some(rel) = file.enclosed_name() else {
            return Err(Error::Unsupported(format!(
                "zip entry in {name} escapes the archive"
            )));
        };
        if rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::RootDir
            )
        }) {
            return Err(Error::Unsupported(format!(
                "zip entry {} escapes the archive",
                rel.display()
            )));
        }
        ensure_no_symlink_ancestor(dest, &rel, name)?;
        let out = dest.join(&rel);
        if file.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        if file.is_symlink() {
            use std::io::Read;
            const MAX_LINK_BYTES: u64 = 4096;
            let mut target_bytes = Vec::new();
            (&mut file)
                .take(MAX_LINK_BYTES + 1)
                .read_to_end(&mut target_bytes)?;
            if target_bytes.len() as u64 > MAX_LINK_BYTES {
                return Err(Error::Unsupported(format!(
                    "zip symlink {} in {name} exceeds {MAX_LINK_BYTES} bytes",
                    rel.display()
                )));
            }
            let target = String::from_utf8(target_bytes).map_err(|_| {
                Error::Unsupported(format!(
                    "zip symlink {} in {name} is not valid UTF-8",
                    rel.display()
                ))
            })?;
            if !zip_symlink_target_safe(&rel, &target) {
                return Err(Error::Unsupported(format!(
                    "zip symlink {} -> {target:?} in {name} escapes the archive",
                    rel.display()
                )));
            }
            if out.symlink_metadata().is_ok() {
                let _ = std::fs::remove_file(&out);
            }
            std::os::unix::fs::symlink(&target, &out)?;
            continue;
        }
        let mut writer = std::fs::File::create(&out)?;
        std::io::copy(&mut file, &mut writer)?;
        #[cfg(unix)]
        if let Some(mode) = file.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            // Permission bits only: a setuid/setgid/sticky bit from an
            // archive is never honoured.
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

/// Rename a fully staged keg to its final path. If the rename fails because
/// another task installing the same keg (two packages sharing a dependency)
/// got there first, its complete keg is used and this copy is dropped.
fn move_into_place(name: &str, staged: &Path, dest: &Path) -> Result<PathBuf> {
    // `cellar/<name>/` is created only now, so a failed unpack leaves no
    // empty package directory behind.
    let parent = dest.parent();
    if let Some(parent) = parent {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(staged, dest) {
        Ok(()) => Ok(dest.to_path_buf()),
        Err(_) if dest.is_dir() => Ok(dest.to_path_buf()),
        Err(e) => {
            if let Some(parent) = parent {
                // Removes it only when empty.
                let _ = std::fs::remove_dir(parent);
            }
            Err(Error::Other(anyhow::anyhow!(
                "moving {name} into place: {e}"
            )))
        }
    }
}

/// Make `link` a symlink to `target`, tolerating a concurrent task that just
/// created the same link.
#[cfg(not(windows))]
fn symlink_or_same(target: &Path, link: &Path) -> Result<()> {
    match std::os::unix::fs::symlink(target, link) {
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && std::fs::read_link(link).is_ok_and(|t| t == target) =>
        {
            Ok(())
        }
        other => Ok(other?),
    }
}

/// Put a symlink at `link` pointing to `target` without destroying anything
/// maca does not own. An existing entry is replaced only when it is a symlink
/// that is dangling or points inside `own_root` (this package's own
/// `cellar/<name>` directory, so reinstalls and upgrades relink cleanly).
/// Anything else (another package's link, a user's file) is left alone and
/// `Ok(false)` is returned.
#[cfg(not(windows))]
fn place_link(target: &Path, link: &Path, own_root: &Path) -> Result<bool> {
    if let Ok(meta) = link.symlink_metadata() {
        let replaceable = meta.file_type().is_symlink()
            && match std::fs::read_link(link) {
                Ok(existing) => existing.starts_with(own_root) || !link.exists(),
                Err(_) => false,
            };
        if !replaceable {
            eprintln!(
                "maca: not linking {}: it already exists and belongs to something else",
                link.display()
            );
            return Ok(false);
        }
        match std::fs::remove_file(link) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    symlink_or_same(target, link)?;
    Ok(true)
}

/// Windows has no unprivileged symlinks, so entries are copies. A copy
/// carries no record of which package made it, so on Windows an existing
/// entry is replaced; see the README's platform notes.
#[cfg(windows)]
fn place_link(target: &Path, link: &Path, _own_root: &Path) -> Result<bool> {
    if link.exists() {
        let _ = std::fs::remove_file(link);
    }
    std::fs::copy(target, link)?;
    Ok(true)
}

/// Windows: true when `copy` is a regular file with the same bytes as
/// `original`, i.e. the copy maca made of it.
#[cfg(windows)]
pub(crate) fn is_copy_of(copy: &Path, original: &Path) -> bool {
    match (std::fs::metadata(copy), std::fs::metadata(original)) {
        (Ok(a), Ok(b)) if a.is_file() && b.is_file() && a.len() == b.len() => {
            matches!((std::fs::read(copy), std::fs::read(original)), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

/// `cellar/<name>` for a keg at `cellar/<name>/<version>`.
fn own_root(keg: &Path) -> &Path {
    keg.parent().unwrap_or(keg)
}

/// Create `<prefix>/opt/<name>` → `<cellar>/<name>/<version>` (Homebrew layout).
pub fn link_opt(name: &str, version: &str, cellar: &Path, prefix: &Path) -> Result<PathBuf> {
    if name.contains('/') || name.is_empty() {
        return Ok(cellar.to_path_buf());
    }
    let opt_dir = prefix.join("opt");
    std::fs::create_dir_all(&opt_dir)?;
    let link = opt_dir.join(name);
    if link.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&link);
    }
    // Target is the cellar keg path (not the generic `cellar/<name>/<version>`
    // reconstruction) so callers can pass the real extracted path.
    #[cfg(windows)]
    {
        // Windows: create a directory junction is overkill; copy is wrong for
        // a symlink. Use a directory symlink when possible.
        let _ = std::os::windows::fs::symlink_dir(cellar, &link);
    }
    #[cfg(not(windows))]
    {
        symlink_or_same(cellar, &link)?;
    }
    let _ = version;
    Ok(link)
}

/// Symlink `<cellar>/bin/<exe>` (and any discovered binaries or sbin entries)
/// into `<prefix>/bin/<exe>`. On Windows, copy instead (symlinks need privileges).
pub fn link_bins(cellar: &Path, executables: &[String], prefix: &Path) -> Result<Vec<PathBuf>> {
    config::ensure_dirs(prefix)?;
    let bin_dir = config::bin_dir(prefix);
    let mut targets: Vec<(PathBuf, String)> = Vec::new();

    if executables.is_empty() {
        let bin = cellar.join("bin");
        if bin.exists() {
            for name in discover_binaries(&bin) {
                targets.push((bin.join(&name), name));
            }
        }
    } else {
        for exe in executables {
            if exe.contains('/') || exe.contains('\\') || exe.is_empty() {
                continue;
            }
            let target = cellar.join("bin").join(exe);
            if target.exists() {
                targets.push((target, exe.clone()));
            }
        }
    }

    // Also check sbin if present
    let sbin = cellar.join("sbin");
    if sbin.exists() {
        for name in discover_binaries(&sbin) {
            if !targets.iter().any(|(_, n)| n == &name) {
                targets.push((sbin.join(&name), name));
            }
        }
    }

    let mut linked = Vec::new();
    for (target, exe) in targets {
        let link = bin_dir.join(&exe);
        if place_link(&target, &link, own_root(cellar))? {
            linked.push(link);
        }
    }
    Ok(linked)
}

/// Fallback for release archives that keep their executables at the keg
/// root (after the single top directory is stripped) instead of in `bin/`.
/// Links every executable regular file found there; returns nothing when
/// there is none. Link-safety rules are those of `place_link`.
pub fn link_root_executables(cellar: &Path, prefix: &Path) -> Result<Vec<PathBuf>> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(cellar) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if name.starts_with('.') || name.contains('/') || name.contains('\\') {
                continue;
            }
            // `metadata` follows symlinks, so a link to a directory is not a file.
            let Ok(meta) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if meta.is_file() && is_executable_file(&name, &meta) {
                names.push(name);
            }
        }
    }
    names.sort();
    config::ensure_dirs(prefix)?;
    let bin_dir = config::bin_dir(prefix);
    let mut linked = Vec::new();
    for name in names {
        let link = bin_dir.join(&name);
        if place_link(&cellar.join(&name), &link, own_root(cellar))? {
            linked.push(link);
        }
    }
    Ok(linked)
}

#[cfg(unix)]
fn is_executable_file(_name: &str, meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable_file(name: &str, _meta: &std::fs::Metadata) -> bool {
    name.to_ascii_lowercase().ends_with(".exe")
}

fn discover_binaries(dir: &Path) -> Vec<String> {
    let mut exes = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(ft) = entry.file_type()
                && (ft.is_file() || ft.is_symlink())
                && let Some(name) = entry.file_name().to_str()
                && !name.starts_with('.')
            {
                exes.push(name.to_string());
            }
        }
    }
    exes.sort();
    exes
}

/// Recursively symlink documentation and share assets (`man`, `info`, completions)
/// from `<cellar>/share` into `<prefix>/share`.
pub fn link_share(cellar: &Path, prefix: &Path) -> Result<Vec<PathBuf>> {
    let cellar_share = cellar.join("share");
    if !cellar_share.exists() {
        return Ok(vec![]);
    }
    let prefix_share = prefix.join("share");
    let mut linked = Vec::new();
    let mut stack = vec![cellar_share.clone()];

    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let ft = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if ft.is_dir() {
                stack.push(path);
                continue;
            }
            if let Ok(rel) = path.strip_prefix(&cellar_share) {
                let dest = prefix_share.join(rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                if place_link(&path, &dest, own_root(cellar))? {
                    linked.push(dest);
                }
            }
        }
    }
    Ok(linked)
}

/// Windows: share entries are copies, so remove each `<prefix>/share/<rel>`
/// that is still an exact copy of `<cellar>/share/<rel>`.
#[cfg(windows)]
pub fn unlink_share(cellar: &Path, prefix: &Path) -> Result<usize> {
    let cellar_share = cellar.join("share");
    let prefix_share = prefix.join("share");
    let mut count = 0;
    let mut stack = vec![cellar_share.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(rel) = path.strip_prefix(&cellar_share) {
                let dest = prefix_share.join(rel);
                if is_copy_of(&dest, &path) && std::fs::remove_file(&dest).is_ok() {
                    count += 1;
                    let mut parent = dest.parent();
                    while let Some(p) = parent.filter(|p| *p != prefix_share) {
                        if std::fs::remove_dir(p).is_err() {
                            break;
                        }
                        parent = p.parent();
                    }
                }
            }
        }
    }
    Ok(count)
}

/// Remove symlinks under `<prefix>/share` that point into `<cellar>`.
#[cfg(not(windows))]
pub fn unlink_share(cellar: &Path, prefix: &Path) -> Result<usize> {
    let prefix_share = prefix.join("share");
    if !prefix_share.exists() {
        return Ok(0);
    }
    let mut count = 0;
    let mut stack = vec![prefix_share.clone()];
    let mut dirs_to_prune = Vec::new();

    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let ft = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if ft.is_dir() {
                dirs_to_prune.push(path.clone());
                stack.push(path);
                continue;
            }
            if let Ok(target) = std::fs::read_link(&path)
                && target.starts_with(cellar)
            {
                let _ = std::fs::remove_file(&path);
                count += 1;
            }
        }
    }

    // Prune empty directories in reverse traversal order
    dirs_to_prune.reverse();
    for dir in dirs_to_prune {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(count)
}

/// Put each cask font under `<keg>/share/fonts/<file name>` so [`link_share`]
/// publishes it inside the prefix and [`unlink_share`] removes it.
///
/// A font that already lives at that path is left as it is. Other fonts are
/// a relative symlink on Unix and a copy on Windows. Paths that climb out of
/// the keg are skipped.
pub fn stage_font_files(keg: &Path, relative: &[String]) -> Result<usize> {
    let dest_dir = keg.join("share").join("fonts");
    let mut staged = 0;
    for rel in relative {
        if rel.is_empty()
            || rel.contains("..")
            || rel.starts_with('/')
            || rel.starts_with('\\')
            || rel.contains('\\')
        {
            continue;
        }
        let src = keg.join(rel);
        if !src.is_file() {
            eprintln!(
                "maca: warning: cask font {} is not in the archive",
                src.display()
            );
            continue;
        }
        let Some(name) = src.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !valid_component(name) {
            continue;
        }
        std::fs::create_dir_all(&dest_dir)?;
        let dest = dest_dir.join(name);
        if dest.exists() {
            continue;
        }
        stage_one_font(&dest_dir, &src, &dest)?;
        staged += 1;
    }
    Ok(staged)
}

fn stage_one_font(dest_dir: &Path, src: &Path, dest: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let target = path_from(dest_dir, src);
        std::os::unix::fs::symlink(&target, dest)?;
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = dest_dir;
        std::fs::copy(src, dest)?;
        Ok(())
    }
}

/// `target` as a path relative to `base_dir`, for a symlink stored in that
/// directory.
#[cfg(unix)]
fn path_from(base_dir: &Path, target: &Path) -> PathBuf {
    let base: Vec<_> = base_dir.components().collect();
    let tgt: Vec<_> = target.components().collect();
    let mut shared = 0;
    while shared < base.len() && shared < tgt.len() && base[shared] == tgt[shared] {
        shared += 1;
    }
    let mut out = PathBuf::new();
    for _ in shared..base.len() {
        out.push("..");
    }
    for c in &tgt[shared..] {
        out.push(c.as_os_str());
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Create `<prefix>/bin` symlink for a single-binary custom install.
pub fn link_single_binary(binary: &Path, name: &str, prefix: &Path) -> Result<PathBuf> {
    config::ensure_dirs(prefix)?;
    let bin_dir = config::bin_dir(prefix);
    require_component("binary name", name)?;
    let link = bin_dir.join(name);
    let keg = binary.parent().unwrap_or(binary);
    if !place_link(binary, &link, own_root(keg))? {
        return Err(Error::Other(anyhow::anyhow!(
            "{} already exists and is not owned by {name}",
            link.display()
        )));
    }
    Ok(link)
}

/// The `.app` bundles in a keg: at its top level (zip, tar and disk-image
/// casks), directly under `payload/<component>/` (packages whose
/// `install-location` is `/Applications`), and under
/// `payload/<component>/Applications` (packages targeting `/`).
pub fn keg_apps(keg: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![keg.to_path_buf()];
    if let Ok(components) = std::fs::read_dir(keg.join("payload")) {
        for c in components.flatten() {
            let p = c.path();
            dirs.push(p.clone());
            dirs.push(p.join("Applications"));
        }
    }
    let mut apps = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_app = path.extension().is_some_and(|e| e == "app");
            if is_app && entry.file_type().is_ok_and(|t| t.is_dir()) {
                apps.push(path);
            }
        }
    }
    apps.sort();
    apps.dedup();
    apps
}

/// Link each `.app` in `keg` into `apps_dir`. An entry that is not a link
/// into this package's cellar directory is left alone and reported.
pub fn link_apps(keg: &Path, apps_dir: &Path) -> Result<Vec<PathBuf>> {
    let apps = keg_apps(keg);
    if apps.is_empty() {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(apps_dir)?;
    let mut linked = Vec::new();
    for app in apps {
        let Some(name) = app.file_name() else {
            continue;
        };
        let link = apps_dir.join(name);
        if place_link(&app, &link, own_root(keg))? {
            linked.push(link);
        }
    }
    Ok(linked)
}

/// True when `apps_dir` holds a link into `package_dir` (`cellar/<name>`),
/// i.e. an earlier version of this package was linked there.
pub fn has_app_links_into(apps_dir: &Path, package_dir: &Path) -> bool {
    std::fs::read_dir(apps_dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.file_type().is_ok_and(|t| t.is_symlink())
                && std::fs::read_link(e.path()).is_ok_and(|t| t.starts_with(package_dir))
        })
    })
}

/// Remove the links in `apps_dir` that point into `keg`. Anything else is
/// left alone.
pub fn unlink_apps(apps_dir: &Path, keg: &Path) {
    let Ok(entries) = std::fs::read_dir(apps_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_symlink())
            && std::fs::read_link(&path).is_ok_and(|t| t.starts_with(keg))
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(format!("maca/{}", crate::VERSION))
        .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
        .build()
        .map_err(|e| Error::Network(e.to_string()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn http_404_matches_only_the_status_suffix() {
        assert!(is_http_404("GET https://x/y -> HTTP 404"));
        assert!(!is_http_404(
            "GET https://api.github.com/repos/x/r404/releases/latest -> HTTP 500"
        ));
        assert!(!is_http_404("GET https://x/r404: connection refused"));
    }

    use super::*;

    #[test]
    fn sha256_matches_abc() {
        // Known vector: sha256("abc").
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn verify_rejects_mismatch() {
        let err = verify_sha256("x", b"abc", Some("deadbeef")).unwrap_err();
        assert!(err.to_string().contains("checksum mismatch"));
    }

    #[test]
    fn link_bins_rejects_traversal() {
        let temp = std::env::temp_dir().join(format!("maca-test-trav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let prefix = temp.join("prefix");
        let cellar = config::cellar_dir(&prefix).join("pkg/1.0");
        std::fs::create_dir_all(cellar.join("bin/a")).unwrap();
        std::fs::write(cellar.join("bin/real"), b"x").unwrap();
        std::fs::write(cellar.join("evil"), b"x").unwrap(); // target of ../evil
        std::fs::write(cellar.join("bin/a/b"), b"x").unwrap();
        let exes = [
            "../evil".to_string(),
            "a/b".into(),
            String::new(),
            "real".into(),
        ];
        let linked = link_bins(&cellar, &exes, &prefix).unwrap();
        assert_eq!(linked, vec![config::bin_dir(&prefix).join("real")]);
        assert!(!config::bin_dir(&prefix).join("evil").exists());
        assert!(!config::bin_dir(&prefix).join("b").exists());
        assert!(!prefix.join("evil").exists());
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn link_bins_fallback_discovers_unlisted_binaries() {
        let temp = std::env::temp_dir().join(format!("maca-test-bins-{}", std::process::id()));
        let cellar = temp.join("cellar/pkg/1.0.0");
        let prefix = temp.join("prefix");
        let bin_dir = cellar.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(bin_dir.join("cmd_a"), b"echo a").unwrap();
        std::fs::write(bin_dir.join("cmd_b"), b"echo b").unwrap();

        let linked = link_bins(&cellar, &[], &prefix).unwrap();
        assert_eq!(linked.len(), 2);
        assert!(prefix.join("bin/cmd_a").exists());
        assert!(prefix.join("bin/cmd_b").exists());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn share_linking_and_unlinking_roundtrip() {
        let temp = std::env::temp_dir().join(format!("maca-test-share-{}", std::process::id()));
        let cellar = temp.join("cellar/pkg/1.0.0");
        let prefix = temp.join("prefix");
        let man_dir = cellar.join("share/man/man1");
        std::fs::create_dir_all(&man_dir).unwrap();
        std::fs::write(man_dir.join("foo.1"), b"man foo").unwrap();

        let linked = link_share(&cellar, &prefix).unwrap();
        assert_eq!(linked.len(), 1);
        assert!(prefix.join("share/man/man1/foo.1").exists());

        let unlinked = unlink_share(&cellar, &prefix).unwrap();
        assert_eq!(unlinked, 1);
        assert!(!prefix.join("share/man/man1/foo.1").exists());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn staged_fonts_link_into_the_prefix_and_unlink() {
        let temp = std::env::temp_dir().join(format!("maca-test-font-{}", std::process::id()));
        let cellar = temp.join("cellar/pkg/1.0.0");
        let prefix = temp.join("prefix");
        std::fs::create_dir_all(&cellar).unwrap();
        std::fs::write(cellar.join("Inter.ttf"), b"font-a").unwrap();
        std::fs::create_dir_all(cellar.join("nested")).unwrap();
        std::fs::write(cellar.join("nested/Already.otf"), b"font-b").unwrap();
        std::fs::write(cellar.join("nope"), b"x").unwrap();

        let staged = stage_font_files(
            &cellar,
            &[
                "Inter.ttf".into(),
                "nested/Already.otf".into(),
                "../nope".into(),
                "missing.ttf".into(),
            ],
        )
        .unwrap();
        assert_eq!(staged, 2);
        assert!(cellar.join("share/fonts/Inter.ttf").exists());
        assert!(cellar.join("share/fonts/Already.otf").exists());
        assert!(!prefix.join("share/fonts/nope").exists());

        let linked = link_share(&cellar, &prefix).unwrap();
        assert!(linked.iter().any(|p| p.ends_with("Inter.ttf")));
        assert!(prefix.join("share/fonts/Inter.ttf").exists());
        assert!(prefix.join("share/fonts/Already.otf").exists());

        let unlinked = unlink_share(&cellar, &prefix).unwrap();
        assert!(unlinked >= 2);
        assert!(!prefix.join("share/fonts/Inter.ttf").exists());
        assert!(!prefix.join("share/fonts/Already.otf").exists());

        let _ = std::fs::remove_dir_all(&temp);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("maca-ut-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Build a tar.gz from `(path, contents)` files and `(path, target)` symlinks.
    fn tar_gz(files: &[(&str, &[u8])], links: &[(&str, &str)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        for (path, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            tar.append_data(&mut h, path, *data).unwrap();
        }
        for (path, target) in links {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_mode(0o777);
            tar.append_link(&mut h, path, target).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn valid_component_rejects_traversal() {
        for ok in ["jq", "1.8.2", "1.2.3+build", "v1.0_1", "node@20"] {
            assert!(valid_component(ok), "{ok} should be accepted");
        }
        for bad in [
            "", ".", "..", "../evil", "a/b", "/abs", "a\\b", "x\n", "a\0b",
        ] {
            assert!(!valid_component(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn extraction_refuses_traversing_names() {
        let prefix = temp("trav");
        let bytes = tar_gz(&[("pkg/bin/tool", b"x")], &[]);
        assert!(
            extract_tar_gz_to_cellar("../evil", "1.0", &bytes, &config::cellar_dir(&prefix))
                .is_err()
        );
        assert!(
            extract_tar_gz_to_cellar("ok", "../../evil", &bytes, &config::cellar_dir(&prefix))
                .is_err()
        );
        assert!(extract_bottle("a/b", "1.0", &bytes, &config::cellar_dir(&prefix)).is_err());
        assert!(!prefix.parent().unwrap().join("evil").exists());
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[cfg(unix)]
    #[test]
    fn tarball_symlinks_survive_and_single_top_dir_is_stripped() {
        let prefix = temp("symlink");
        let bytes = tar_gz(
            &[
                ("pkg-1.0/lib/libfoo.so.1", b"lib"),
                ("pkg-1.0/bin/tool", b"#!/bin/sh\n"),
            ],
            &[
                ("pkg-1.0/lib/libfoo.so", "libfoo.so.1"),
                ("pkg-1.0/dangling", "nowhere"),
            ],
        );
        let keg =
            extract_tar_gz_to_cellar("pkg", "1.0", &bytes, &config::cellar_dir(&prefix)).unwrap();
        assert!(keg.join("bin/tool").is_file());
        let link = keg.join("lib/libfoo.so");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            PathBuf::from("libfoo.so.1")
        );
        assert!(keg.join("dangling").symlink_metadata().is_ok());
        // No staging directory is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(config::cellar_dir(&prefix))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "staging dir leaked: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[test]
    fn failed_extraction_leaves_no_keg() {
        let prefix = temp("partial");
        // Truncated gzip stream: unpack fails part-way.
        let mut bytes = tar_gz(&[("pkg/bin/tool", &[7u8; 4096])], &[]);
        bytes.truncate(bytes.len() / 2);
        assert!(
            extract_tar_gz_to_cellar("pkg", "1.0", &bytes, &config::cellar_dir(&prefix)).is_err()
        );
        assert!(!config::cellar_dir(&prefix).join("pkg/1.0").exists());
        // A bottle without the expected <name>/<version> layout also leaves nothing.
        let wrong = tar_gz(&[("other/9/bin/x", b"x")], &[]);
        assert!(extract_bottle("pkg", "1.0", &wrong, &config::cellar_dir(&prefix)).is_err());
        assert!(!config::cellar_dir(&prefix).join("pkg/1.0").exists());
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[cfg(unix)]
    #[test]
    fn links_never_clobber_foreign_files_or_other_packages() {
        let prefix = temp("clobber");
        let a = config::cellar_dir(&prefix).join("a/1.0");
        let b = config::cellar_dir(&prefix).join("b/1.0");
        for keg in [&a, &b] {
            std::fs::create_dir_all(keg.join("bin")).unwrap();
            std::fs::write(keg.join("bin/tool"), b"x").unwrap();
            std::fs::write(keg.join("bin/mine"), b"x").unwrap();
        }
        std::fs::create_dir_all(config::bin_dir(&prefix)).unwrap();
        let user_file = config::bin_dir(&prefix).join("mine");
        std::fs::write(&user_file, b"user data").unwrap();

        // A links `tool`; the user's regular file `mine` is left untouched.
        let linked = link_bins(&a, &[], &prefix).unwrap();
        assert_eq!(linked, vec![config::bin_dir(&prefix).join("tool")]);
        assert_eq!(std::fs::read(&user_file).unwrap(), b"user data");

        // B must not steal A's link.
        assert!(link_bins(&b, &[], &prefix).unwrap().is_empty());
        let tool = config::bin_dir(&prefix).join("tool");
        assert!(std::fs::read_link(&tool).unwrap().starts_with(&a));

        // A new version of A may replace A's own link.
        let a2 = config::cellar_dir(&prefix).join("a/2.0");
        std::fs::create_dir_all(a2.join("bin")).unwrap();
        std::fs::write(a2.join("bin/tool"), b"x").unwrap();
        assert_eq!(link_bins(&a2, &[], &prefix).unwrap().len(), 1);
        assert!(std::fs::read_link(&tool).unwrap().starts_with(&a2));
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() {
        let dir = temp("atomic");
        let path = dir.join("state.json");
        atomic_write(&path, b"one").unwrap();
        atomic_write(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_checksum_is_not_a_mismatch_but_wrong_one_is() {
        assert!(verify_sha256("x", b"abc", None).is_ok());
        assert!(verify_sha256("x", b"abc", Some(&sha256_hex(b"abc"))).is_ok());
        assert!(matches!(
            verify_sha256("x", b"abc", Some("00")),
            Err(Error::Checksum { .. })
        ));
    }

    #[test]
    fn zip_slip_leaves_nothing_outside_the_archive() {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            // The writer sanitizes `..`, so write a stand-in and patch it back.
            writer.start_file("ZZ/evil.txt", opts).unwrap();
            use std::io::Write;
            writer.write_all(b"nope").unwrap();
            writer.finish().unwrap();
        }
        let mut raw = cursor.into_inner();
        let mut at = 0;
        while let Some(pos) = raw[at..].windows(11).position(|w| w == b"ZZ/evil.txt") {
            raw[at + pos..at + pos + 11].copy_from_slice(b"../evil.txt");
            at += pos + 11;
        }
        assert!(raw.windows(11).any(|w| w == b"../evil.txt"));
        let cursor = std::io::Cursor::new(raw);
        let prefix = temp("zip-slip");
        let outside = prefix.join("evil.txt");
        let err = extract_zip_to_cellar(
            "pkg",
            "1.0.0",
            &cursor.into_inner(),
            &config::cellar_dir(&prefix),
        );
        assert!(err.is_err(), "zip-slip must fail");
        assert!(!outside.exists());
        assert!(!config::cellar_dir(&prefix).join("pkg/1.0.0").exists());
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[test]
    fn zip_names_that_are_absolute_or_climb_are_unsafe() {
        for bad in [
            "",
            "/etc/passwd",
            "\\evil",
            "C:/evil",
            "../evil",
            "a/../../evil",
            "a\\..\\evil",
        ] {
            assert!(zip_name_is_unsafe(bad), "{bad:?} should be unsafe");
        }
        for good in ["a", "a/b.txt", "dir/", "a..b/c", "..hidden/x"] {
            assert!(!zip_name_is_unsafe(good), "{good:?} should be safe");
        }
    }

    #[cfg(unix)]
    #[test]
    fn zip_never_honours_setuid_bits() {
        use std::os::unix::fs::PermissionsExt;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o4755);
            writer.start_file("pkg/bin/tool", opts).unwrap();
            use std::io::Write;
            writer.write_all(b"x").unwrap();
            writer.finish().unwrap();
        }
        let prefix = temp("zip-suid");
        let dest = extract_zip_to_cellar(
            "pkg",
            "1.0.0",
            &cursor.into_inner(),
            &config::cellar_dir(&prefix),
        )
        .unwrap();
        let mode = std::fs::metadata(dest.join("bin/tool"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7000, 0, "setuid/setgid/sticky must be dropped");
        assert_eq!(mode & 0o777, 0o755);
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[test]
    fn zip_extracts_and_strips_one_leading_directory() {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            writer.start_file("hello-1.0.0/bin/hello", opts).unwrap();
            use std::io::Write;
            writer.write_all(b"hi").unwrap();
            writer.finish().unwrap();
        }
        let prefix = temp("zip-ok");
        let dest = extract_zip_to_cellar(
            "pkg",
            "1.0.0",
            &cursor.into_inner(),
            &config::cellar_dir(&prefix),
        )
        .unwrap();
        assert_eq!(std::fs::read(dest.join("bin/hello")).unwrap(), b"hi");
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[test]
    fn zip_preserves_top_level_app_bundle_instead_of_stripping_it() {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            writer
                .start_file("Flycut.app/Contents/Info.plist", opts)
                .unwrap();
            use std::io::Write;
            writer.write_all(b"<plist/>").unwrap();
            writer.finish().unwrap();
        }
        let prefix = temp("zip-app");
        let dest = extract_zip_to_cellar(
            "flycut",
            "1.9.6",
            &cursor.into_inner(),
            &config::cellar_dir(&prefix),
        )
        .unwrap();
        assert!(dest.join("Flycut.app/Contents/Info.plist").is_file());
        assert!(!dest.join("Contents").exists());
        assert_eq!(keg_apps(&dest), vec![dest.join("Flycut.app")]);
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[test]
    fn tar_gz_preserves_top_level_app_bundle_instead_of_stripping_it() {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        let body = b"<plist/>";
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, "Demo.app/Contents/Info.plist", &body[..])
            .unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();

        let prefix = temp("tar-app");
        let dest =
            extract_tar_gz_to_cellar("demo", "1.0", &bytes, &config::cellar_dir(&prefix)).unwrap();
        assert!(dest.join("Demo.app/Contents/Info.plist").is_file());
        assert_eq!(keg_apps(&dest), vec![dest.join("Demo.app")]);
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[cfg(unix)]
    #[test]
    fn zip_preserves_safe_symlinks_and_refuses_escaping_ones() {
        let make_zip = |link_path: &str, target: &str| {
            let mut cursor = std::io::Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut cursor);
                let opts = zip::write::SimpleFileOptions::default();
                writer
                    .start_file("App.app/Contents/Frameworks/F.framework/Versions/A/F", opts)
                    .unwrap();
                use std::io::Write;
                writer.write_all(b"bin").unwrap();
                writer.add_symlink(link_path, target, opts).unwrap();
                writer.finish().unwrap();
            }
            cursor.into_inner()
        };

        let good = make_zip(
            "App.app/Contents/Frameworks/F.framework/Versions/Current",
            "A",
        );
        let prefix = temp("zip-symlink-ok");
        let dest =
            extract_zip_to_cellar("app", "1.0", &good, &config::cellar_dir(&prefix)).unwrap();
        let link = dest.join("App.app/Contents/Frameworks/F.framework/Versions/Current");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_link(&link).unwrap(), PathBuf::from("A"));
        let _ = std::fs::remove_dir_all(&prefix);

        for (tag, bad_target) in [("abs", "/etc/passwd"), ("rel", "../../../../../../outside")] {
            let bad = make_zip("App.app/Contents/evil", bad_target);
            let prefix = temp(&format!("zip-symlink-{tag}"));
            let err = extract_zip_to_cellar("bad", "1.0", &bad, &config::cellar_dir(&prefix))
                .unwrap_err();
            assert!(
                matches!(err, Error::Unsupported(_)),
                "{tag}: expected Unsupported, got {err}"
            );
            assert!(!config::cellar_dir(&prefix).join("bad").exists());
            let _ = std::fs::remove_dir_all(&prefix);
        }
    }

    #[test]
    fn keg_apps_finds_bundles_directly_under_pkg_payload_component() {
        let keg = temp("keg-apps-pkg");
        std::fs::create_dir_all(keg.join("payload/temp/ProxyBridge.app/Contents")).unwrap();
        std::fs::create_dir_all(keg.join("payload/pkg/Applications/Capsomnia.app/Contents"))
            .unwrap();
        let found = keg_apps(&keg);
        assert_eq!(
            found,
            vec![
                keg.join("payload/pkg/Applications/Capsomnia.app"),
                keg.join("payload/temp/ProxyBridge.app"),
            ]
        );
        let _ = std::fs::remove_dir_all(&keg);
    }
}
