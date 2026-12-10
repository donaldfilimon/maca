//! Customizable TUI themes for `maca tui`.
//!
//! Shared spec: `abbey/docs/plans/2026-12-10-theme-layout-spec.md` — preset
//! names mirror the web/TUI vocabulary (abbey, neutral, ocean, plum, sand,
//! mono). The `maca` preset reproduces the original hard-coded palette
//! exactly, so default rendering is unchanged.
//!
//! Resolution: `MACA_TUI_THEME` / `MACA_TUI_ACCENT` env vars; `NO_COLOR`
//! (any value) selects mono unless `MACA_TUI_THEME` is set explicitly.
//! `th()` returns the process-wide current theme set once by [`init`] in
//! `run()`; before init (tests, helpers) it returns the `maca` preset.

use std::sync::OnceLock;

use ratatui::style::Color;

/// One resolved palette. Field roles match the pre-theme constants:
/// ink/panel are backgrounds, line borders, amber titles/accents, mint
/// success/accents, clay alerts, fog secondary text, paper primary text,
/// select highlight background, library/plugin package-kind chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub ink: Color,
    pub panel: Color,
    pub line: Color,
    pub amber: Color,
    pub mint: Color,
    pub clay: Color,
    pub fog: Color,
    pub paper: Color,
    pub select: Color,
    pub library: Color,
    pub plugin: Color,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

/// The original hard-coded palette (default preset).
pub const MACA: Theme = Theme {
    ink: rgb(10, 14, 16),
    panel: rgb(18, 26, 30),
    line: rgb(58, 82, 74),
    amber: rgb(232, 168, 74),
    mint: rgb(125, 206, 160),
    clay: rgb(212, 120, 90),
    fog: rgb(154, 167, 162),
    paper: rgb(231, 239, 233),
    select: rgb(46, 74, 64),
    library: rgb(126, 168, 214),
    plugin: rgb(186, 152, 214),
};

const RESET: Color = Color::Reset;

/// No-color palette (NO_COLOR / mono preset).
pub const MONO: Theme = Theme {
    ink: RESET,
    panel: RESET,
    line: RESET,
    amber: RESET,
    mint: RESET,
    clay: RESET,
    fog: RESET,
    paper: RESET,
    select: RESET,
    library: RESET,
    plugin: RESET,
};

fn with_accents(base: Theme, amber: Color, mint: Color, line: Color, select: Color) -> Theme {
    Theme {
        amber,
        mint,
        line,
        select,
        ..base
    }
}

/// Named presets. Accent-family fields (amber/mint/line/select) follow the
/// shared-spec accent; structural colors stay at the maca values.
pub fn preset(name: &str) -> Option<Theme> {
    match name.trim().to_ascii_lowercase().as_str() {
        "maca" | "default" => Some(MACA),
        "abbey" | "abbey-pine" | "pine" => Some(with_accents(
            MACA,
            rgb(0x73, 0xba, 0xa2),
            rgb(0x73, 0xba, 0xa2),
            rgb(0x2f, 0x6b, 0x58),
            rgb(0x1d, 0x3a, 0x33),
        )),
        "neutral" => Some(with_accents(
            MACA,
            rgb(0xe5, 0xe5, 0xe5),
            rgb(0xe5, 0xe5, 0xe5),
            rgb(0x52, 0x52, 0x52),
            rgb(0x26, 0x26, 0x26),
        )),
        "ocean" => Some(with_accents(
            MACA,
            rgb(0x6e, 0xc3, 0xdd),
            rgb(0x6e, 0xc3, 0xdd),
            rgb(0x2a, 0x5a, 0x6b),
            rgb(0x14, 0x33, 0x3d),
        )),
        "plum" | "abi-plum" => Some(with_accents(
            MACA,
            rgb(0xc0, 0x91, 0xd1),
            rgb(0xc0, 0x91, 0xd1),
            rgb(0x5b, 0x3a, 0x66),
            rgb(0x2c, 0x1f, 0x33),
        )),
        "sand" | "sandstone" => Some(with_accents(
            MACA,
            rgb(0xe0, 0xaa, 0x5e),
            rgb(0xe0, 0xaa, 0x5e),
            rgb(0x6b, 0x4d, 0x24),
            rgb(0x33, 0x26, 0x12),
        )),
        "mono" | "high-contrast" => Some(MONO),
        _ => None,
    }
}

/// Parse a `#rrggbb` (or bare `rrggbb`) accent override.
pub fn color_from_hex(hex: &str) -> Option<Color> {
    let bare = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if bare.len() != 6 || !bare.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(bare, 16).ok()?;
    Some(Color::Rgb(
        ((n >> 16) & 0xff) as u8,
        ((n >> 8) & 0xff) as u8,
        (n & 0xff) as u8,
    ))
}

/// Pure resolution core (env reading lives in [`Theme::from_env`]).
pub fn resolve(
    preset_name: Option<&str>,
    accent_hex: Option<&str>,
    no_color: bool,
) -> Result<Theme, String> {
    let mut theme = match preset_name {
        Some(name) => preset(name).ok_or_else(|| {
            format!(
                "invalid MACA_TUI_THEME '{name}': expected maca, abbey, neutral, ocean, plum, sand, or mono"
            )
        })?,
        None if no_color => MONO,
        None => MACA,
    };
    if let Some(hex) = accent_hex {
        let accent = color_from_hex(hex)
            .ok_or_else(|| format!("invalid MACA_TUI_ACCENT '{hex}': expected #rrggbb"))?;
        theme.amber = accent;
        theme.mint = accent;
    }
    Ok(theme)
}

impl Theme {
    /// Resolve from `MACA_TUI_THEME` / `MACA_TUI_ACCENT` / `NO_COLOR`.
    pub fn from_env() -> Result<Self, String> {
        resolve(
            env_nonempty("MACA_TUI_THEME").as_deref(),
            env_nonempty("MACA_TUI_ACCENT").as_deref(),
            std::env::var_os("NO_COLOR").is_some(),
        )
    }
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.trim().is_empty())
}

static CURRENT: OnceLock<Theme> = OnceLock::new();

/// Install the process-wide theme (called once by `tui::run`).
pub fn init(theme: Theme) {
    let _ = CURRENT.set(theme);
}

/// The active theme (preset `maca` until [`init`] runs).
pub fn th() -> Theme {
    CURRENT.get().copied().unwrap_or(MACA)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maca_preset_reproduces_legacy_palette() {
        assert_eq!(preset("maca"), Some(MACA));
        assert_eq!(MACA.ink, rgb(10, 14, 16));
        assert_eq!(MACA.panel, rgb(18, 26, 30));
        assert_eq!(MACA.amber, rgb(232, 168, 74));
        assert_eq!(MACA.library, rgb(126, 168, 214));
        assert_eq!(MACA.plugin, rgb(186, 152, 214));
    }

    #[test]
    fn spec_preset_names_parse() {
        for name in ["abbey", "neutral", "ocean", "plum", "sand", "mono"] {
            assert!(preset(name).is_some(), "{name}");
        }
        assert_eq!(preset("Abbey-Pine"), preset("abbey"));
        assert_eq!(preset("nope"), None);
    }

    #[test]
    fn spec_presets_remap_accents_only() {
        let ocean = preset("ocean").unwrap();
        assert_eq!(ocean.amber, rgb(0x6e, 0xc3, 0xdd));
        assert_eq!(ocean.mint, rgb(0x6e, 0xc3, 0xdd));
        assert_eq!(ocean.ink, MACA.ink);
        assert_eq!(ocean.fog, MACA.fog);
    }

    #[test]
    fn mono_is_all_reset() {
        assert_eq!(preset("mono"), Some(MONO));
        assert_eq!(MONO.amber, Color::Reset);
        assert_eq!(MONO.select, Color::Reset);
    }

    #[test]
    fn resolve_precedence_and_errors() {
        assert_eq!(resolve(None, None, false).unwrap(), MACA);
        assert_eq!(resolve(None, None, true).unwrap(), MONO);
        assert_eq!(
            resolve(Some("ocean"), None, true).unwrap().amber,
            rgb(0x6e, 0xc3, 0xdd)
        );
        let custom = resolve(Some("abbey"), Some("#ff8800"), false).unwrap();
        assert_eq!(custom.amber, rgb(0xff, 0x88, 0x00));
        assert_eq!(custom.mint, rgb(0xff, 0x88, 0x00));
        assert!(resolve(Some("bogus"), None, false).is_err());
        assert!(resolve(None, Some("#xyzxyz"), false).is_err());
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(color_from_hex("#73baa2"), Some(rgb(115, 186, 162)));
        assert_eq!(color_from_hex("73BAA2"), Some(rgb(115, 186, 162)));
        assert_eq!(color_from_hex("#123"), None);
        assert_eq!(color_from_hex(""), None);
    }
}
