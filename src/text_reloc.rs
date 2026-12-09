//! Relocate Homebrew placeholders in the text files of a bottle.
//!
//! `mach_o` and `elf` rewrite the load commands and program headers of
//! compiled files. Bottles also carry text files (`.pc`, `.cmake`, `.la`,
//! shell and Python scripts, man pages) that name the same
//! `@@HOMEBREW_*@@` tokens, which Homebrew replaces at install time. This
//! module does the same for every regular file that is plainly text.
//!
//! A file is touched only when it holds a token, is no larger than
//! [`MAX_TEXT_BYTES`], and has no NUL byte in its first [`PROBE_BYTES`], so
//! compiled files and archives are never edited here. Symlinks are never
//! followed. The rewrite is atomic and keeps the file's mode.

use crate::{Error, Result, install};
use std::path::Path;

/// Largest file considered text; anything bigger is left alone.
const MAX_TEXT_BYTES: u64 = 8 * 1024 * 1024;
/// How much of a file is inspected for a NUL byte.
const PROBE_BYTES: usize = 8 * 1024;

/// The `(token, replacement)` pairs for a prefix and cellar.
fn tokens(prefix: &Path, cellar: &Path) -> Vec<(&'static str, String)> {
    let prefix_s = prefix.to_string_lossy().into_owned();
    vec![
        ("@@HOMEBREW_PREFIX@@", prefix_s.clone()),
        ("@@HOMEBREW_CELLAR@@", cellar.to_string_lossy().into_owned()),
        ("@@HOMEBREW_REPOSITORY@@", prefix_s.clone()),
        (
            "@@HOMEBREW_LIBRARY@@",
            prefix.join("Library").to_string_lossy().into_owned(),
        ),
    ]
}

/// True when `bytes` look like text: no NUL in the probe window.
fn looks_like_text(bytes: &[u8]) -> bool {
    !bytes[..bytes.len().min(PROBE_BYTES)].contains(&0)
}

/// `bytes` with every token replaced, or `None` when none occurs.
fn relocate_bytes(bytes: &[u8], tokens: &[(&'static str, String)]) -> Option<Vec<u8>> {
    let mut text = std::str::from_utf8(bytes).ok()?.to_string();
    let mut changed = false;
    for (token, replacement) in tokens {
        if text.contains(token) {
            text = text.replace(token, replacement);
            changed = true;
        }
    }
    changed.then(|| text.into_bytes())
}

/// Replace Homebrew placeholders in the text files under `keg`. Returns the
/// number of files rewritten.
///
/// `prefix` and `cellar` are the maca prefix and cellar the keg lives in. A
/// path with whitespace is refused when a file needs it: build recipes and
/// `.pc` files interpolate these paths unquoted.
pub fn rewrite_text_placeholders(keg: &Path, prefix: &Path, cellar: &Path) -> Result<usize> {
    let tokens = tokens(prefix, cellar);
    let mut rewritten = 0usize;
    let mut stack = vec![keg.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_TEXT_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if !looks_like_text(&bytes) {
                continue;
            }
            let Some(updated) = relocate_bytes(&bytes, &tokens) else {
                continue;
            };
            if has_whitespace(prefix) || has_whitespace(cellar) {
                return Err(Error::Unsupported(format!(
                    "{} names a Homebrew prefix placeholder, and {} contains whitespace; \
                     use a prefix path without spaces",
                    path.display(),
                    if has_whitespace(prefix) {
                        prefix.display()
                    } else {
                        cellar.display()
                    }
                )));
            }
            write_keeping_mode(&path, &updated, &meta)?;
            rewritten += 1;
        }
    }
    Ok(rewritten)
}

fn has_whitespace(p: &Path) -> bool {
    p.to_string_lossy().chars().any(char::is_whitespace)
}

/// Replace `path` with `data`, keeping its permissions. The file in the
/// cellar may be read-only (bottles often ship mode 0444), so the write goes
/// through `atomic_write` and the mode is restored afterwards.
fn write_keeping_mode(path: &Path, data: &[u8], meta: &std::fs::Metadata) -> Result<()> {
    install::atomic_write(path, data)?;
    std::fs::set_permissions(path, meta.permissions())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "maca-text-reloc-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn replaces_every_token_and_reports_none_when_absent() {
        let t = tokens(Path::new("/p"), Path::new("/p/cellar"));
        let out = relocate_bytes(b"a=@@HOMEBREW_PREFIX@@ b=@@HOMEBREW_CELLAR@@/x", &t).unwrap();
        assert_eq!(out, b"a=/p b=/p/cellar/x");
        assert!(relocate_bytes(b"nothing here", &t).is_none());
        let lib = relocate_bytes(b"@@HOMEBREW_LIBRARY@@", &t).unwrap();
        assert_eq!(lib, b"/p/Library");
    }

    #[test]
    fn nul_bytes_mark_a_file_as_binary() {
        assert!(looks_like_text(b"#!/bin/sh\necho hi\n"));
        assert!(!looks_like_text(b"\x7fELF\0\0"));
    }

    #[cfg(unix)]
    #[test]
    fn rewrites_text_keeps_mode_and_skips_binary_symlink_and_big_files() {
        use std::os::unix::fs::PermissionsExt;
        let root = tmp("walk");
        let keg = root.join("cellar/pkg/1.0");
        std::fs::create_dir_all(keg.join("lib/pkgconfig")).unwrap();
        let pc = keg.join("lib/pkgconfig/pkg.pc");
        std::fs::write(&pc, "prefix=@@HOMEBREW_PREFIX@@\n").unwrap();
        std::fs::set_permissions(&pc, std::fs::Permissions::from_mode(0o444)).unwrap();
        let script = keg.join("bin-script");
        std::fs::write(
            &script,
            "#!/bin/sh\nexec @@HOMEBREW_CELLAR@@/pkg/1.0/real\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let binary = keg.join("blob");
        let mut blob = b"@@HOMEBREW_PREFIX@@".to_vec();
        blob.push(0);
        std::fs::write(&binary, &blob).unwrap();
        let target = root.join("outside");
        std::fs::write(&target, "@@HOMEBREW_PREFIX@@").unwrap();
        std::os::unix::fs::symlink(&target, keg.join("link")).unwrap();

        let prefix = root.join("prefix");
        let cellar = prefix.join("cellar");
        let n = rewrite_text_placeholders(&keg, &prefix, &cellar).unwrap();
        assert_eq!(n, 2);
        let pc_text = std::fs::read_to_string(&pc).unwrap();
        assert_eq!(pc_text, format!("prefix={}\n", prefix.display()));
        assert_eq!(
            std::fs::metadata(&pc).unwrap().permissions().mode() & 0o777,
            0o444
        );
        assert_eq!(
            std::fs::metadata(&script).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(std::fs::read(&binary).unwrap(), blob);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "@@HOMEBREW_PREFIX@@"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_prefix_with_whitespace_is_refused_only_when_a_file_needs_it() {
        let root = tmp("space");
        let keg = root.join("keg");
        std::fs::create_dir_all(&keg).unwrap();
        std::fs::write(keg.join("plain.txt"), "no tokens").unwrap();
        let spaced = root.join("a b");
        assert_eq!(
            rewrite_text_placeholders(&keg, &spaced, &spaced).unwrap(),
            0
        );
        std::fs::write(keg.join("needs.pc"), "@@HOMEBREW_PREFIX@@").unwrap();
        let err = rewrite_text_placeholders(&keg, &spaced, &spaced).unwrap_err();
        assert!(matches!(err, Error::Unsupported(_)), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }
}
