//! Installed-package ledger (`installed.json`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::config;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Ledger {
    #[serde(default)]
    pub packages: Vec<Record>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub name: String,
    pub version: String,
    pub backend: String,
    pub cellar: PathBuf,
    #[serde(default)]
    pub installed_at: String,
    /// How the package is used: app, plugin, cli, library, other.
    #[serde(default = "default_kind")]
    pub kind: crate::group::Kind,
    /// Names of the maca-managed packages this one needs at run time
    /// (Homebrew `dependencies`). `sync --prune` keeps them installed while
    /// a locked package needs them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    /// The prefix this package is installed for (see [`config::prefix_key`]).
    /// Empty in records written before the ledger was per-prefix; those
    /// belong to the prefix whose cellar holds their keg.
    #[serde(default, skip_serializing_if = "PathBuf::as_os_str_is_empty")]
    pub prefix: PathBuf,
}

trait PathBufExt {
    fn as_os_str_is_empty(&self) -> bool;
}

impl PathBufExt for PathBuf {
    fn as_os_str_is_empty(&self) -> bool {
        self.as_os_str().is_empty()
    }
}

impl Record {
    /// True when this record is installed for `prefix`: its recorded prefix,
    /// or for an older record the prefix whose cellar holds its keg.
    pub fn in_prefix(&self, prefix: &std::path::Path) -> bool {
        if self.prefix.as_os_str().is_empty() {
            config::path_under(&self.cellar, &config::cellar_dir(prefix))
        } else {
            self.prefix == config::prefix_key(prefix)
        }
    }

    /// `cellar/<name>/<version>` → `cellar`.
    fn keg_root(&self) -> Option<&std::path::Path> {
        self.cellar.parent().and_then(|p| p.parent())
    }

    /// True when `other` is the same package in the same prefix: the same
    /// name, and the same recorded prefix, or (when either record predates
    /// recorded prefixes) the same cellar.
    pub fn same_slot(&self, other: &Record) -> bool {
        self.name == other.name
            && if !self.prefix.as_os_str().is_empty() && !other.prefix.as_os_str().is_empty() {
                self.prefix == other.prefix
            } else {
                self.keg_root() == other.keg_root()
            }
    }
}

fn default_kind() -> crate::group::Kind {
    crate::group::Kind::App
}

impl Ledger {
    pub fn load() -> Result<Self> {
        let path = config::installed_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)?;
        let ledger: Ledger = serde_json::from_str(&text)
            .map_err(|e| crate::Error::Config(format!("parse {}: {e}", path.display())))?;
        Ok(ledger)
    }

    pub fn save(&self) -> Result<()> {
        let path = config::installed_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| crate::Error::Other(anyhow::anyhow!(e)))?;
        crate::install::atomic_write(&path, text.as_bytes())
    }

    /// The record for `name` installed for `prefix`.
    pub fn get_in(&self, name: &str, prefix: &std::path::Path) -> Option<&Record> {
        self.packages
            .iter()
            .find(|r| r.name == name && r.in_prefix(prefix))
    }

    /// The records installed for `prefix`.
    pub fn in_prefix<'a>(
        &'a self,
        prefix: &'a std::path::Path,
    ) -> impl Iterator<Item = &'a Record> + 'a {
        self.packages.iter().filter(move |r| r.in_prefix(prefix))
    }

    /// Insert `rec`, replacing the record of the same package in the same
    /// prefix; a record of that name in another prefix is left alone.
    pub fn upsert(&mut self, rec: Record) {
        if let Some(existing) = self.packages.iter_mut().find(|r| r.same_slot(&rec)) {
            *existing = rec;
        } else {
            self.packages.push(rec);
        }
        self.packages
            .sort_by(|a, b| a.name.cmp(&b.name).then(a.prefix.cmp(&b.prefix)));
    }

    /// Remove `name`'s record for `prefix`.
    pub fn remove_in(&mut self, name: &str, prefix: &std::path::Path) -> bool {
        let before = self.packages.len();
        self.packages
            .retain(|r| !(r.name == name && r.in_prefix(prefix)));
        self.packages.len() != before
    }

    /// How many records point at the keg directory `keg` (a keg in a shared
    /// cellar can serve more than one prefix).
    pub fn keg_users(&self, keg: &std::path::Path) -> usize {
        self.packages.iter().filter(|r| r.cellar == keg).count()
    }
}

pub fn now_rfc3339() -> String {
    // Avoid chrono: use a simple UTC timestamp via std time.
    // Full RFC3339 without tz conversion indent; second-precision UTC.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (d, t) = days_to_ymd_hms(secs);
    format!("{d}T{t}Z")
}

fn days_to_ymd_hms(secs: u64) -> (String, String) {
    // Minimal civil-date conversion; enough for ledger display.
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // 1970-01-01 weekday offset; use Howard Hinnant's algorithm.
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{h:02}:{mi:02}:{s:02}"),
    )
}

pub fn record(name: &str, version: &str, backend: &str, cellar: PathBuf) -> Record {
    Record {
        name: name.to_string(),
        version: version.to_string(),
        backend: backend.to_string(),
        cellar,
        installed_at: now_rfc3339(),
        kind: crate::group::Kind::App,
        depends_on: Vec::new(),
        prefix: PathBuf::new(),
    }
}

/// Run a load-modify-save of the ledger under both an in-process mutex
/// (concurrent install tasks) and a cross-process file lock on
/// `<data>/.ledger.lock`. The ledger is shared by every prefix, so the
/// per-prefix lock alone does not serialize two maca processes that use
/// different prefixes.
pub fn with_ledger_lock<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    let _guard = DataLock::acquire(&LEDGER_LOCK, ".ledger.lock")?;
    f()
}

/// Lock for a load-modify-save of the other data-dir files shared by every
/// prefix: `pins.json`, `groups/` and `custom-registry.json`. Lock order is
/// prefix lock, then state lock, then ledger lock; never the reverse.
pub fn state_lock() -> Result<DataLock> {
    DataLock::acquire(&STATE_LOCK, ".state.lock")
}

/// A data-dir lock: an in-process mutex (orders threads) plus an OS file lock
/// (orders processes). Released on drop. Neither part is re-entrant.
pub struct DataLock {
    _file: std::fs::File,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl DataLock {
    fn acquire(mutex: &'static std::sync::Mutex<()>, file_name: &str) -> Result<Self> {
        let guard = mutex
            .lock()
            .map_err(|_| crate::Error::Other(anyhow::anyhow!("{file_name} lock poisoned")))?;
        let dir = config::data_dir();
        std::fs::create_dir_all(&dir)?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(file_name))?;
        file.lock()?;
        Ok(Self {
            _file: file,
            _guard: guard,
        })
    }
}

/// The prefix this process works on. Records written by an install are
/// stamped with it, so the ledger knows which prefix each package is for.
static CURRENT_PREFIX: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Set the prefix new records are stamped with (the CLI does this once).
pub fn set_prefix(prefix: &std::path::Path) {
    if let Ok(mut current) = CURRENT_PREFIX.lock() {
        *current = Some(config::prefix_key(prefix));
    }
}

fn current_prefix() -> Option<PathBuf> {
    CURRENT_PREFIX.lock().ok().and_then(|p| p.clone())
}

/// Insert or replace the record of `rec`'s package in its prefix. A record
/// with no prefix is stamped with [`set_prefix`]'s; a package of the same
/// name in another prefix is a different record.
pub fn upsert_record(mut rec: Record) -> Result<()> {
    if rec.prefix.as_os_str().is_empty()
        && let Some(prefix) = current_prefix()
    {
        rec.prefix = prefix;
    }
    with_ledger_lock(|| {
        let mut ledger = Ledger::load()?;
        ledger.upsert(rec);
        ledger.save()
    })
}

/// Remove `name`'s record for `prefix`.
pub fn remove_record(name: &str, prefix: &std::path::Path) -> Result<bool> {
    with_ledger_lock(|| {
        let mut ledger = Ledger::load()?;
        let removed = ledger.remove_in(name, prefix);
        ledger.save()?;
        Ok(removed)
    })
}

pub fn pins_path() -> PathBuf {
    config::data_dir().join("pins.json")
}

/// Pinned packages: name -> the version recorded when the pin was made.
/// A pinned package is held: `upgrade` never touches it. A corrupt file is an
/// error, not "no pins", so a broken file cannot silently release every pin.
pub fn load_pins() -> Result<std::collections::BTreeMap<String, String>> {
    let path = pins_path();
    if !path.exists() {
        return Ok(Default::default());
    }
    serde_json::from_str(&std::fs::read_to_string(&path)?)
        .map_err(|e| crate::Error::Config(format!("parse {}: {e}", path.display())))
}

pub fn save_pins(pins: &std::collections::BTreeMap<String, String>) -> Result<()> {
    let text = serde_json::to_string_pretty(pins)?;
    crate::install::atomic_write(&pins_path(), text.as_bytes())
}

pub fn is_pinned(name: &str) -> Result<bool> {
    Ok(load_pins()?.keys().any(|k| k.eq_ignore_ascii_case(name)))
}

static LEDGER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn record_with_kind(
    name: &str,
    version: &str,
    backend: &str,
    cellar: PathBuf,
    kind: crate::group::Kind,
) -> Record {
    let mut r = record(name, version, backend, cellar);
    r.kind = kind;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(name: &str, version: &str, keg: &str, prefix: &str) -> Record {
        let mut r = record(name, version, "custom", PathBuf::from(keg));
        r.prefix = if prefix.is_empty() {
            PathBuf::new()
        } else {
            config::prefix_key(std::path::Path::new(prefix))
        };
        r
    }

    #[test]
    fn upsert_replaces_the_same_package_in_the_same_prefix_only() {
        let mut l = Ledger::default();
        // Records with no prefix (written before the ledger was per-prefix)
        // are the same slot when their kegs share a cellar.
        l.upsert(rec("jq", "1.8", "/pa/cellar/jq/1.8", ""));
        l.upsert(rec("jq", "1.9", "/pa/cellar/jq/1.9", ""));
        assert_eq!(l.packages.len(), 1);
        assert_eq!(l.packages[0].version, "1.9");
        // The same name in another cellar is another prefix's record.
        l.upsert(rec("jq", "2.0", "/pb/cellar/jq/2.0", ""));
        assert_eq!(l.packages.len(), 2);
        assert_eq!(
            l.get_in("jq", std::path::Path::new("/pa")).unwrap().version,
            "1.9"
        );
        assert_eq!(
            l.get_in("jq", std::path::Path::new("/pb")).unwrap().version,
            "2.0"
        );
        assert!(l.get_in("jq", std::path::Path::new("/pc")).is_none());
        assert!(l.remove_in("jq", std::path::Path::new("/pa")));
        assert_eq!(l.packages.len(), 1);
        assert!(!l.remove_in("jq", std::path::Path::new("/pa")));
    }

    #[test]
    fn two_prefixes_can_hold_different_versions_in_one_shared_cellar() {
        let mut l = Ledger::default();
        l.upsert(rec("jq", "1.0", "/s/cellar/jq/1.0", "/pa"));
        l.upsert(rec("jq", "2.0", "/s/cellar/jq/2.0", "/pb"));
        l.upsert(rec("jq", "1.1", "/s/cellar/jq/1.1", "/pa"));
        assert_eq!(l.packages.len(), 2);
        let pa = std::path::Path::new("/pa");
        let pb = std::path::Path::new("/pb");
        assert_eq!(l.get_in("jq", pa).unwrap().version, "1.1");
        assert_eq!(l.get_in("jq", pb).unwrap().version, "2.0");
        assert_eq!(l.in_prefix(pa).count(), 1);
        // A keg two records point at is in use by both.
        l.upsert(rec("tree", "1", "/s/cellar/tree/1", "/pa"));
        l.upsert(rec("tree", "1", "/s/cellar/tree/1", "/pb"));
        assert_eq!(l.keg_users(std::path::Path::new("/s/cellar/tree/1")), 2);
        assert_eq!(l.keg_users(std::path::Path::new("/s/cellar/jq/2.0")), 1);
    }

    #[test]
    fn an_old_ledger_without_prefixes_still_loads_and_scopes_by_cellar() {
        let json = r#"{"packages":[{"name":"jq","version":"1.7","backend":"brew","cellar":"/pa/cellar/jq/1.7"}]}"#;
        let l: Ledger = serde_json::from_str(json).unwrap();
        assert!(l.packages[0].prefix.as_os_str().is_empty());
        assert!(l.get_in("jq", std::path::Path::new("/pa")).is_some());
        assert!(l.get_in("jq", std::path::Path::new("/pb")).is_none());
        // And a record with no prefix serialises without the field.
        assert!(
            !serde_json::to_string(&l.packages[0])
                .unwrap()
                .contains("prefix")
        );
    }

    #[test]
    fn civil_date_known() {
        let (d, t) = days_to_ymd_hms(0);
        assert_eq!(d, "1970-01-01");
        assert_eq!(t, "00:00:00");
    }
}
