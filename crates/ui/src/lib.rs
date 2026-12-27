//! Native Windows 11 liquid-glass UI for Ease (Settings window & right-click tray menu).
//!
//! Built on `Windows.UI.Composition` (`HostBackdropBrush` + saturation + gradient tint + luminous
//! top-lit rim + soft contact shadow) and Direct2D/DirectWrite on WARP so the UI loads on demand
//! and drops back to 0% CPU when closed.

mod controls;
mod effect;
mod gfx;
mod glass;
pub mod menu;
pub mod settings;
pub mod update;

use ease_core::{Config, Release, UiTheme, Version};
use ease_platform::wallpaper;
use ease_shapes::{rgb, Color, Palette};
use std::path::PathBuf;

/// Actions sent from the UI thread back to the Ease daemon's message window.
#[derive(Clone, Debug)]
pub struct HostBridge {
    pub daemon_hwnd: isize,
    pub reload_msg: u32,
    pub toggle_pause_msg: u32,
    pub open_settings_msg: u32,
    pub open_update_msg: u32,
    pub check_update_msg: u32,
    pub install_update_msg: u32,
    pub quit_msg: u32,
    pub config_path: PathBuf,
    pub version: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum UpdateStage {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading(f32),
    Applying,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct UpdateInfo {
    pub stage: UpdateStage,
    pub release: Option<Release>,
}

impl UpdateInfo {
    pub fn newer(&self) -> Option<&Release> {
        self.release.as_ref().filter(|r| r.version > Version::own())
    }
}

/// Resolve the live Smooth-compatible liquid-glass palette from `config`, wallpaper, and Windows theme.
pub fn resolve_palette(config: &Config) -> (Palette, Option<Color>, Option<Color>) {
    let wall = wallpaper::accent_color();
    let sys = wallpaper::system_accent_color();
    let dark = match config.ui_theme {
        UiTheme::Auto => wallpaper::system_uses_dark_theme(),
        UiTheme::Dark => true,
        UiTheme::Light => false,
    };
    let accent = wall.or(sys).unwrap_or_else(|| rgb(0x6c8cff));
    let strength = if dark { 0.72 } else { 0.74 };
    (Palette::new(dark, accent, strength), wall, sys)
}

/// Write `config` atomically to `path` (temp file + rename) so concurrent reads never see partial TOML.
pub fn save_config_atomic(path: &std::path::Path, config: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, config.to_toml())?;
    if std::fs::rename(&tmp, path).is_err() {
        std::fs::write(path, config.to_toml())?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}
