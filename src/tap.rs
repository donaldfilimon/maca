//! Third-party Homebrew taps.
//!
//! A tap is a GitHub repository `<owner>/homebrew-<name>` of Ruby formulae.
//! maca never runs Ruby or `brew`, so it reads a formula with a restricted,
//! line-based parser ([`parse_formula`]) that understands the declarative
//! subset of the DSL (`desc`, `homepage`, `url`, `sha256`, `version`,
//! `revision`, `depends_on`, `uses_from_macos` and the `bottle do` block).
//! `depends_on` and `uses_from_macos` inside `on_macos`, `on_linux`, `on_arm`
//! and `on_intel` are kept only when every enclosing condition matches the
//! host. The result is turned into the same shape as Homebrew's formula JSON
//! API, so the whole bottle pipeline (SHA-256 check, extraction, relocation,
//! links, rollback) is shared with [`crate::brew`].
//!
//! Anything the parser cannot express is refused with
//! `Error::Unsupported` naming the construct; it is never guessed.
//!
//! A bottle `root_url` of `https://ghcr.io/v2/<org>/<repo>` is an OCI blob,
//! not a file URL. Install fetches the image index (tag `version`, or
//! `version-rebuild` when `rebuild` is greater than zero) and replaces each
//! bottle checksum with `sh.brew.bottle.digest`. A tag the index does not
//! list is dropped. Search does not call the registry. Any other `ghcr.io`
//! root produces no bottle URL.
//!
//! # Names
//!
//! A formula is addressed as `owner/repo/formula` (three parts, so it can
//! never be mistaken for a GitHub `owner/repo` spec). Its ledger and cellar
//! name is `owner--repo--formula`, the same convention the GitHub and Aqua
//! backends use, so a ledger record alone is enough to find it again for
//! `upgrade`.
//!
//! # Where formulae come from
//!
//! A tap added with `maca tap add owner/repo [--url <base>]` is read from its
//! recorded base URL (default
//! `https://raw.githubusercontent.com/<owner>/homebrew-<repo>/HEAD`). A tap
//! that was never added is read from that default base, exactly like
//! `maca install owner/repo` for a GitHub repository. `<base>/Formula/<n>.rb`,
//! `<base>/Formula/<first letter>/<n>.rb` and `<base>/HomebrewFormula/<n>.rb`
//! are tried in order.

use crate::backend::{InstallOptions, InstallOutcome, Package};
use crate::{Error, Result, config, custom, install, state};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

/// `owner/repo/formula`, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapSpec {
    pub owner: String,
    pub repo: String,
    pub formula: String,
}

fn valid_part(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && !s.contains("--")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '+'))
}

impl TapSpec {
    /// Parse `owner/repo/formula` or the ledger form `owner--repo--formula`.
    pub fn parse(spec: &str) -> Option<Self> {
        let spec = spec.trim();
        let parts: Vec<&str> = if spec.contains('/') {
            spec.split('/').collect()
        } else {
            spec.split("--").collect()
        };
        let [owner, repo, formula] = parts.as_slice() else {
            return None;
        };
        if !valid_part(owner) || !valid_part(repo) || !valid_part(formula) {
            return None;
        }
        Some(Self {
            owner: (*owner).to_string(),
            repo: (*repo).to_string(),
            formula: formula.to_ascii_lowercase(),
        })
    }

    /// `owner/repo`, the tap's name.
    pub fn tap(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// The ledger and cellar name.
    pub fn ledger_name(&self) -> String {
        format!("{}--{}--{}", self.owner, self.repo, self.formula).to_ascii_lowercase()
    }

    /// The `owner/repo/formula` form shown to users.
    pub fn display(&self) -> String {
        format!("{}/{}/{}", self.owner, self.repo, self.formula)
    }
}

/// The ledger name for a tap spec, or `None` when `spec` is not one.
pub fn ledger_name(spec: &str) -> Option<String> {
    TapSpec::parse(spec).map(|s| s.ledger_name())
}

// ---------------------------------------------------------------------------
// The tap list (`<data>/taps.json`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TapEntry {
    /// `owner/repo`.
    pub name: String,
    /// Base URL formulae are read from.
    pub url: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TapFile {
    #[serde(default)]
    taps: Vec<TapEntry>,
}

/// The default base for a tap: its GitHub repository's raw files.
pub fn default_base(owner: &str, repo: &str) -> String {
    format!("https://raw.githubusercontent.com/{owner}/homebrew-{repo}/HEAD")
}

fn valid_tap_name(name: &str) -> Option<(&str, &str)> {
    let (owner, repo) = name.split_once('/')?;
    (valid_part(owner) && valid_part(repo)).then_some((owner, repo))
}

/// Registered taps. A corrupt file is an error, never "no taps".
pub fn load() -> Result<Vec<TapEntry>> {
    let path = config::taps_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path)?;
    let file: TapFile = serde_json::from_str(&text)
        .map_err(|e| Error::Config(format!("{} is corrupt: {e}", path.display())))?;
    Ok(file.taps)
}

fn save(taps: &[TapEntry]) -> Result<()> {
    let file = TapFile {
        taps: taps.to_vec(),
    };
    install::atomic_write(
        &config::taps_path(),
        serde_json::to_string_pretty(&file)?.as_bytes(),
    )
}

/// Register `name` (`owner/repo`), reading its formulae from `url` or the
/// default GitHub base. Adding an existing tap replaces its URL.
pub fn add(name: &str, url: Option<&str>) -> Result<TapEntry> {
    let (owner, repo) = valid_tap_name(name).ok_or_else(|| {
        Error::Config(format!(
            "'{name}' is not a tap name; use owner/repo (the repository is owner/homebrew-repo)"
        ))
    })?;
    let url = match url {
        Some(u) => {
            let u = u.trim().trim_end_matches('/').to_string();
            if !custom::mirror_url_allowed(&u) {
                return Err(Error::Config(format!(
                    "tap url {u} must be https (or loopback http)"
                )));
            }
            u
        }
        None => default_base(owner, repo),
    };
    let entry = TapEntry {
        name: format!("{owner}/{repo}"),
        url,
    };
    let _guard = state::state_lock()?;
    let mut taps = load()?;
    taps.retain(|t| !t.name.eq_ignore_ascii_case(&entry.name));
    taps.push(entry.clone());
    taps.sort_by(|a, b| a.name.cmp(&b.name));
    save(&taps)?;
    Ok(entry)
}

/// Unregister a tap. Returns whether it was registered. Installed packages
/// from the tap stay installed.
pub fn remove(name: &str) -> Result<bool> {
    let _guard = state::state_lock()?;
    let mut taps = load()?;
    let before = taps.len();
    taps.retain(|t| !t.name.eq_ignore_ascii_case(name));
    if taps.len() == before {
        return Ok(false);
    }
    save(&taps)?;
    Ok(true)
}

/// The base URL for `owner/repo`: its registered URL, else the default.
fn base_for(owner: &str, repo: &str) -> Result<String> {
    let name = format!("{owner}/{repo}");
    Ok(load()?
        .into_iter()
        .find(|t| t.name.eq_ignore_ascii_case(&name))
        .map(|t| t.url)
        .unwrap_or_else(|| default_base(owner, repo)))
}

// ---------------------------------------------------------------------------
// The restricted Ruby formula parser
// ---------------------------------------------------------------------------

/// What [`parse_formula`] understood of a formula.
#[derive(Debug, Default, PartialEq)]
pub struct RubyFormula {
    pub desc: String,
    pub homepage: String,
    /// Stable source URL.
    pub url: Option<String>,
    /// SHA-256 of the stable source.
    pub sha256: Option<String>,
    pub version: Option<String>,
    pub revision: u32,
    /// Runtime dependencies (formula names).
    pub deps: Vec<String>,
    pub uses_from_macos: Vec<String>,
    pub bottle_root: Option<String>,
    pub rebuild: u32,
    /// Bottle tag (`arm64_sonoma`, `x86_64_linux`, `all`) to SHA-256.
    pub bottles: BTreeMap<String, String>,
    /// Constructs that make the formula unusable for any install.
    pub blockers: Vec<String>,
    /// Constructs that only matter for a source build.
    pub source_blockers: Vec<String>,
}

/// The first quoted string in `s`, `None` if there is none or it
/// interpolates.
fn quoted(s: &str) -> Option<String> {
    let start = s.find(['"', '\''])?;
    let quote = s[start..].chars().next()?;
    let rest = &s[start + 1..];
    let end = rest.find(quote)?;
    let value = &rest[..end];
    (!value.contains("#{")).then(|| value.to_string())
}

/// The word that opens a block on `line`, if it opens one.
fn block_opener(line: &str) -> Option<String> {
    let first = line.split_whitespace().next()?;
    let ends_with_end = line.ends_with(" end") || line.ends_with(";end");
    if ends_with_end {
        return None;
    }
    if matches!(first, "class" | "def" | "module") {
        return Some(first.to_string());
    }
    if matches!(
        first,
        "if" | "unless" | "case" | "while" | "until" | "begin" | "for"
    ) {
        return Some(first.to_string());
    }
    let trimmed = line.trim_end();
    let opens_do = trimmed.ends_with(" do")
        || trimmed
            .rsplit_once(" do |")
            .is_some_and(|(_, rest)| rest.ends_with('|'));
    opens_do.then(|| first.trim_end_matches('(').to_string())
}

/// The heredoc terminator started on `line` (`<<~EOS`, `<<-EOS`, `<<EOS`).
fn heredoc_start(line: &str) -> Option<String> {
    let at = line.find("<<")?;
    let rest = &line[at + 2..];
    let rest = rest.trim_start_matches(['~', '-']);
    let rest = rest.trim_start_matches(['"', '\'']);
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit())
        .collect();
    (id.len() >= 2).then_some(id)
}

fn parse_top_level(line: &str, out: &mut RubyFormula) {
    let first = line.split_whitespace().next().unwrap_or("");
    let value = || {
        let v = quoted(line);
        if v.is_none() && line.contains("#{") {
            return None;
        }
        v
    };
    match first {
        "desc" => out.desc = quoted(line).unwrap_or_default(),
        "homepage" => out.homepage = quoted(line).unwrap_or_default(),
        "url" if out.url.is_none() => {
            match value() {
                Some(u) => out.url = Some(u),
                None => out.blockers.push("a url that is not a plain string".into()),
            }
            let rest = line.to_ascii_lowercase();
            if rest.contains("using:") || rest.contains("tag:") || rest.contains("branch:") {
                out.source_blockers
                    .push("a url fetched with `using:`, `tag:` or `branch:`".into());
            }
        }
        "sha256" if out.sha256.is_none() => {
            out.sha256 =
                value().filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()));
        }
        "version" => match value() {
            Some(v) => out.version = Some(v),
            None => out
                .blockers
                .push("a version that is not a plain string".into()),
        },
        "revision" => {
            out.revision = line
                .split_whitespace()
                .nth(1)
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        }
        "depends_on" => {
            let Some(name) = quoted(line) else { return };
            // Build-only, test-only and optional dependencies do not exist at
            // run time.
            let build_only = ["=> :build", "=> :test", "=> :optional", "=> :recommended"]
                .iter()
                .any(|m| line.contains(m))
                || line.contains("=> [:build")
                || line.contains("=> [:test");
            if build_only {
                return;
            }
            if name.contains('/') {
                out.blockers
                    .push(format!("a dependency on another tap's formula ({name})"));
            } else {
                out.deps.push(name);
            }
        }
        "uses_from_macos" => {
            if let Some(name) = quoted(line) {
                out.uses_from_macos.push(name);
            }
        }
        _ => {}
    }
}

fn parse_bottle_line(line: &str, out: &mut RubyFormula) {
    let first = line.split_whitespace().next().unwrap_or("");
    match first {
        "root_url" => match quoted(line) {
            Some(u) => out.bottle_root = Some(u.trim_end_matches('/').to_string()),
            None => out
                .blockers
                .push("a bottle root_url that is not a plain string".into()),
        },
        "rebuild" => {
            out.rebuild = line
                .split_whitespace()
                .nth(1)
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        }
        "sha256" => {
            for part in line.trim_start_matches("sha256").split(',') {
                let part = part.trim();
                let hex = quoted(part)
                    .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()));
                let Some(hex) = hex else { continue };
                // `tag: "hex"`, or the older `"hex" => :tag`.
                let tag = if let Some((key, _)) = part.split_once(':').filter(|(k, v)| {
                    !k.contains('"') && !k.contains('\'') && v.trim_start().starts_with(['"', '\''])
                }) {
                    key.trim().to_string()
                } else if let Some((_, sym)) = part.split_once("=>") {
                    sym.trim().trim_start_matches(':').to_string()
                } else {
                    continue;
                };
                if tag != "cellar" && !tag.is_empty() {
                    out.bottles.insert(tag, hex);
                }
            }
        }
        _ => {}
    }
}

/// The machine a formula's `on_*` blocks are read for.
#[derive(Clone, Copy)]
pub struct FormulaHost<'a> {
    pub os: &'a str,
    pub arch: &'a str,
    pub codename: Option<&'a str>,
}

/// One entered Ruby block.
struct Block {
    label: String,
    /// Enclosing conditions match the host, so lines here apply.
    active: bool,
    /// `on_macos`, `on_linux`, `on_arm`, or `on_intel`.
    known_on: bool,
    /// A statement other than a dependency or a nested block.
    unhandled: bool,
}

fn known_on(label: &str) -> bool {
    matches!(label, "on_macos" | "on_linux" | "on_arm" | "on_intel")
}

fn unknown_condition(label: &str) -> bool {
    label == "stable" || (label.starts_with("on_") && !known_on(label))
}

fn on_matches(label: &str, host: &FormulaHost<'_>) -> bool {
    match label {
        "on_macos" => host.os == "macos",
        "on_linux" => host.os == "linux",
        "on_arm" => host.arch == "arm64",
        "on_intel" => host.arch == "x86_64",
        _ => false,
    }
}

fn push_block(stack: &mut Vec<Block>, label: String, host: &FormulaHost<'_>) {
    let parent_active = stack.last().is_none_or(|b| b.active);
    let known = known_on(&label);
    let active = parent_active
        && if known {
            on_matches(&label, host)
        } else {
            !unknown_condition(&label)
        };
    stack.push(Block {
        label,
        active,
        known_on: known,
        unhandled: false,
    });
}

/// `depends_on` / `uses_from_macos` inside the block stack.
fn note_inner_line(line: &str, opens_block: bool, stack: &mut [Block], out: &mut RubyFormula) {
    let first = line.split_whitespace().next().unwrap_or("");
    let dependency = first == "depends_on" || first == "uses_from_macos";
    if let Some(index) = stack.iter().position(|b| unknown_condition(&b.label)) {
        if dependency {
            out.blockers.push(format!(
                "a `{first}` inside `{} do` (conditional dependencies)",
                stack[index].label
            ));
        } else if !opens_block {
            stack[index].unhandled = true;
        }
        return;
    }
    if stack.iter().any(|b| b.known_on && !b.active) {
        return;
    }
    if dependency {
        parse_top_level(line, out);
        return;
    }
    if opens_block {
        return;
    }
    if let Some(frame) = stack.iter_mut().rev().find(|b| b.known_on && b.active) {
        frame.unhandled = true;
    }
}

/// Parse the declarative subset of a Homebrew formula for this host.
/// Never fails: what it cannot express is recorded in `blockers` /
/// `source_blockers`.
pub fn parse_formula(text: &str) -> RubyFormula {
    let host = crate::brew::host_platform();
    parse_formula_for(
        text,
        FormulaHost {
            os: host.os,
            arch: host.arch,
            codename: host.codename.as_deref(),
        },
    )
}

/// [`parse_formula`] for an explicit host, so tests do not follow this machine.
pub fn parse_formula_for(text: &str, host: FormulaHost<'_>) -> RubyFormula {
    let mut out = RubyFormula::default();
    let mut stack: Vec<Block> = Vec::new();
    let mut heredoc: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(id) = &heredoc {
            if line == id {
                heredoc = None;
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(id) = heredoc_start(line) {
            heredoc = Some(id);
        }
        if line == "end" || line.starts_with("end ") || line.starts_with("end.") || line == "end)" {
            if let Some(frame) = stack.pop() {
                // `stable` is recorded when the block opens. A matching
                // `on_*` or an unknown `on_*` is recorded here, and only
                // when the block held something other than dependencies.
                let source_block = frame.unhandled
                    && ((frame.known_on && frame.active)
                        || (unknown_condition(&frame.label) && frame.label != "stable"));
                if source_block {
                    out.source_blockers
                        .push(format!("an `{} do` block", frame.label));
                }
            }
            continue;
        }
        let top_level = stack.len() == 1 && stack[0].label == "class";
        let in_bottle = stack.len() == 2 && stack[0].label == "class" && stack[1].label == "bottle";
        let opener = block_opener(line);
        if top_level {
            parse_top_level(line, &mut out);
        } else if in_bottle {
            parse_bottle_line(line, &mut out);
        } else if stack.len() >= 2 && stack[0].label == "class" {
            note_inner_line(line, opener.is_some(), &mut stack, &mut out);
        }
        if let Some(label) = opener {
            if top_level {
                match label.as_str() {
                    "resource" => out.source_blockers.push("a `resource` block".into()),
                    "patch" => out.source_blockers.push("a `patch` block".into()),
                    "stable" => out.source_blockers.push("a `stable do` block".into()),
                    _ => {}
                }
            }
            push_block(&mut stack, label, &host);
        }
    }
    out
}

/// The version a source URL names: the last `-`/`_`/`v` separated token of
/// its file name that starts with a digit, without the archive extension.
pub fn version_from_url(url: &str) -> Option<String> {
    let file = url.split(['?', '#']).next()?.rsplit('/').next()?;
    let mut stem = file.to_string();
    for ext in [
        ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".zip", ".tar",
    ] {
        if let Some(s) = stem.strip_suffix(ext) {
            stem = s.to_string();
            break;
        }
    }
    let token = stem
        .rsplit(['-', '_'])
        .find(|t| {
            let t = t.strip_prefix('v').unwrap_or(t);
            t.chars().next().is_some_and(|c| c.is_ascii_digit())
        })?
        .to_string();
    let token = token.strip_prefix('v').unwrap_or(&token).to_string();
    install::valid_component(&token).then_some(token)
}

impl RubyFormula {
    /// The version: declared, else named by the source URL; `_<revision>` is
    /// appended like Homebrew's keg directory.
    pub fn full_version(&self) -> Result<String> {
        let base = self
            .version
            .clone()
            .or_else(|| self.url.as_deref().and_then(version_from_url))
            .ok_or_else(|| {
                Error::Unsupported("the formula declares no version and its url names none".into())
            })?;
        let full = if self.revision > 0 {
            format!("{base}_{}", self.revision)
        } else {
            base
        };
        if install::valid_component(&full) {
            Ok(full)
        } else {
            Err(Error::Unsupported(format!(
                "version {full:?} is not usable as a directory name"
            )))
        }
    }

    /// The formula in the shape of Homebrew's JSON API, which the brew
    /// install pipeline already reads. `base_name` is the formula's own
    /// name (the directory inside its bottles); `ledger_name` is what maca
    /// records it under.
    pub fn to_api_json(&self, base_name: &str, ledger_name: &str) -> Result<serde_json::Value> {
        if !self.blockers.is_empty() {
            return Err(Error::Unsupported(format!(
                "formula {base_name} uses {}, which maca's tap reader does not support",
                self.blockers.join("; ")
            )));
        }
        let version = self.full_version()?;
        let mut files = serde_json::Map::new();
        if let Some(root) = &self.bottle_root {
            for (tag, sha) in &self.bottles {
                let url = if let Some(root) = ghcr_root(root) {
                    // The layer digest Homebrew publishes is the bottle file's
                    // own SHA-256 (`sh.brew.bottle.digest` on the image index).
                    ghcr_blob_url(root, base_name, sha)
                } else if root.to_ascii_lowercase().contains("ghcr.io") {
                    continue;
                } else {
                    let rebuild = if self.rebuild > 0 {
                        format!(".{}", self.rebuild)
                    } else {
                        String::new()
                    };
                    format!("{root}/{base_name}-{version}.{tag}.bottle{rebuild}.tar.gz")
                };
                if !custom::mirror_url_allowed(&url) {
                    return Err(Error::Unsupported(format!(
                        "formula {base_name} names an insecure bottle url ({url}); https is required"
                    )));
                }
                files.insert(
                    tag.clone(),
                    serde_json::json!({ "url": url, "sha256": sha }),
                );
            }
        }
        if let Some(url) = &self.url
            && !custom::mirror_url_allowed(url)
        {
            return Err(Error::Unsupported(format!(
                "formula {base_name} names an insecure source url ({url}); https is required"
            )));
        }
        let source = self
            .url
            .as_ref()
            .map(|url| serde_json::json!({ "url": url, "checksum": self.sha256 }));
        Ok(serde_json::json!({
            "name": ledger_name,
            "desc": self.desc,
            "homepage": self.homepage,
            "versions": { "stable": version },
            "urls": { "stable": source },
            "executables": [],
            "bottle": { "stable": { "files": files } },
            "dependencies": self.deps,
            "uses_from_macos": self.uses_from_macos,
            "disabled": false,
        }))
    }

    /// Why a source build of this formula is refused, if it is.
    pub fn source_build_refusal(&self) -> Option<String> {
        if self.sha256.is_none() && self.url.is_some() {
            return Some("its source has no sha256".into());
        }
        (!self.source_blockers.is_empty()).then(|| self.source_blockers.join("; "))
    }
}

// ---------------------------------------------------------------------------
// GitHub Packages bottles
// ---------------------------------------------------------------------------

const GHCR_INDEX_ACCEPT: &str = "application/vnd.oci.image.index.v1+json";

/// `https://ghcr.io/v2/<org>/<repo>` with no blob or manifest suffix.
fn ghcr_root(root: &str) -> Option<&str> {
    let root = root.trim_end_matches('/');
    let lower = root.to_ascii_lowercase();
    if lower.starts_with("https://ghcr.io/v2/")
        && !lower.contains("/blobs/")
        && !lower.contains("/manifests/")
    {
        Some(root)
    } else {
        None
    }
}

/// Homebrew's image name: `@` separates a versioned formula, `+` is not a
/// legal image-name character.
fn image_formula_name(formula: &str) -> String {
    formula.replace('@', "/").replace('+', "x")
}

fn ghcr_blob_url(root: &str, formula: &str, digest: &str) -> String {
    format!(
        "{root}/{}/blobs/sha256:{digest}",
        image_formula_name(formula)
    )
}

/// The image-index tag Homebrew pushes: `1.8.2`, or `1.8.2-1` when the
/// bottle was rebuilt.
fn ghcr_image_tag(version: &str, rebuild: u32) -> String {
    if rebuild > 0 {
        format!("{version}-{rebuild}")
    } else {
        version.to_string()
    }
}

/// `org.opencontainers.image.ref.name` on one platform's descriptor.
fn ghcr_ref_name(version: &str, tag: &str, rebuild: u32) -> String {
    if rebuild > 0 {
        format!("{version}.{tag}.{rebuild}")
    } else {
        format!("{version}.{tag}")
    }
}

fn sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// The bottle-file digest an OCI image index records for `tag`, if it has one.
pub fn bottle_digest_from_index(
    index: &serde_json::Value,
    version: &str,
    rebuild: u32,
    tag: &str,
) -> Option<String> {
    let want = ghcr_ref_name(version, tag, rebuild);
    let list = index.get("manifests")?.as_array()?;
    list.iter().find_map(|manifest| {
        let ann = manifest.get("annotations")?;
        if ann
            .get("org.opencontainers.image.ref.name")
            .and_then(|v| v.as_str())
            != Some(want.as_str())
        {
            return None;
        }
        let digest = ann.get("sh.brew.bottle.digest").and_then(|v| v.as_str())?;
        sha256_hex(digest).then(|| digest.to_string())
    })
}

/// Replace formula-constructed blob URLs with the digests the index names.
/// A tag the index does not list is dropped: that host has no bottle.
fn apply_index_digests(
    files: &mut serde_json::Map<String, serde_json::Value>,
    index: &serde_json::Value,
    root: &str,
    formula: &str,
    version: &str,
    rebuild: u32,
) {
    if index.get("manifests").and_then(|v| v.as_array()).is_none() {
        return;
    }
    let tags: Vec<String> = files.keys().cloned().collect();
    for tag in tags {
        match bottle_digest_from_index(index, version, rebuild, &tag) {
            Some(digest) => {
                let url = ghcr_blob_url(root, formula, &digest);
                files.insert(tag, serde_json::json!({ "url": url, "sha256": digest }));
            }
            None => {
                files.remove(&tag);
            }
        }
    }
}

fn ghcr_token_endpoint() -> String {
    std::env::var("MACA_GHCR_TOKEN_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://ghcr.io/token".to_string())
}

async fn ghcr_anonymous_token(scope: &str) -> Result<String> {
    let url = format!("{}?service=ghcr.io&scope={scope}", ghcr_token_endpoint());
    let bytes = install::download(&url).await?;
    #[derive(Deserialize)]
    struct TokenResp {
        token: String,
    }
    let resp: TokenResp = serde_json::from_slice(&bytes)
        .map_err(|e| Error::Network(format!("decoding GHCR token: {e}")))?;
    Ok(resp.token)
}

/// When the formula's bottles are on GHCR, ask the image index which tags
/// exist and use those digests. A failed lookup keeps the formula checksums:
/// Homebrew publishes each blob at `sha256:<bottle sha256>`, which is what
/// [`RubyFormula::to_api_json`] already wrote.
async fn align_ghcr_bottles(
    doc: &RubyFormula,
    formula: &str,
    json: &mut serde_json::Value,
) -> Result<()> {
    let Some(root) = doc.bottle_root.as_deref().and_then(ghcr_root) else {
        return Ok(());
    };
    let Some(files) = json
        .pointer_mut("/bottle/stable/files")
        .and_then(|v| v.as_object_mut())
    else {
        return Ok(());
    };
    if files.is_empty() {
        return Ok(());
    }
    let version = doc.full_version()?;
    let image = image_formula_name(formula);
    let manifest_url = format!(
        "{root}/{image}/manifests/{}",
        ghcr_image_tag(&version, doc.rebuild)
    );
    let repo = manifest_url
        .strip_prefix("https://ghcr.io/v2/")
        .and_then(|rest| rest.split_once("/manifests/"))
        .map(|(repo, _)| repo.trim_matches('/').to_string())
        .filter(|repo| !repo.is_empty());
    let Some(repo) = repo else {
        return Ok(());
    };
    let scope = format!("repository:{repo}:pull");
    let index = match ghcr_anonymous_token(&scope).await {
        Ok(token) => {
            match install::download_with_accept(&manifest_url, Some(&token), GHCR_INDEX_ACCEPT)
                .await
            {
                Ok(bytes) => bytes,
                Err(e) => {
                    tracing::warn!(
                        "ghcr manifest {manifest_url} failed ({e}); using the formula checksum as the blob digest"
                    );
                    return Ok(());
                }
            }
        }
        Err(e) => {
            tracing::warn!(
                "ghcr token for {repo} failed ({e}); using the formula checksum as the blob digest"
            );
            return Ok(());
        }
    };
    let index: serde_json::Value = match serde_json::from_slice(&index) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("ghcr manifest {manifest_url} was not JSON ({e})");
            return Ok(());
        }
    };
    apply_index_digests(files, &index, root, formula, &version, doc.rebuild);
    Ok(())
}

// ---------------------------------------------------------------------------
// The backend
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct TapBackend;

/// A formula fetched from a tap.
struct Fetched {
    spec: TapSpec,
    doc: RubyFormula,
    json: serde_json::Value,
}

impl TapBackend {
    pub fn new() -> Self {
        Self
    }

    fn spec(name: &str) -> Result<TapSpec> {
        TapSpec::parse(name).ok_or_else(|| {
            Error::Unsupported(format!(
                "'{name}' is not a tap formula; use owner/repo/formula"
            ))
        })
    }

    /// The `.rb` text of `spec`, from the first candidate path that exists.
    async fn fetch_text(spec: &TapSpec) -> Result<String> {
        let base = base_for(&spec.owner, &spec.repo)?;
        let first = spec.formula.chars().next().unwrap_or('_');
        let candidates = [
            format!("{base}/Formula/{}.rb", spec.formula),
            format!("{base}/Formula/{first}/{}.rb", spec.formula),
            format!("{base}/HomebrewFormula/{}.rb", spec.formula),
        ];
        for url in &candidates {
            match install::download(url).await {
                Ok(bytes) => {
                    return String::from_utf8(bytes.to_vec())
                        .map_err(|_| Error::Network(format!("{url} is not UTF-8 text")));
                }
                Err(Error::Network(m)) if install::is_http_404(&m) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(Error::NotFound(format!(
            "formula '{}' not found in tap {} (looked for {})",
            spec.formula,
            spec.tap(),
            candidates.join(", ")
        )))
    }

    async fn fetch(name: &str) -> Result<Fetched> {
        let spec = Self::spec(name)?;
        let text = Self::fetch_text(&spec).await?;
        let doc = parse_formula(&text);
        let json = doc.to_api_json(&spec.formula, &spec.ledger_name())?;
        Ok(Fetched { spec, doc, json })
    }

    fn package(f: &Fetched) -> Package {
        Package {
            name: f.spec.display(),
            version: f.json["versions"]["stable"]
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
            description: f.doc.desc.clone(),
            homepage: f.doc.homepage.clone(),
            backend: "tap".into(),
            tags: vec![f.spec.tap()],
        }
    }

    pub async fn info(&self, name: &str) -> Result<Package> {
        Ok(Self::package(&Self::fetch(name).await?))
    }

    /// The version the tap's formula declares now (strict: errors, never a
    /// stale answer).
    pub async fn latest_version(&self, name: &str) -> Result<String> {
        Ok(self.info(name).await?.version)
    }

    /// Formulae of registered taps whose name contains `query`. Taps on the
    /// default GitHub base are listed through the contents API; any tap is
    /// also asked for a formula named exactly `query`.
    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<Package>> {
        let q = query.trim().to_ascii_lowercase();
        let mut hits = Vec::new();
        for tap in load()? {
            let Some((owner, repo)) = tap.name.split_once('/') else {
                continue;
            };
            let mut names = Vec::new();
            if tap.url == default_base(owner, repo) {
                names = list_github_formulae(owner, repo).await.unwrap_or_default();
            }
            names.retain(|n| q.is_empty() || n.contains(&q));
            if !q.is_empty() && !names.contains(&q) && valid_part(&q) {
                names.push(q.clone());
            }
            names.sort();
            names.dedup();
            for formula in names {
                if hits.len() >= limit.max(1) {
                    break;
                }
                let spec = format!("{owner}/{repo}/{formula}");
                match Self::fetch(&spec).await {
                    Ok(f) => hits.push(Self::package(&f)),
                    Err(Error::NotFound(_)) => {}
                    Err(e) => tracing::warn!("tap {}: {formula}: {e}", tap.name),
                }
            }
        }
        Ok(hits)
    }

    pub async fn install(&self, name: &str, opts: &InstallOptions) -> Result<InstallOutcome> {
        let fetched = Self::fetch(name).await?;
        let version = fetched.json["versions"]["stable"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if let Some(req) = &opts.version
            && req.trim() != version
        {
            return Err(Error::Unsupported(format!(
                "tap {} publishes {} {version} only; cannot install it at {}",
                fetched.spec.tap(),
                fetched.spec.formula,
                req.trim()
            )));
        }
        let mut json = fetched.json;
        align_ghcr_bottles(&fetched.doc, &fetched.spec.formula, &mut json).await?;
        let wants_source = opts.build_from_source || !has_bottle(&json);
        if wants_source && let Some(why) = fetched.doc.source_build_refusal() {
            return Err(Error::Unsupported(format!(
                "{} has no bottle for this host and cannot be built from source: {why}",
                fetched.spec.display()
            )));
        }
        crate::brew::BrewBackend::with_tap(
            &fetched.spec.ledger_name(),
            &fetched.spec.formula,
            json,
        )?
        .install_tap_formula(opts)
        .await
    }
}

/// True when the formula JSON lists any bottle.
fn has_bottle(json: &serde_json::Value) -> bool {
    json["bottle"]["stable"]["files"]
        .as_object()
        .is_some_and(|f| !f.is_empty())
}

/// Formula names at the top of `Formula/` and `HomebrewFormula/` of a GitHub
/// tap repository. Letter-sharded directories are not descended into.
async fn list_github_formulae(owner: &str, repo: &str) -> Result<Vec<String>> {
    let api = std::env::var("MACA_GITHUB_API")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://api.github.com".to_string());
    let mut names = Vec::new();
    for dir in ["Formula", "HomebrewFormula"] {
        let url = format!("{api}/repos/{owner}/homebrew-{repo}/contents/{dir}");
        let Ok(bytes) = install::download(&url).await else {
            continue;
        };
        let Ok(entries) = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes) else {
            continue;
        };
        for e in entries {
            if let Some(n) = e["name"].as_str().and_then(|n| n.strip_suffix(".rb")) {
                names.push(n.to_ascii_lowercase());
            }
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r##"
class Hello < Formula
  desc "Prints hello"
  homepage "https://example.test/hello"
  url "https://example.test/src/hello-2.1.0.tar.gz"
  sha256 "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
  license "MIT"
  revision 1

  depends_on "pcre2"
  depends_on "cmake" => :build
  depends_on "pkgconf" => :build
  uses_from_macos "zlib"

  bottle do
    root_url "https://example.test/bottles"
    rebuild 2
    sha256 cellar: :any, arm64_sonoma: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    sha256 cellar: :any_skip_relocation, x86_64_linux: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
    sha256 all: "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
  end

  def install
    system "cmake", "-S", ".", "-B", "build"
    (buildpath/"x").write <<~EOS
      end
      depends_on "ghost"
      bottle do
    EOS
    system "cmake", "--install", "build"
  end

  test do
    assert_match "hello", shell_output("#{bin}/hello")
  end
end
"##;

    #[test]
    fn parses_the_declarative_subset_and_ignores_install_bodies_and_heredocs() {
        let f = parse_formula(SAMPLE);
        assert_eq!(f.desc, "Prints hello");
        assert_eq!(
            f.url.as_deref(),
            Some("https://example.test/src/hello-2.1.0.tar.gz")
        );
        assert_eq!(f.revision, 1);
        assert_eq!(
            f.deps,
            vec!["pcre2".to_string()],
            "build-only deps are skipped"
        );
        assert_eq!(f.uses_from_macos, vec!["zlib".to_string()]);
        assert_eq!(
            f.bottle_root.as_deref(),
            Some("https://example.test/bottles")
        );
        assert_eq!(f.rebuild, 2);
        assert_eq!(
            f.bottles.keys().cloned().collect::<Vec<_>>(),
            vec!["all", "arm64_sonoma", "x86_64_linux"]
        );
        assert!(
            f.blockers.is_empty() && f.source_blockers.is_empty(),
            "{f:?}"
        );
        assert_eq!(f.full_version().unwrap(), "2.1.0_1");
    }

    #[test]
    fn builds_api_json_with_bottle_urls_that_name_rebuild_and_revision() {
        let f = parse_formula(SAMPLE);
        let json = f.to_api_json("hello", "o--r--hello").unwrap();
        assert_eq!(json["name"], "o--r--hello");
        assert_eq!(json["versions"]["stable"], "2.1.0_1");
        assert_eq!(
            json["bottle"]["stable"]["files"]["arm64_sonoma"]["url"],
            "https://example.test/bottles/hello-2.1.0_1.arm64_sonoma.bottle.2.tar.gz"
        );
        assert_eq!(json["dependencies"], serde_json::json!(["pcre2"]));
        assert_eq!(json["urls"]["stable"]["checksum"], "a".repeat(64));
    }

    #[test]
    fn old_style_bottle_hashes_are_read() {
        let f = parse_formula(
            "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  bottle do\n    root_url \"https://x.test/b\"\n    sha256 \"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\" => :sonoma\n  end\nend\n",
        );
        assert_eq!(f.bottles.get("sonoma").map(String::len), Some(64));
    }

    #[test]
    fn unsupported_constructs_are_named_not_guessed() {
        let interpolated =
            parse_formula("class A < Formula\n  url \"https://x.test/a-#{version}.tar.gz\"\nend\n");
        assert!(!interpolated.blockers.is_empty());
        let err = interpolated
            .to_api_json("a", "o--r--a")
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a plain string"), "{err}");

        let conditional = parse_formula(
            "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  on_sonoma do\n    depends_on \"zlib\"\n  end\nend\n",
        );
        assert!(conditional.blockers.iter().any(|b| b.contains("on_sonoma")));

        let other_tap = parse_formula(
            "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  depends_on \"user/tap/dep\"\nend\n",
        );
        assert!(other_tap.blockers.iter().any(|b| b.contains("another tap")));

        let with_resource = parse_formula(
            "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  sha256 \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n  resource \"r\" do\n    url \"https://x.test/r.tar.gz\"\n  end\nend\n",
        );
        assert!(with_resource.blockers.is_empty());
        assert!(
            with_resource
                .source_build_refusal()
                .unwrap()
                .contains("resource")
        );
        assert!(with_resource.url.as_deref() == Some("https://x.test/a-1.0.tar.gz"));
    }

    fn host<'a>(os: &'a str, arch: &'a str) -> FormulaHost<'a> {
        FormulaHost {
            os,
            arch,
            codename: None,
        }
    }

    fn formula_on(text: &str, os: &str, arch: &str) -> RubyFormula {
        parse_formula_for(text, host(os, arch))
    }

    #[test]
    fn on_linux_dependencies_apply_only_on_linux() {
        let text = "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  sha256 \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n  on_linux do\n    depends_on \"zlib\"\n    depends_on \"cmake\" => :build\n    uses_from_macos \"curl\"\n  end\nend\n";
        let linux = formula_on(text, "linux", "arm64");
        assert!(linux.blockers.is_empty(), "{linux:?}");
        assert!(linux.source_blockers.is_empty(), "{linux:?}");
        assert_eq!(linux.deps, vec!["zlib".to_string()]);
        assert_eq!(linux.uses_from_macos, vec!["curl".to_string()]);
        let macos = formula_on(text, "macos", "arm64");
        assert!(macos.deps.is_empty(), "{macos:?}");
        assert!(macos.uses_from_macos.is_empty(), "{macos:?}");
        assert!(macos.blockers.is_empty() && macos.source_blockers.is_empty());
    }

    #[test]
    fn nested_on_macos_and_on_arm_both_have_to_match() {
        let text = "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  on_macos do\n    on_arm do\n      depends_on \"foo\"\n    end\n    on_intel do\n      depends_on \"bar\"\n    end\n  end\nend\n";
        assert_eq!(
            formula_on(text, "macos", "arm64").deps,
            vec!["foo".to_string()]
        );
        assert_eq!(
            formula_on(text, "macos", "x86_64").deps,
            vec!["bar".to_string()]
        );
        assert!(formula_on(text, "linux", "arm64").deps.is_empty());
    }

    #[test]
    fn a_matching_on_block_source_blocks_only_when_it_does_more_than_depend() {
        let deps_only = "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  sha256 \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n  on_linux do\n    depends_on \"zlib\"\n  end\nend\n";
        let linux = formula_on(deps_only, "linux", "x86_64");
        assert!(linux.source_build_refusal().is_none(), "{linux:?}");
        let with_url = "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  sha256 \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n  on_linux do\n    url \"https://x.test/linux-1.0.tar.gz\"\n    depends_on \"zlib\"\n  end\nend\n";
        let refused = formula_on(with_url, "linux", "arm64");
        assert_eq!(refused.deps, vec!["zlib".to_string()]);
        assert!(
            refused.source_build_refusal().unwrap().contains("on_linux"),
            "{refused:?}"
        );
        assert_eq!(
            refused.url.as_deref(),
            Some("https://x.test/a-1.0.tar.gz"),
            "a url inside on_linux does not replace the top-level url"
        );
        let elsewhere = formula_on(with_url, "macos", "arm64");
        assert!(elsewhere.source_build_refusal().is_none(), "{elsewhere:?}");
        assert!(elsewhere.deps.is_empty());
    }

    #[test]
    fn a_ghcr_bottle_root_becomes_a_blob_url() {
        let sha = "e".repeat(64);
        let f = parse_formula(&format!(
            "class A < Formula\n  url \"https://x.test/a-1.0.tar.gz\"\n  bottle do\n    root_url \"https://ghcr.io/v2/o/t\"\n    sha256 arm64_sonoma: \"{sha}\"\n  end\nend\n",
        ));
        let json = f.to_api_json("php@8.4", "o--r--php@8.4").unwrap();
        assert_eq!(
            json["bottle"]["stable"]["files"]["arm64_sonoma"]["url"],
            format!("https://ghcr.io/v2/o/t/php/8.4/blobs/sha256:{sha}")
        );
        assert_eq!(
            json["bottle"]["stable"]["files"]["arm64_sonoma"]["sha256"],
            sha
        );
    }

    #[test]
    fn an_image_index_selects_one_tag_and_drops_a_missing_one() {
        let sha = "a".repeat(64);
        let other = "b".repeat(64);
        let index = serde_json::json!({
            "schemaVersion": 2,
            "manifests": [
                {
                    "digest": format!("sha256:{other}"),
                    "annotations": {
                        "org.opencontainers.image.ref.name": "1.8.2.arm64_golden_gate.1",
                        "sh.brew.bottle.digest": sha
                    }
                },
                {
                    "annotations": {
                        "org.opencontainers.image.ref.name": "1.8.2.arm64_tahoe.1",
                        "sh.brew.bottle.digest": other
                    }
                }
            ]
        });
        assert_eq!(
            bottle_digest_from_index(&index, "1.8.2", 1, "arm64_golden_gate").as_deref(),
            Some(sha.as_str())
        );
        assert_eq!(bottle_digest_from_index(&index, "1.8.2", 1, "sonoma"), None);
        let mut files = serde_json::Map::new();
        files.insert(
            "arm64_golden_gate".into(),
            serde_json::json!({"url": "old", "sha256": other}),
        );
        files.insert(
            "sonoma".into(),
            serde_json::json!({"url": "old-intel", "sha256": other}),
        );
        apply_index_digests(
            &mut files,
            &index,
            "https://ghcr.io/v2/homebrew/core",
            "jq",
            "1.8.2",
            1,
        );
        assert_eq!(files.len(), 1);
        assert_eq!(
            files["arm64_golden_gate"]["url"],
            format!("https://ghcr.io/v2/homebrew/core/jq/blobs/sha256:{sha}")
        );
        assert!(files.get("sonoma").is_none());
    }

    #[test]
    fn versions_come_from_the_url_when_not_declared() {
        assert_eq!(
            version_from_url("https://x.test/foo-1.2.3.tar.gz").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            version_from_url("https://github.com/o/r/archive/refs/tags/v4.5.zip").as_deref(),
            Some("4.5")
        );
        assert_eq!(version_from_url("https://x.test/download").as_deref(), None);
        let none = parse_formula("class A < Formula\n  desc \"x\"\nend\n");
        assert!(none.full_version().is_err());
    }

    #[test]
    fn spec_parsing_accepts_both_forms_and_rejects_ambiguous_ones() {
        let s = TapSpec::parse("Owner/repo/Tool").unwrap();
        assert_eq!(s.ledger_name(), "owner--repo--tool");
        assert_eq!(s.tap(), "Owner/repo");
        assert_eq!(TapSpec::parse("owner--repo--tool").unwrap().formula, "tool");
        for bad in [
            "owner/repo",
            "a/b/c/d",
            "a//c",
            "a/b/..",
            "a--b/c/d",
            "",
            "ripgrep",
        ] {
            assert!(TapSpec::parse(bad).is_none(), "{bad}");
        }
    }
}
