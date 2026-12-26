//! User configuration for Ease (`config.toml`).

use ease_motion::{Motion, Speed, Style};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderStyle {
    /// Subtle Apple-like translucent glass hairline rim.
    #[default]
    GlassRim,
    /// Accent colour derived from the current wallpaper.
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
    /// Inner gap between adjacent snapped windows, in logical pixels (at 96 DPI).
    pub snap_gap: i32,
    /// Corner radius matching Windows 11 `DWMWCP_ROUND`, in logical pixels.
    pub corner_radius: f32,
    /// Hairline compositor border stroke thickness, in logical pixels.
    pub border_width: f32,
    pub border_style: BorderStyle,
    pub active_border_color: String,
    pub active_border_opacity: f32,
    pub inactive_border_color: String,
    pub inactive_border_opacity: f32,
    pub soft_maximize: bool,
    pub pad_snapped: bool,
    pub compositor_border: bool,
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
            snap_gap: 8,
            corner_radius: 8.0,
            border_width: 1.25,
            border_style: BorderStyle::GlassRim,
            active_border_color: "#ffffff".to_string(),
            active_border_opacity: 0.26,
            inactive_border_color: "#ffffff".to_string(),
            inactive_border_opacity: 0.08,
            soft_maximize: true,
            pad_snapped: true,
            compositor_border: true,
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
    fn partial_toml_uses_defaults() {
        let cfg = Config::parse("outer_padding = 14\nborder_style = \"wallpaper_accent\"\n").unwrap();
        assert_eq!(cfg.outer_padding, 14);
        assert_eq!(cfg.border_style, BorderStyle::WallpaperAccent);
        assert_eq!(cfg.snap_gap, 8);
        assert!(cfg.soft_maximize);
        assert!(cfg.pad_snapped);
        assert!(cfg.compositor_border);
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
        assert_eq!(m.border_move().unwrap().overshoot(), 0.0);
        assert!(cfg.motion(true).border_move().is_none());
    }
}
