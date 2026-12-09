//! Unpack disk-image (`.dmg`) and installer-package (`.pkg`) casks (macOS).
//!
//! Neither is *installed*: a disk image is mounted read-only, its contents are
//! copied into the keg and it is detached again; a package is expanded with
//! `pkgutil --expand-full` and only its payload trees are kept, under
//! `<keg>/payload/<component>/`. Installer scripts never run, and nothing is
//! written outside the keg.
//!
//! Both functions fill a directory that the caller owns and publishes
//! atomically (see `install::extract_with`).

use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Format the error returned when `hdiutil attach` fails, giving a clearer
/// explanation when the disk image requires accepting an interactive license
/// agreement (SLA/EULA).
fn attach_error_message(stderr: &str) -> String {
    let trimmed = stderr.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("sla")
        || lower.contains("license")
        || lower.contains("agreement")
        || lower.contains("eula")
    {
        return format!(
            "the disk image requires accepting a software license agreement, \
             which maca does not accept non-interactively: {trimmed}"
        );
    }
    format!("hdiutil could not mount the disk image: {trimmed}")
}

/// A mounted disk image, detached when dropped so that no error path leaves a
/// volume mounted.
struct Mount {
    point: PathBuf,
    attached: bool,
}

impl Mount {
    fn attach(image: &Path, point: &Path) -> Result<Self> {
        std::fs::create_dir_all(point)?;
        let out = Command::new("hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-readonly",
                "-noverify",
                "-noautoopen",
            ])
            .arg("-mountpoint")
            .arg(point)
            .arg(image)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| Error::Other(anyhow::anyhow!("could not run hdiutil: {e}")))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let msg = attach_error_message(&stderr);
            return Err(Error::Other(anyhow::Error::msg(msg)));
        }
        Ok(Self {
            point: point.to_path_buf(),
            attached: true,
        })
    }

    /// Detach, retrying (the volume can be briefly busy), then forcing.
    fn detach(&mut self) -> Result<()> {
        if !self.attached {
            return Ok(());
        }
        for attempt in 0..4 {
            let mut cmd = Command::new("hdiutil");
            cmd.arg("detach").arg(&self.point).stdin(Stdio::null());
            if attempt == 3 {
                cmd.arg("-force");
            }
            if cmd.output().is_ok_and(|o| o.status.success()) {
                self.attached = false;
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(500 * (attempt + 1)));
        }
        Err(Error::Other(anyhow::anyhow!(
            "could not detach {}; run `hdiutil detach -force` on it",
            self.point.display()
        )))
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}

/// Entries copied out of a mounted image: everything visible at its top level
/// except symlinks (the usual `Applications` alias points outside the volume).
fn image_entries(mount: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(mount)?.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        out.push(entry.path());
    }
    out.sort();
    Ok(out)
}

/// Copy a file tree with `ditto`, which keeps symlinks, modes, extended
/// attributes and code signatures intact.
fn ditto(from: &Path, to: &Path) -> Result<()> {
    let out = Command::new("ditto")
        .arg(from)
        .arg(to)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::Other(anyhow::anyhow!("could not run ditto: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::Other(anyhow::anyhow!(
            "copying {} failed: {}",
            from.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Mount `bytes` as a disk image under `work`, copy its visible top-level
/// entries into `keg`, and detach it.
pub fn fill_from_dmg(bytes: &[u8], work: &Path, keg: &Path) -> Result<()> {
    std::fs::create_dir_all(work)?;
    std::fs::create_dir_all(keg)?;
    let image = work.join("image.dmg");
    std::fs::write(&image, bytes)?;
    let mut mount = Mount::attach(&image, &work.join("mnt"))?;
    let entries = image_entries(&mount.point)?;
    if entries.is_empty() {
        return Err(Error::Unsupported(
            "the disk image has nothing to install".into(),
        ));
    }
    for entry in entries {
        let name = entry.file_name().unwrap_or_default();
        ditto(&entry, &keg.join(name))?;
    }
    mount.detach()
}

/// Expand `bytes` as an installer package under `work` and move each
/// component's payload tree into `keg/payload/<component>/`.
pub fn fill_from_pkg(bytes: &[u8], work: &Path, keg: &Path) -> Result<()> {
    std::fs::create_dir_all(work)?;
    std::fs::create_dir_all(keg)?;
    let pkg = work.join("input.pkg");
    std::fs::write(&pkg, bytes)?;
    let expanded = work.join("expanded");
    let out = Command::new("pkgutil")
        .arg("--expand-full")
        .arg(&pkg)
        .arg(&expanded)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::Other(anyhow::anyhow!("could not run pkgutil: {e}")))?;
    if !out.status.success() {
        return Err(Error::Other(anyhow::anyhow!(
            "pkgutil could not expand the package: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let payload_root = keg.join("payload");
    let mut found = 0usize;
    for (component, payload) in payloads(&expanded) {
        let dest = payload_root.join(unique_name(&payload_root, &component));
        std::fs::create_dir_all(&payload_root)?;
        std::fs::rename(&payload, &dest)?;
        found += 1;
    }
    if found == 0 {
        return Err(Error::Unsupported(
            "the package has no payload (it only runs installer scripts), which maca does not run"
                .into(),
        ));
    }
    Ok(())
}

/// `(component name, payload dir)` for every directory under `root` that
/// holds an expanded `Payload` directory. The root itself counts as a
/// component when it has one (a single-component package).
fn payloads(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let payload = dir.join("Payload");
        if payload.is_dir() {
            // A single-component package expands with its Payload at the root.
            let name = if dir == root {
                "package".to_string()
            } else {
                dir.file_name()
                    .map(|n| n.to_string_lossy().trim_end_matches(".pkg").to_string())
                    .filter(|n| crate::install::valid_component(n))
                    .unwrap_or_else(|| "package".to_string())
            };
            out.push((name, payload));
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

/// A directory name under `root` that is not yet used, based on `name`.
fn unique_name(root: &Path, name: &str) -> String {
    if !root.join(name).exists() {
        return name.to_string();
    }
    (2..)
        .map(|n| format!("{name}-{n}"))
        .find(|candidate| !root.join(candidate).exists())
        .unwrap_or_else(|| name.to_string())
}

/// Executables a package installs under `usr/local/bin` or `usr/bin` in its
/// payload, as `(path inside the keg, link name)`.
pub fn payload_binaries(keg: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(components) = std::fs::read_dir(keg.join("payload")) else {
        return out;
    };
    for component in components.flatten() {
        for sub in ["usr/local/bin", "usr/bin", "opt/homebrew/bin"] {
            let dir = component.path().join(sub);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if crate::install::valid_component(&name) && entry.path().is_file() {
                    out.push((
                        format!(
                            "payload/{}/{sub}/{name}",
                            component.file_name().to_string_lossy()
                        ),
                        name,
                    ));
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_dirs_are_found_at_any_depth_and_named_after_their_component() {
        let root = std::env::temp_dir().join(format!("maca-cask-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Tool.pkg/Payload/usr/local/bin")).unwrap();
        std::fs::create_dir_all(root.join("Other.pkg/Payload")).unwrap();
        std::fs::create_dir_all(root.join("Scripts-only.pkg/Scripts")).unwrap();
        let found: Vec<String> = payloads(&root).into_iter().map(|(n, _)| n).collect();
        assert_eq!(found, vec!["Other".to_string(), "Tool".to_string()]);

        // A single-component package has its Payload at the root.
        let single = root.join("single");
        std::fs::create_dir_all(single.join("Payload")).unwrap();
        let found: Vec<String> = payloads(&single).into_iter().map(|(n, _)| n).collect();
        assert_eq!(found, vec!["package".to_string()]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn colliding_component_names_get_a_suffix() {
        let root = std::env::temp_dir().join(format!("maca-cask-uniq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        assert_eq!(unique_name(&root, "b"), "b");
        assert_eq!(unique_name(&root, "a"), "a-2");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn payload_binaries_lists_files_under_usr_local_bin() {
        let keg = std::env::temp_dir().join(format!("maca-cask-bins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&keg);
        let bin = keg.join("payload/Tool/usr/local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("tool"), "#!/bin/sh\n").unwrap();
        assert_eq!(
            payload_binaries(&keg),
            vec![(
                "payload/Tool/usr/local/bin/tool".to_string(),
                "tool".to_string()
            )]
        );
        std::fs::remove_dir_all(&keg).ok();
    }

    #[test]
    fn attach_error_message_keeps_default_format_for_ordinary_failures() {
        assert_eq!(
            attach_error_message("  hdiutil: attach failed - corrupt image\n"),
            "hdiutil could not mount the disk image: hdiutil: attach failed - corrupt image"
        );
    }

    #[test]
    fn attach_error_message_flags_license_agreements_case_insensitively() {
        for sample in [
            "  hdiutil: attach failed - SLA not accepted\n",
            "Software License required",
            "must accept the Agreement to mount",
            "EULA declined\n",
        ] {
            let msg = attach_error_message(sample);
            assert!(
                msg.contains("software license agreement"),
                "expected license guidance for {sample:?}, got: {msg}"
            );
            assert!(
                msg.contains("non-interactively"),
                "expected non-interactive note for {sample:?}, got: {msg}"
            );
            assert!(
                msg.ends_with(sample.trim()),
                "expected trimmed stderr in message for {sample:?}, got: {msg}"
            );
        }
    }
}
