//! User configuration for Ease (`config.toml`).

use ease_shapes::{rgb, Color};
use serde::{Deserialize, Serialize};

/// Windows 11 `DWMWA_BORDER_COLOR` sentinel: hide the window border entirely.
pub const DWM_COLOR_NONE: u32 = 0xFFFF_FFFE;
/// Windows 11 `DWMWA_BORDER_COLOR` sentinel: use the system default border colour.
pub const DWM_COLOR_DEFAULT: u32 = 0xFFFF_FFFF;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CornerStyle {
    /// Standard Windows 11 rounded corners (`DWMWCP_ROUND`).
    #[default]
    Round,
    /// Subtle small rounding (`DWMWCP_ROUNDSMALL`).
    RoundSmall,
    /// Crisp square corners (`DWMWCP_DONOTROUND`).
    Square,
    /// Leave corner rounding to the app / Windows default (`DWMWCP_DEFAULT`).
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderStyle {
    /// Subtle Apple-like neutral cool-grey 1px native DWM hairline.
    GlassRim,
    /// Native DWM hairline tinted from the desktop wallpaper (matches Smooth).
    #[default]
    WallpaperAccent,
    /// Native DWM hairline tinted from the Windows Personalization accent colour.
    SystemAccent,
    /// Explicit colours from `active_border_color` / `inactive_border_color`.
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    /// Borders, rounding, soft-maximize, and snap padding (default).
    #[default]
    Manage,
    /// Borders and rounding only; skip soft-maximize and snap padding.
    Float,
    /// Do not touch this window at all (same as legacy exclusions).
    Ignore,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowRule {
    /// Case-insensitive executable basename match (e.g. `"spotify.exe"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    /// Exact window class match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Case-insensitive substring match against the window title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_contains: Option<String>,
    /// Behavior mode override (`"manage" | "float" | "ignore"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<WindowMode>,
    /// Native DWM corner rounding override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corner_style: Option<CornerStyle>,
    /// Active border override (`"none"`, `"default"`, or `#rrggbb`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_border_color: Option<String>,
    /// Inactive border override (`"none"`, `"default"`, or `#rrggbb`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inactive_border_color: Option<String>,
}

impl WindowRule {
    /// Returns `true` when this rule carries any manual corner or border colour overrides.
    pub fn has_visual_overrides(&self) -> bool {
        self.corner_style.is_some()
            || self.active_border_color.is_some()
            || self.inactive_border_color.is_some()
    }
}

fn exe_basename(path_or_name: &str) -> &str {
    path_or_name
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(path_or_name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiTheme {
    #[default]
    Auto,
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Outer margin inside Smooth's `rcWork` area, in logical pixels (at 96 DPI).
    pub outer_padding: i32,
    /// Optional per-side overrides (falling back to `outer_padding`).
    pub padding_top: Option<i32>,
    pub padding_bottom: Option<i32>,
    pub padding_left: Option<i32>,
    pub padding_right: Option<i32>,
    /// Inner gap between adjacent snapped windows, in logical pixels (at 96 DPI).
    pub snap_gap: i32,
    pub border_style: BorderStyle,
    /// Native Windows 11 corner rounding preference (`DWMWA_WINDOW_CORNER_PREFERENCE`).
    pub corner_style: CornerStyle,
    /// Active window native DWM border hex colour (used when `border_style = "custom"`).
    pub active_border_color: String,
    /// Inactive window native DWM border colour (`"none"`, `"default"`, or `#rrggbb`).
    pub inactive_border_color: String,
    pub soft_maximize: bool,
    pub pad_snapped: bool,
    /// Theme for the Ease Settings glass window.
    pub ui_theme: UiTheme,
    /// Executable basenames to ignore (case-insensitive, e.g. `"vlc.exe"`).
    pub exclude_exes: Vec<String>,
    /// Window class names to ignore (exact match).
    pub exclude_classes: Vec<String>,
    /// Per-window behavior and visual overrides (first matching rule wins).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub window_rules: Vec<WindowRule>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            outer_padding: 10,
            padding_top: None,
            padding_bottom: None,
            padding_left: None,
            padding_right: None,
            snap_gap: 8,
            border_style: BorderStyle::WallpaperAccent,
            corner_style: CornerStyle::Round,
            active_border_color: "#6e6e78".to_string(),
            inactive_border_color: "none".to_string(),
            soft_maximize: true,
            pad_snapped: true,
            ui_theme: UiTheme::Auto,
            exclude_exes: Vec::new(),
            exclude_classes: Vec::new(),
            window_rules: Vec::new(),
        }
    }
}

impl Config {
    pub fn parse(input: &str) -> Result<Config, toml::de::Error> {
        toml::from_str(input)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    pub fn resolved_outer_padding(&self) -> (i32, i32, i32, i32) {
        (
            self.padding_left.unwrap_or(self.outer_padding),
            self.padding_top.unwrap_or(self.outer_padding),
            self.padding_right.unwrap_or(self.outer_padding),
            self.padding_bottom.unwrap_or(self.outer_padding),
        )
    }

    /// Parse a border colour string (`"none"`, `"default"`, or `#rrggbb`) into a
    /// `DWMWA_BORDER_COLOR` value, falling back to `fallback` if invalid.
    pub fn parse_border_colorref(spec: &str, fallback: u32) -> u32 {
        let trimmed = spec.trim();
        if trimmed.eq_ignore_ascii_case("none") {
            DWM_COLOR_NONE
        } else if trimmed.eq_ignore_ascii_case("default") {
            DWM_COLOR_DEFAULT
        } else {
            Color::parse(trimmed).map_or(fallback, |c| c.colorref())
        }
    }

    /// Resolve native Windows 11 `DWMWA_BORDER_COLOR` (`COLORREF`, `0x00BBGGRR`, or DWM sentinel)
    /// for `(active_window, inactive_window)`.
    pub fn dwm_border_colorrefs(&self, wallpaper_accent: Option<Color>, system_accent: Option<Color>) -> (u32, u32) {
        let default_active = rgb(0x6e6e78);
        let fallback_inactive = rgb(0x2a2a2e).colorref();
        let active = match self.border_style {
            BorderStyle::WallpaperAccent => wallpaper_accent
                .or(system_accent)
                .map_or(default_active, |acc| acc.mix(Color::WHITE, 0.24))
                .colorref(),
            BorderStyle::SystemAccent => system_accent
                .map_or(default_active, |acc| acc.mix(Color::WHITE, 0.24))
                .colorref(),
            BorderStyle::GlassRim => default_active.colorref(),
            BorderStyle::Custom => {
                Self::parse_border_colorref(&self.active_border_color, default_active.colorref())
            }
        };
        let inactive = Self::parse_border_colorref(&self.inactive_border_color, fallback_inactive);
        (active, inactive)
    }

    /// Resolve `(active, inactive)` `DWMWA_BORDER_COLOR` values for a window after applying any
    /// per-rule border colour overrides.
    pub fn resolve_dwm_colors(
        &self,
        rule: &crate::filter::ResolvedRule,
        wallpaper_accent: Option<Color>,
        system_accent: Option<Color>,
    ) -> (u32, u32) {
        let (base_active, base_inactive) = self.dwm_border_colorrefs(wallpaper_accent, system_accent);
        let active = rule
            .active_border_color
            .as_deref()
            .map_or(base_active, |spec| Self::parse_border_colorref(spec, base_active));
        let inactive = rule
            .inactive_border_color
            .as_deref()
            .map_or(base_inactive, |spec| Self::parse_border_colorref(spec, base_inactive));
        (active, inactive)
    }

    /// Resolve the simple per-app mode shown in Settings (`exclude_exes` or exe-only rule).
    pub fn app_mode(&self, exe: &str) -> WindowMode {
        let key = exe_basename(exe);
        if self
            .exclude_exes
            .iter()
            .any(|e| exe_basename(e).eq_ignore_ascii_case(key))
        {
            return WindowMode::Ignore;
        }
        if let Some(rule) = self.window_rules.iter().find(|r| {
            r.class.is_none()
                && r.title_contains.is_none()
                && r.exe
                    .as_deref()
                    .is_some_and(|e| exe_basename(e).eq_ignore_ascii_case(key))
        }) {
            return rule.mode.unwrap_or(WindowMode::Manage);
        }
        WindowMode::Manage
    }

    /// Set the simple per-app mode from Settings while keeping `exclude_exes` and
    /// `window_rules` cleanly synced without clobbering manual visual overrides or
    /// class/title-scoped rules.
    pub fn set_app_mode(&mut self, exe: &str, mode: WindowMode) {
        let key = exe_basename(exe);
        self.exclude_exes
            .retain(|e| !exe_basename(e).eq_ignore_ascii_case(key));

        let pos = self.window_rules.iter().position(|r| {
            r.class.is_none()
                && r.title_contains.is_none()
                && r.exe
                    .as_deref()
                    .is_some_and(|e| exe_basename(e).eq_ignore_ascii_case(key))
        });

        match pos {
            Some(idx) => {
                if mode == WindowMode::Manage {
                    if self.window_rules[idx].has_visual_overrides() {
                        self.window_rules[idx].mode = None;
                    } else {
                        self.window_rules.remove(idx);
                    }
                } else {
                    self.window_rules[idx].mode = Some(mode);
                }
            }
            None if mode != WindowMode::Manage => {
                self.window_rules.push(WindowRule {
                    exe: Some(key.to_string()),
                    mode: Some(mode),
                    ..Default::default()
                });
            }
            None => {}
        }
    }

    /// Return deduplicated, sorted executable basenames with a saved `Float` or `Ignore`
    /// setting from either legacy `exclude_exes` or exe-only `window_rules`.
    pub fn saved_app_exes(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push_unique = |raw: &str| {
            let base = exe_basename(raw);
            if !base.is_empty() && !out.iter().any(|existing| existing.eq_ignore_ascii_case(base)) {
                out.push(base.to_string());
            }
        };
        for ex in &self.exclude_exes {
            push_unique(ex);
        }
        for rule in &self.window_rules {
            if rule.class.is_none()
                && rule.title_contains.is_none()
                && matches!(rule.mode, Some(WindowMode::Float | WindowMode::Ignore))
            {
                if let Some(ref exe) = rule.exe {
                    push_unique(exe);
                }
            }
        }
        out.sort_by_key(|a| a.to_ascii_lowercase());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_round_trips_toml() {
        let cfg = Config::default();
        let text = cfg.to_toml();
        let parsed = Config::parse(&text).expect("round trip should succeed");
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn partial_and_legacy_toml_keys_parse_cleanly() {
        let cfg = Config::parse(
            "outer_padding = 14\nborder_style = \"wallpaper_accent\"\ncompositor_border = true\nmotion_style = \"springy\"\nmotion_speed = \"normal\"\n",
        )
        .unwrap();
        assert_eq!(cfg.outer_padding, 14);
        assert_eq!(cfg.border_style, BorderStyle::WallpaperAccent);
        assert_eq!(cfg.snap_gap, 8);
        assert!(cfg.soft_maximize);
        assert!(cfg.pad_snapped);
    }

    #[test]
    fn dwm_border_colorrefs_resolve_for_each_style() {
        let def = Config::default();
        assert_eq!(def.border_style, BorderStyle::WallpaperAccent);
        assert_eq!(def.corner_style, CornerStyle::Round);
        let (wa, wi) = def.dwm_border_colorrefs(Some(rgb(0x4080ff)), None);
        assert_ne!(wa, wi);
        assert_ne!(wa, rgb(0x6e6e78).colorref());
        assert_eq!(wi, DWM_COLOR_NONE);
        // Falls back to system accent when wallpaper is greyscale.
        let (fb, _) = def.dwm_border_colorrefs(None, Some(rgb(0x20a080)));
        assert_ne!(fb, rgb(0x6e6e78).colorref());

        let sys = Config {
            border_style: BorderStyle::SystemAccent,
            inactive_border_color: "#2c2c30".to_string(),
            ..Default::default()
        };
        let (sa, si) = sys.dwm_border_colorrefs(None, Some(rgb(0x4080ff)));
        assert_ne!(sa, si);
        assert_ne!(sa, rgb(0x6e6e78).colorref());
        assert_eq!(si, 0x0030_2c2c);

        let glass = Config {
            border_style: BorderStyle::GlassRim,
            inactive_border_color: "#2c2c30".to_string(),
            ..Default::default()
        };
        assert_eq!(glass.dwm_border_colorrefs(None, None), (0x0078_6e6e, 0x0030_2c2c));

        let custom = Config {
            border_style: BorderStyle::Custom,
            active_border_color: "#112233".to_string(),
            inactive_border_color: "#445566".to_string(),
            ..Default::default()
        };
        assert_eq!(custom.dwm_border_colorrefs(None, None), (0x0033_2211, 0x0066_5544));

        // Legacy v0.2.0 config with explicit inactive hex preserves grey rim.
        let legacy = Config::parse("inactive_border_color = \"#2c2c30\"\n").unwrap();
        assert_eq!(legacy.dwm_border_colorrefs(None, None).1, 0x0030_2c2c);
    }

    #[test]
    fn parse_border_colorref_supports_sentinels_and_hex() {
        let fb = 0x002e_2a2a;
        assert_eq!(Config::parse_border_colorref("none", fb), DWM_COLOR_NONE);
        assert_eq!(Config::parse_border_colorref(" NONE ", fb), DWM_COLOR_NONE);
        assert_eq!(Config::parse_border_colorref("default", fb), DWM_COLOR_DEFAULT);
        assert_eq!(Config::parse_border_colorref("Default", fb), DWM_COLOR_DEFAULT);
        assert_eq!(Config::parse_border_colorref("#112233", fb), 0x0033_2211);
        assert_eq!(Config::parse_border_colorref("invalid", fb), fb);
    }

    #[test]
    fn corner_style_round_trips_toml() {
        for (cs, expected) in [
            (CornerStyle::Round, "round"),
            (CornerStyle::RoundSmall, "round_small"),
            (CornerStyle::Square, "square"),
            (CornerStyle::Default, "default"),
        ] {
            let cfg = Config {
                corner_style: cs,
                ..Default::default()
            };
            let toml = cfg.to_toml();
            assert!(toml.contains(&format!("corner_style = \"{expected}\"")));
            assert_eq!(Config::parse(&toml).unwrap().corner_style, cs);
        }
    }

    #[test]
    fn window_rules_round_trip_and_resolve_color_overrides() {
        let input = r##"
[[window_rules]]
exe = "spotify.exe"
mode = "float"
corner_style = "square"
active_border_color = "#11aa22"
inactive_border_color = "none"
"##;
        let cfg = Config::parse(input).unwrap();
        assert_eq!(cfg.window_rules.len(), 1);
        let serialized = cfg.to_toml();
        let reparsed = Config::parse(&serialized).unwrap();
        assert_eq!(reparsed, cfg);

        let info = crate::filter::WindowInfo {
            exe_name: r"C:\Apps\Spotify.exe".to_string(),
            visible: true,
            has_thickframe: true,
            ..Default::default()
        };
        let rule = crate::filter::resolve_rule(&info, &cfg);
        assert_eq!(rule.mode, WindowMode::Float);
        assert_eq!(rule.corner_style, CornerStyle::Square);
        let (a, i) = cfg.resolve_dwm_colors(&rule, None, None);
        assert_eq!(a, 0x0022_aa11);
        assert_eq!(i, DWM_COLOR_NONE);
    }

    #[test]
    fn set_app_mode_syncs_exclude_exes_and_preserves_overrides() {
        let mut cfg = Config {
            exclude_exes: vec!["vlc.exe".to_string()],
            window_rules: vec![
                // Manual visual overrides on Spotify must survive switching back to Manage.
                WindowRule {
                    exe: Some("spotify.exe".to_string()),
                    mode: Some(WindowMode::Float),
                    corner_style: Some(CornerStyle::RoundSmall),
                    active_border_color: Some("#1db954".to_string()),
                    ..Default::default()
                },
                // Scoped rule for brave.exe must not be touched by exe-only updates.
                WindowRule {
                    exe: Some("brave.exe".to_string()),
                    title_contains: Some("meet".to_string()),
                    mode: Some(WindowMode::Float),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        assert_eq!(cfg.app_mode(r"C:\Apps\VLC.exe"), WindowMode::Ignore);
        assert_eq!(cfg.app_mode("spotify.exe"), WindowMode::Float);
        assert_eq!(cfg.app_mode("brave.exe"), WindowMode::Manage);

        // Migrating legacy exclude_exes -> Float removes it from exclude_exes and adds a rule.
        cfg.set_app_mode("VLC.exe", WindowMode::Float);
        assert!(cfg.exclude_exes.is_empty());
        assert_eq!(cfg.app_mode("vlc.exe"), WindowMode::Float);

        // Manage -> Float -> Ignore -> Manage removes redundant rule when no overrides exist.
        cfg.set_app_mode("vlc.exe", WindowMode::Ignore);
        assert_eq!(cfg.app_mode("vlc.exe"), WindowMode::Ignore);
        cfg.set_app_mode("vlc.exe", WindowMode::Manage);
        assert_eq!(cfg.app_mode("vlc.exe"), WindowMode::Manage);
        assert!(cfg.window_rules.iter().all(|r| r.exe.as_deref() != Some("VLC.exe") && r.exe.as_deref() != Some("vlc.exe")));

        // Switching Spotify back to Manage clears mode but keeps corner/border overrides.
        cfg.set_app_mode("spotify.exe", WindowMode::Manage);
        assert_eq!(cfg.app_mode("spotify.exe"), WindowMode::Manage);
        let sp = cfg.window_rules.iter().find(|r| r.exe.as_deref() == Some("spotify.exe")).unwrap();
        assert_eq!(sp.mode, None);
        assert_eq!(sp.corner_style, Some(CornerStyle::RoundSmall));
        assert_eq!(sp.active_border_color.as_deref(), Some("#1db954"));

        // Scoped brave.exe rule remains intact when setting exe-only brave.exe mode.
        cfg.set_app_mode("brave.exe", WindowMode::Ignore);
        assert_eq!(cfg.app_mode("brave.exe"), WindowMode::Ignore);
        assert!(cfg.window_rules.iter().any(|r| r.title_contains.as_deref() == Some("meet") && r.mode == Some(WindowMode::Float)));

        // saved_app_exes deduplicates legacy exclusions and exe-only Float/Ignore rules.
        cfg.exclude_exes.push("brave.exe".to_string());
        cfg.exclude_exes.push("discord.exe".to_string());
        assert_eq!(cfg.saved_app_exes(), vec!["brave.exe", "discord.exe"]);
    }
}
