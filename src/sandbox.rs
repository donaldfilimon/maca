//! A sandbox for source builds.
//!
//! A build runs arbitrary code from a tarball (`./configure`, `make`, custom
//! `build_steps`). Policy decides how much of the machine that code can touch:
//!
//! | policy | macOS | elsewhere |
//! | --- | --- | --- |
//! | `off` | the caller's temp dir, no confinement | same |
//! | `confined` (default) | writes only to the source tree, the keg being built, a private temp dir and tool caches under `$HOME`; network allowed | private temp dir only (no filesystem sandbox) |
//! | `strict` | `confined` plus no network at all, and a private `$HOME` | refused: it cannot be enforced |
//!
//! On macOS the confinement is a `sandbox-exec` profile. Apple deprecated the
//! tool but it still works; a probe runs once and, when `sandbox-exec` does
//! not work (for example when maca already runs inside a sandbox), `confined`
//! warns and builds unconfined while `strict` refuses.
//!
//! Where the work happens is described by a [`Scope`]; the profile is built
//! by the pure [`profile`] so it can be tested without running anything.

use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Off,
    Confined,
    Strict,
}

impl Policy {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "confined" => Some(Self::Confined),
            "strict" => Some(Self::Strict),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Confined => "confined",
            Self::Strict => "strict",
        }
    }
}

static POLICY: AtomicU8 = AtomicU8::new(1);

/// Set the policy for this process (the CLI does this once at startup).
pub fn set_policy(policy: Policy) {
    POLICY.store(policy as u8, Ordering::Relaxed);
}

/// The policy in force.
pub fn policy() -> Policy {
    match POLICY.load(Ordering::Relaxed) {
        0 => Policy::Off,
        2 => Policy::Strict,
        _ => Policy::Confined,
    }
}

/// Resolve the policy from its three sources: the `--sandbox` flag, the
/// `MACA_SANDBOX` environment variable and `sandbox` in `config.toml`, in that
/// order; the default is `confined`. An unknown value is an error.
pub fn resolve(flag: Option<&str>, env: Option<&str>, config: Option<&str>) -> Result<Policy> {
    for (source, value) in [
        ("--sandbox", flag),
        ("MACA_SANDBOX", env),
        ("config sandbox", config),
    ] {
        if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
            return Policy::parse(v).ok_or_else(|| {
                Error::Config(format!(
                    "{source} = '{v}' is not a sandbox policy; use off, confined or strict"
                ))
            });
        }
    }
    Ok(Policy::Confined)
}

/// Where a build is allowed to write.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    /// The extracted source tree (also the working directory).
    pub source_dir: &'a Path,
    /// The keg directory being built into.
    pub dest: &'a Path,
}

/// `sandbox-exec`, when it works on this machine (probed once).
#[cfg(target_os = "macos")]
fn sandbox_exec_works() -> bool {
    use std::sync::OnceLock;
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| {
        Command::new("/usr/bin/sandbox-exec")
            .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

/// True when this host can confine writes (macOS with a working
/// `sandbox-exec`).
pub fn available() -> bool {
    #[cfg(target_os = "macos")]
    {
        sandbox_exec_works()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Refuse a build the policy cannot allow, before anything runs.
pub fn check_policy(policy: Policy, needs_network: bool, what: &str) -> Result<()> {
    if policy != Policy::Strict {
        return Ok(());
    }
    if !available() {
        return Err(Error::Unsupported(format!(
            "--sandbox strict needs macOS sandbox-exec, which is not usable here; \
             cannot build {what} without it"
        )));
    }
    if needs_network {
        return Err(Error::Unsupported(format!(
            "{what} needs the network to build, which --sandbox strict denies; \
             use --sandbox confined"
        )));
    }
    Ok(())
}

/// A path as an SBPL string literal. Quotes and newlines cannot be escaped
/// safely in a profile, so such a path is refused.
fn sbpl_quote(path: &Path) -> Result<String> {
    let s = path.to_string_lossy();
    if s.contains(['"', '\n', '\r']) {
        return Err(Error::Unsupported(format!(
            "{} cannot be used in a build sandbox (it contains a quote or newline)",
            path.display()
        )));
    }
    Ok(format!("\"{}\"", s.replace('\\', "\\\\")))
}

/// The `sandbox-exec` profile for `writable` directories. `deny_network`
/// adds a blanket network denial.
pub fn profile(writable: &[PathBuf], deny_network: bool) -> Result<String> {
    let mut out = String::from(
        "(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*\n  \
         (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/dtracehelper\")\n  \
         (literal \"/dev/tty\") (regex #\"^/dev/ttys[0-9]+$\")\n",
    );
    for dir in writable {
        out.push_str(&format!("  (subpath {})\n", sbpl_quote(dir)?));
    }
    out.push_str(")\n");
    if deny_network {
        out.push_str("(deny network*)\n");
    }
    Ok(out)
}

/// `path` resolved through symlinks as far as it exists (the sandbox matches
/// real paths; `/var` is `/private/var` on macOS).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn real(path: &Path) -> PathBuf {
    if let Ok(p) = path.canonicalize() {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if parent != path => real(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// Tool caches a confined build may write under `$HOME`: compilers and
/// package tools put downloads there.
fn cache_dirs(home: &Path) -> Vec<PathBuf> {
    [".cargo", ".cache", "Library/Caches"]
        .iter()
        .map(|d| home.join(d))
        .collect()
}

/// A private scratch directory for one command, removed on drop.
pub struct PrivateTmp(PathBuf);

impl PrivateTmp {
    pub fn new() -> Result<Self> {
        use std::sync::atomic::AtomicU64;
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "maca-build-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home"))?;
        Ok(Self(dir))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateTmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Environment a sandboxed build adds on top of [`crate::source::build_env`]:
/// a private `TMPDIR`, and under `strict` a private `HOME`. Empty for `off`.
pub fn extra_env(policy: Policy, tmp: &Path) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if policy == Policy::Off {
        return env;
    }
    env.push(("TMPDIR".to_string(), tmp.display().to_string()));
    if policy == Policy::Strict {
        env.push(("HOME".to_string(), tmp.join("home").display().to_string()));
    }
    env
}

/// The command for `program args...` under `policy`: wrapped in
/// `sandbox-exec` when it can confine, plain otherwise. The caller sets the
/// working directory and environment.
pub fn command(
    policy: Policy,
    program: &str,
    args: &[String],
    scope: &Scope<'_>,
    tmp: &Path,
) -> Result<Command> {
    #[cfg(target_os = "macos")]
    if policy != Policy::Off {
        if sandbox_exec_works() {
            let mut writable = vec![real(scope.source_dir), real(scope.dest), real(tmp)];
            if policy == Policy::Confined
                && let Some(base) = directories::BaseDirs::new()
            {
                writable.extend(cache_dirs(&real(base.home_dir())));
            }
            let profile = profile(&writable, policy == Policy::Strict)?;
            let mut cmd = Command::new("/usr/bin/sandbox-exec");
            cmd.arg("-p").arg(profile).arg(program).args(args);
            return Ok(cmd);
        }
        if policy == Policy::Strict {
            return Err(Error::Unsupported(
                "--sandbox strict needs sandbox-exec, which does not work here".into(),
            ));
        }
        eprintln!(
            "maca: warning: sandbox-exec is not usable here; building without write confinement"
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (scope, tmp, cache_dirs);
        if policy == Policy::Strict {
            return Err(Error::Unsupported(
                "--sandbox strict is only enforceable on macOS".into(),
            ));
        }
    }
    let mut cmd = Command::new(program);
    cmd.args(args);
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_resolves_flag_then_env_then_config_then_default() {
        assert_eq!(resolve(None, None, None).unwrap(), Policy::Confined);
        assert_eq!(resolve(None, None, Some("off")).unwrap(), Policy::Off);
        assert_eq!(
            resolve(None, Some("strict"), Some("off")).unwrap(),
            Policy::Strict
        );
        assert_eq!(
            resolve(Some("off"), Some("strict"), None).unwrap(),
            Policy::Off
        );
        assert_eq!(
            resolve(Some(""), Some("strict"), None).unwrap(),
            Policy::Strict
        );
        let err = resolve(Some("paranoid"), None, None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("--sandbox") && err.contains("paranoid"),
            "{err}"
        );
    }

    #[test]
    fn the_profile_confines_writes_and_optionally_the_network() {
        let dirs = vec![PathBuf::from("/work/src"), PathBuf::from("/keg/a b")];
        let p = profile(&dirs, false).unwrap();
        assert!(p.contains("(deny file-write*)"));
        assert!(p.contains("(subpath \"/work/src\")"));
        assert!(p.contains("(subpath \"/keg/a b\")"));
        assert!(!p.contains("network"));
        assert!(profile(&dirs, true).unwrap().contains("(deny network*)"));
    }

    #[test]
    fn a_path_that_cannot_be_quoted_is_refused() {
        assert!(profile(&[PathBuf::from("/a\"b")], false).is_err());
        assert!(profile(&[PathBuf::from("/a\nb")], false).is_err());
        let p = profile(&[PathBuf::from("/a\\b")], false).unwrap();
        assert!(p.contains("\"/a\\\\b\""), "{p}");
    }

    #[test]
    fn extra_env_is_private_unless_off_and_strict_moves_home() {
        let tmp = Path::new("/t");
        assert!(extra_env(Policy::Off, tmp).is_empty());
        let confined = extra_env(Policy::Confined, tmp);
        assert_eq!(confined, vec![("TMPDIR".to_string(), "/t".to_string())]);
        let strict = extra_env(Policy::Strict, tmp);
        assert!(strict.contains(&("HOME".to_string(), "/t/home".to_string())));
    }

    #[test]
    fn strict_refuses_a_build_that_needs_the_network() {
        assert!(check_policy(Policy::Confined, true, "x").is_ok());
        assert!(check_policy(Policy::Off, true, "x").is_ok());
        let err = check_policy(Policy::Strict, true, "tool")
            .unwrap_err()
            .to_string();
        // On a host without sandbox-exec the refusal is about that instead.
        assert!(err.contains("strict"), "{err}");
    }

    #[test]
    fn private_tmp_is_removed_on_drop() {
        let path = {
            let t = PrivateTmp::new().unwrap();
            assert!(t.path().join("home").is_dir());
            t.path().to_path_buf()
        };
        assert!(!path.exists());
    }

    #[test]
    fn real_resolves_the_existing_part_of_a_missing_path() {
        let tmp = std::env::temp_dir();
        let missing = tmp.join("maca-sandbox-missing-xyz/inner");
        assert!(real(&missing).ends_with("maca-sandbox-missing-xyz/inner"));
        assert_eq!(
            real(&missing).parent().unwrap().parent().unwrap(),
            real(&tmp)
        );
    }
}
