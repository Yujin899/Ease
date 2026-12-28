//! Window eligibility filtering. Ensures Ease never touches Smooth, system shells,
//! overlays, dialogs, or fullscreen games/videos.

use crate::config::{Config, CornerStyle, WindowMode, WindowRule};
use ease_shapes::IRect;

/// Pure snapshot of a window's properties used for filtering decisions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowInfo {
    /// Executable filename or full path. Normalized to lowercase basename during checks.
    pub exe_name: String,
    pub class_name: String,
    pub title: String,
    pub visible: bool,
    pub cloaked: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub has_thickframe: bool,
    pub has_caption: bool,
    pub is_popup: bool,
    pub is_toolwindow: bool,
    pub is_noactivate: bool,
    pub is_click_through: bool,
    pub is_appwindow: bool,
    pub has_owner: bool,
    pub window_rect: IRect,
    pub monitor_rect: IRect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoreReason {
    SelfOrSmooth,
    SystemClass,
    HiddenOrCloaked,
    OverlayStyle,
    OwnedDialog,
    NotResizable,
    Fullscreen,
    UserExcluded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Manage,
    Ignore(IgnoreReason),
}

fn exe_basename(path_or_name: &str) -> &str {
    path_or_name
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(path_or_name)
}

fn is_system_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "XamlExplorerHostIslandWindow"
            | "IslandWindow"
            | "Windows.UI.Core.CoreWindow"
            | "ForegroundStaging"
            | "MultitaskingViewFrame"
    )
}

/// Mirrors Smooth's proven fullscreen check (`platform/src/wins.rs::is_fullscreen_window`):
/// handles borderless fullscreen games and maximized browser fullscreen videos without
/// mistaking normal maximized windows for fullscreen apps.
pub fn is_fullscreen_window(info: &WindowInfo) -> bool {
    if is_system_class(&info.class_name) {
        return false;
    }
    if info.maximized && (info.has_thickframe || info.has_caption)
        || info.has_thickframe && !info.is_popup
    {
        return false;
    }
    let (r, q) = (info.window_rect, info.monitor_rect);
    !q.is_empty() && r.left <= q.left && r.top <= q.top && r.right >= q.right && r.bottom >= q.bottom
}

/// Effective per-window behavior and visual overrides after merging `config` defaults,
/// legacy exclusions, and the first matching `[[window_rules]]` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRule {
    pub mode: WindowMode,
    pub corner_style: CornerStyle,
    pub active_border_color: Option<String>,
    pub inactive_border_color: Option<String>,
}

fn rule_matches(rule: &WindowRule, exe: &str, info: &WindowInfo) -> bool {
    let has_matcher = rule.exe.is_some() || rule.class.is_some() || rule.title_contains.is_some();
    if !has_matcher {
        return false;
    }
    if let Some(ref want_exe) = rule.exe {
        if !exe_basename(want_exe).eq_ignore_ascii_case(exe) {
            return false;
        }
    }
    if let Some(ref want_class) = rule.class {
        if want_class != &info.class_name {
            return false;
        }
    }
    if let Some(ref needle) = rule.title_contains {
        if needle.is_empty()
            || !info
                .title
                .to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase())
        {
            return false;
        }
    }
    true
}

/// Resolve the effective rule for a window. Legacy `exclude_exes` / `exclude_classes` are
/// checked first as implicit `mode = "ignore"` rules; otherwise the first matching entry in
/// `config.window_rules` wins.
pub fn resolve_rule(info: &WindowInfo, config: &Config) -> ResolvedRule {
    let exe = exe_basename(&info.exe_name).to_ascii_lowercase();
    let legacy_excluded = config
        .exclude_exes
        .iter()
        .any(|e| exe_basename(e).eq_ignore_ascii_case(&exe))
        || config.exclude_classes.iter().any(|c| c == &info.class_name);

    if legacy_excluded {
        return ResolvedRule {
            mode: WindowMode::Ignore,
            corner_style: config.corner_style,
            active_border_color: None,
            inactive_border_color: None,
        };
    }

    if let Some(rule) = config.window_rules.iter().find(|r| rule_matches(r, &exe, info)) {
        return ResolvedRule {
            mode: rule.mode.unwrap_or(WindowMode::Manage),
            corner_style: rule.corner_style.unwrap_or(config.corner_style),
            active_border_color: rule.active_border_color.clone(),
            inactive_border_color: rule.inactive_border_color.clone(),
        };
    }

    ResolvedRule {
        mode: WindowMode::Manage,
        corner_style: config.corner_style,
        active_border_color: None,
        inactive_border_color: None,
    }
}

/// Decide whether Ease should manage (pad / round / border) this window.
pub fn classify(info: &WindowInfo, config: &Config) -> Decision {
    let exe = exe_basename(&info.exe_name).to_ascii_lowercase();
    if matches!(exe.as_str(), "smooth.exe" | "ease.exe") {
        return Decision::Ignore(IgnoreReason::SelfOrSmooth);
    }

    if is_system_class(&info.class_name) {
        return Decision::Ignore(IgnoreReason::SystemClass);
    }

    if !info.visible || info.cloaked || info.minimized {
        return Decision::Ignore(IgnoreReason::HiddenOrCloaked);
    }

    if info.is_click_through {
        return Decision::Ignore(IgnoreReason::OverlayStyle);
    }

    if !info.is_appwindow && (info.is_toolwindow || info.is_noactivate) {
        return Decision::Ignore(IgnoreReason::OverlayStyle);
    }

    if !info.is_appwindow && info.has_owner {
        return Decision::Ignore(IgnoreReason::OwnedDialog);
    }

    if is_fullscreen_window(info) {
        return Decision::Ignore(IgnoreReason::Fullscreen);
    }

    if !info.has_thickframe {
        return Decision::Ignore(IgnoreReason::NotResizable);
    }

    if resolve_rule(info, config).mode == WindowMode::Ignore {
        return Decision::Ignore(IgnoreReason::UserExcluded);
    }

    Decision::Manage
}

#[cfg(test)]
mod tests {
    use super::*;
    use ease_shapes::irect;

    fn normal_window() -> WindowInfo {
        WindowInfo {
            exe_name: r"C:\Program Files\Brave\brave.exe".to_string(),
            class_name: "Chrome_WidgetWin_1".to_string(),
            title: "GitHub - Brave".to_string(),
            visible: true,
            cloaked: false,
            minimized: false,
            maximized: false,
            has_thickframe: true,
            has_caption: true,
            is_popup: false,
            is_toolwindow: false,
            is_noactivate: false,
            is_click_through: false,
            is_appwindow: false,
            has_owner: false,
            window_rect: irect(100, 100, 1200, 800),
            monitor_rect: irect(0, 0, 1920, 1080),
        }
    }

    #[test]
    fn manages_normal_app_window() {
        assert_eq!(classify(&normal_window(), &Config::default()), Decision::Manage);
    }

    #[test]
    fn ignores_smooth_and_ease_case_insensitively() {
        let mut w = normal_window();
        w.exe_name = r"C:\Users\me\AppData\Local\Smooth\Smooth.EXE".to_string();
        assert_eq!(classify(&w, &Config::default()), Decision::Ignore(IgnoreReason::SelfOrSmooth));

        w.exe_name = "ease.exe".to_string();
        assert_eq!(classify(&w, &Config::default()), Decision::Ignore(IgnoreReason::SelfOrSmooth));
    }

    #[test]
    fn ignores_system_classes_overlays_and_owned_dialogs() {
        let cfg = Config::default();

        let mut sys = normal_window();
        sys.class_name = "Shell_TrayWnd".to_string();
        assert_eq!(classify(&sys, &cfg), Decision::Ignore(IgnoreReason::SystemClass));

        let mut tool = normal_window();
        tool.is_toolwindow = true;
        assert_eq!(classify(&tool, &cfg), Decision::Ignore(IgnoreReason::OverlayStyle));

        let mut noact = normal_window();
        noact.is_noactivate = true;
        assert_eq!(classify(&noact, &cfg), Decision::Ignore(IgnoreReason::OverlayStyle));

        let mut click = normal_window();
        click.is_click_through = true;
        assert_eq!(classify(&click, &cfg), Decision::Ignore(IgnoreReason::OverlayStyle));

        let mut owned = normal_window();
        owned.has_owner = true;
        assert_eq!(classify(&owned, &cfg), Decision::Ignore(IgnoreReason::OwnedDialog));

        let mut forced = owned;
        forced.is_appwindow = true;
        assert_eq!(classify(&forced, &cfg), Decision::Manage);
    }

    #[test]
    fn distinguishes_fullscreen_from_maximized_normal_windows() {
        let cfg = Config::default();

        let mut max_normal = normal_window();
        max_normal.maximized = true;
        max_normal.window_rect = irect(-7, -7, 1927, 1087);
        assert!(!is_fullscreen_window(&max_normal));
        assert_eq!(classify(&max_normal, &cfg), Decision::Manage);

        let mut game = normal_window();
        game.has_thickframe = false;
        game.has_caption = false;
        game.is_popup = true;
        game.window_rect = irect(0, 0, 1920, 1080);
        assert!(is_fullscreen_window(&game));
        assert_eq!(classify(&game, &cfg), Decision::Ignore(IgnoreReason::Fullscreen));

        let mut video = normal_window();
        video.maximized = true;
        video.has_thickframe = false;
        video.has_caption = false;
        video.window_rect = irect(0, 0, 1920, 1080);
        assert!(is_fullscreen_window(&video));
        assert_eq!(classify(&video, &cfg), Decision::Ignore(IgnoreReason::Fullscreen));
    }

    #[test]
    fn ignores_user_exclusions_and_non_resizable() {
        let mut cfg = Config::default();
        cfg.exclude_exes.push("vlc.exe".to_string());
        cfg.exclude_classes.push("MyDialog".to_string());

        let mut w = normal_window();
        w.exe_name = r"C:\Apps\VLC\VLC.exe".to_string();
        assert_eq!(classify(&w, &cfg), Decision::Ignore(IgnoreReason::UserExcluded));

        let mut c = normal_window();
        c.class_name = "MyDialog".to_string();
        assert_eq!(classify(&c, &cfg), Decision::Ignore(IgnoreReason::UserExcluded));

        let mut fixed = normal_window();
        fixed.has_thickframe = false;
        assert_eq!(classify(&fixed, &cfg), Decision::Ignore(IgnoreReason::NotResizable));
    }

    #[test]
    fn resolves_window_rules_with_precedence_and_matchers() {
        let mut cfg = Config::default();
        // Empty rule must be ignored.
        cfg.window_rules.push(WindowRule::default());
        // Combined AND rule matches only when all specified fields match.
        cfg.window_rules.push(WindowRule {
            exe: Some("brave.exe".to_string()),
            class: Some("Chrome_WidgetWin_1".to_string()),
            title_contains: Some("github".to_string()),
            mode: Some(WindowMode::Float),
            corner_style: Some(CornerStyle::RoundSmall),
            active_border_color: Some("#ff00aa".to_string()),
            inactive_border_color: Some("#222222".to_string()),
        });
        // Later rule for same exe should not win if earlier rule matched.
        cfg.window_rules.push(WindowRule {
            exe: Some("brave.exe".to_string()),
            mode: Some(WindowMode::Ignore),
            ..Default::default()
        });

        let gh = normal_window();
        let r = resolve_rule(&gh, &cfg);
        assert_eq!(r.mode, WindowMode::Float);
        assert_eq!(r.corner_style, CornerStyle::RoundSmall);
        assert_eq!(r.active_border_color.as_deref(), Some("#ff00aa"));
        assert_eq!(r.inactive_border_color.as_deref(), Some("#222222"));
        // Float mode is still classified as Manage (borders/rounding applied, layout skipped).
        assert_eq!(classify(&gh, &cfg), Decision::Manage);

        // Non-matching title skips first rule and hits second (Ignore).
        let mut other = normal_window();
        other.title = "Docs".to_string();
        assert_eq!(resolve_rule(&other, &cfg).mode, WindowMode::Ignore);
        assert_eq!(classify(&other, &cfg), Decision::Ignore(IgnoreReason::UserExcluded));

        // Legacy exclude_exes takes precedence over window_rules.
        cfg.exclude_exes.push("brave.exe".to_string());
        assert_eq!(resolve_rule(&gh, &cfg).mode, WindowMode::Ignore);
        assert_eq!(classify(&gh, &cfg), Decision::Ignore(IgnoreReason::UserExcluded));
    }
}
