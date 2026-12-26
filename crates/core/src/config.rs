//! User configuration for Ease (`config.toml`).

use ease_motion::{Motion, Speed, Style};
use ease_shapes::{rgb, Color};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderStyle {
    /// Subtle Apple-like neutral cool-grey 1px native DWM hairline.
    #[default]
    GlassRim,
    /// Native DWM hairline gently tinted from the desktop wallpaper (matches Smooth).
    WallpaperAccent,
    /// Explicit colours from `active_border_color` / `inactive_border_color`.
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionStyleConfig {
    #[default]
    Springy,
    Calm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionSpeedConfig {
    Relaxed,
    #[default]
    Normal,
    Snappy,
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
    /// Active window native DWM border hex colour (used when `border_style = "custom"`).
    pub active_border_color: String,
    /// Inactive window native DWM border hex colour (used when `border_style = "custom"`).
    pub inactive_border_color: String,
    pub soft_maximize: bool,
    pub pad_snapped: bool,
    pub motion_style: MotionStyleConfig,
    pub motion_speed: MotionSpeedConfig,
    /// Executable basenames to ignore (case-insensitive, e.g. `"vlc.exe"`).
    pub exclude_exes: Vec<String>,
    /// Window class names to ignore (exact match).
    pub exclude_classes: Vec<String>,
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
            border_style: BorderStyle::GlassRim,
            active_border_color: "#52525a".to_string(),
            inactive_border_color: "#2c2c30".to_string(),
            soft_maximize: true,
            pad_snapped: true,
            motion_style: MotionStyleConfig::Springy,
            motion_speed: MotionSpeedConfig::Normal,
            exclude_exes: Vec::new(),
            exclude_classes: Vec::new(),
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

    /// Resolve native Windows 11 `DWMWA_BORDER_COLOR` (`COLORREF`, `0x00BBGGRR`)
    /// for `(active_window, inactive_window)`.
    pub fn dwm_border_colorrefs(&self, wallpaper_accent: Option<Color>) -> (u32, u32) {
        let default_active = rgb(0x52525a);
        let default_inactive = rgb(0x2c2c30);
        let (active, inactive) = match self.border_style {
            BorderStyle::GlassRim => (default_active, default_inactive),
            BorderStyle::WallpaperAccent => match wallpaper_accent {
                Some(acc) => (rgb(0x3e3e44).mix(acc, 0.35), rgb(0x2a2a2e).mix(acc, 0.12)),
                None => (default_active, default_inactive),
            },
            BorderStyle::Custom => (
                Color::parse(&self.active_border_color).unwrap_or(default_active),
                Color::parse(&self.inactive_border_color).unwrap_or(default_inactive),
            ),
        };
        (active.colorref(), inactive.colorref())
    }

    pub fn motion(&self, reduced: bool) -> Motion {
        let style = match self.motion_style {
            MotionStyleConfig::Springy => Style::Springy,
            MotionStyleConfig::Calm => Style::Calm,
        };
        let speed = match self.motion_speed {
            MotionSpeedConfig::Relaxed => Speed::Relaxed,
            MotionSpeedConfig::Normal => Speed::Normal,
            MotionSpeedConfig::Snappy => Speed::Snappy,
        };
        Motion { style, speed, reduced }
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
            "outer_padding = 14\nborder_style = \"wallpaper_accent\"\ncompositor_border = true\n",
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
        let glass = Config::default();
        assert_eq!(glass.dwm_border_colorrefs(None), (0x005a_5252, 0x0030_2c2c));

        let wall = Config {
            border_style: BorderStyle::WallpaperAccent,
            ..Default::default()
        };
        let (a, i) = wall.dwm_border_colorrefs(Some(rgb(0x4080ff)));
        assert_ne!(a, i);
        assert_ne!(a, 0x005a_5252);

        let custom = Config {
            border_style: BorderStyle::Custom,
            active_border_color: "#112233".to_string(),
            inactive_border_color: "#445566".to_string(),
            ..Default::default()
        };
        assert_eq!(custom.dwm_border_colorrefs(None), (0x0033_2211, 0x0066_5544));
    }

    #[test]
    fn motion_respects_config_and_reduced_flag() {
        let cfg = Config {
            motion_style: MotionStyleConfig::Calm,
            motion_speed: MotionSpeedConfig::Snappy,
            ..Default::default()
        };
        let m = cfg.motion(false);
        assert_eq!(m.style, Style::Calm);
        assert_eq!(m.speed, Speed::Snappy);
        assert_eq!(m.open_rise().unwrap().overshoot(), 0.0);
        assert!(cfg.motion(true).open_rise().is_none());
        assert!(cfg.motion(true).focus_pulse().is_zero());
    }
}
