//! Automatic self-update.
//!
//! Off unless `auto_update` is set in `config.toml` or `MACA_AUTO_UPDATE` is
//! `on`. A command then calls [`crate::selfupdate::run`] at most once per
//! interval (default 24 hours, `auto_update_hours` or `MACA_AUTO_UPDATE_HOURS`).
//! The attempt is recorded in `<data>/auto-update.stamp` before the request,
//! under the data-dir state lock, so a second process in the same window
//! does not start another download. A failed check is a warning. The command
//! still runs, and the process that applied an update is still the previous
//! binary.
//!
//! `self-update`, `shellenv`, and `completions` never trigger it. The first
//! is the manual path. The other two are read by a shell and must stay quiet.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::{Error, Result, config, install, selfupdate, state};

const DEFAULT_HOURS: u64 = 24;
const MAX_HOURS: u64 = 24 * 366;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoSwitch {
    On,
    Off,
    Status,
}

/// Clap `value_parser` for `--auto`.
pub fn parse_switch_arg(raw: &str) -> std::result::Result<AutoSwitch, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" => Ok(AutoSwitch::On),
        "off" => Ok(AutoSwitch::Off),
        "status" => Ok(AutoSwitch::Status),
        _ => Err("expected on, off, or status".into()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub hours: u64,
    pub from_env: bool,
}

impl Policy {
    pub fn phrase(&self) -> String {
        let state = if self.enabled { "on" } else { "off" };
        let via = if self.from_env {
            ", from MACA_AUTO_UPDATE"
        } else {
            ""
        };
        format!("{state}, every {}h{via}", self.hours)
    }

    fn interval(&self) -> Duration {
        Duration::from_secs(self.hours.saturating_mul(3600))
    }
}

/// `MACA_AUTO_UPDATE` wins over config. An empty value is unset. Hours follow
/// the same order (`MACA_AUTO_UPDATE_HOURS`, then `auto_update_hours`, then 24).
pub fn resolve(
    configured: Option<bool>,
    configured_hours: Option<u64>,
    env_switch: Option<&str>,
    env_hours: Option<&str>,
) -> Result<Policy> {
    let (enabled, from_env) = match env_switch.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => (parse_enabled(raw)?, true),
        None => (configured.unwrap_or(false), false),
    };
    let hours = match env_hours.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => parse_hours(raw, "MACA_AUTO_UPDATE_HOURS")?,
        None => match configured_hours {
            Some(hours) => parse_hours(&hours.to_string(), "auto_update_hours")?,
            None => DEFAULT_HOURS,
        },
    };
    Ok(Policy {
        enabled,
        hours,
        from_env,
    })
}

fn parse_enabled(raw: &str) -> Result<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Ok(true),
        "0" | "false" | "off" | "no" => Ok(false),
        other => Err(Error::Config(format!(
            "MACA_AUTO_UPDATE must be on or off, not {other:?}"
        ))),
    }
}

fn parse_hours(raw: &str, name: &str) -> Result<u64> {
    let hours: u64 = raw.trim().parse().map_err(|_| {
        Error::Config(format!(
            "{name} must be a whole number of hours, not {raw:?}"
        ))
    })?;
    if hours == 0 || hours > MAX_HOURS {
        return Err(Error::Config(format!(
            "{name} must be from 1 to {MAX_HOURS} hours, not {hours}"
        )));
    }
    Ok(hours)
}

/// True when `stamp` is missing or older than `interval_secs`.
pub fn is_due(now_secs: u64, stamp: Option<u64>, interval_secs: u64) -> bool {
    !matches!(
        stamp,
        Some(then) if now_secs.saturating_sub(then) < interval_secs
    )
}

fn effective() -> Result<Policy> {
    let cfg = Config::load()?;
    let env = std::env::var("MACA_AUTO_UPDATE").ok();
    let hours = std::env::var("MACA_AUTO_UPDATE_HOURS").ok();
    resolve(
        cfg.auto_update,
        cfg.auto_update_hours,
        env.as_deref(),
        hours.as_deref(),
    )
}

/// One line for `maca self-update --auto status`.
pub fn status_line() -> Result<String> {
    Ok(format!("auto-update {}", effective()?.phrase()))
}

/// Doctor's copy. A bad setting is reported, not fatal.
pub fn summary() -> String {
    match effective() {
        Ok(policy) => policy.phrase(),
        Err(err) => format!("misconfigured ({err})"),
    }
}

/// Persist `auto_update` without dropping the rest of `config.toml`.
pub fn set_enabled(enabled: bool) -> Result<()> {
    let _lock = state::state_lock()?;
    let mut cfg = Config::load()?;
    cfg.auto_update = Some(enabled);
    let text = toml::to_string_pretty(&cfg)
        .map_err(|err| Error::Config(format!("encoding config.toml: {err}")))?;
    install::atomic_write(&config::data_dir().join("config.toml"), text.as_bytes())
}

fn stamp_path() -> std::path::PathBuf {
    config::data_dir().join("auto-update.stamp")
}

fn read_stamp(path: &std::path::Path) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim().parse().ok()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Claim this interval. `Ok(true)` means the caller should check now.
fn claim_if_due(interval: Duration) -> Result<bool> {
    let _lock = state::state_lock()?;
    let path = stamp_path();
    let now = now_secs();
    if !is_due(now, read_stamp(&path), interval.as_secs()) {
        return Ok(false);
    }
    install::atomic_write(&path, format!("{now}\n").as_bytes())?;
    Ok(true)
}

/// Maybe replace this binary before the command runs.
///
/// `skip` is set for `self-update`, `shellenv`, and `completions`.
/// Every failure is printed and swallowed: the user's command still runs.
pub async fn before_command(skip: bool) {
    if skip {
        return;
    }
    let cfg = match Config::load() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("maca: auto-update: {err}");
            return;
        }
    };
    let env = std::env::var("MACA_AUTO_UPDATE").ok();
    let hours = std::env::var("MACA_AUTO_UPDATE_HOURS").ok();
    let policy = match resolve(
        cfg.auto_update,
        cfg.auto_update_hours,
        env.as_deref(),
        hours.as_deref(),
    ) {
        Ok(policy) => policy,
        Err(err) => {
            eprintln!("maca: {err}");
            return;
        }
    };
    if !policy.enabled {
        return;
    }
    let due = match claim_if_due(policy.interval()) {
        Ok(due) => due,
        Err(err) => {
            eprintln!("maca: auto-update: {err}");
            return;
        }
    };
    if !due {
        return;
    }
    let repo = selfupdate::repo_from_config(&cfg);
    let prerelease = selfupdate::tracks_prereleases(crate::VERSION, false);
    match selfupdate::run(&repo, crate::VERSION, false, prerelease).await {
        Ok(message) if message.starts_with("already up to date") || message.starts_with("no ") => {}
        Ok(tag) => {
            eprintln!("maca: updated to {tag}; this command is still running the previous binary");
        }
        Err(err) => eprintln!("maca: auto-update: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_off_for_a_day_and_env_wins() {
        let off = resolve(None, None, None, None).unwrap();
        assert!(!off.enabled);
        assert_eq!(off.hours, 24);
        assert!(!off.from_env);

        let on = resolve(Some(false), Some(6), Some("on"), Some("2")).unwrap();
        assert!(on.enabled);
        assert_eq!(on.hours, 2);
        assert!(on.from_env);

        let forced_off = resolve(Some(true), None, Some("0"), None).unwrap();
        assert!(!forced_off.enabled);
        assert_eq!(forced_off.hours, 24);

        assert!(resolve(None, None, Some("maybe"), None).is_err());
        assert!(resolve(None, Some(0), None, None).is_err());
        assert!(resolve(None, None, None, Some("0")).is_err());
    }

    #[test]
    fn a_blank_env_value_is_unset() {
        let policy = resolve(Some(true), Some(12), Some("  "), Some("")).unwrap();
        assert!(policy.enabled);
        assert_eq!(policy.hours, 12);
        assert!(!policy.from_env);
    }

    #[test]
    fn the_switch_parser_accepts_the_three_words() {
        assert_eq!(parse_switch_arg("on").unwrap(), AutoSwitch::On);
        assert_eq!(parse_switch_arg("OFF").unwrap(), AutoSwitch::Off);
        assert_eq!(parse_switch_arg("status").unwrap(), AutoSwitch::Status);
        assert!(parse_switch_arg("enable").is_err());
    }

    #[test]
    fn a_check_is_due_when_the_stamp_is_missing_or_old() {
        assert!(is_due(1_000, None, 86_400));
        assert!(!is_due(1_000, Some(1_000), 86_400));
        assert!(!is_due(1_000, Some(900), 200));
        assert!(is_due(1_000, Some(100), 200));
        // A clock step backwards is not a reason to check again.
        assert!(!is_due(100, Some(1_000), 86_400));
    }
}
