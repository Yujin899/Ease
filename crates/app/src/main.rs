#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Ease daemon: Smooth-compatible native DWM rounded borders and DPI-aware window padding.

mod update;

use ease_core::{
    classify, detect_snap, fallback_restore_rect, is_nearly_full, needs_move, plan_window_rect, resolve_rule,
    scale_px, target_visible_rect_edges, Config, CornerStyle, Decision, Edges, ResolvedRule, SnapZone, WindowInfo,
    WindowMode,
};
use ease_platform::config_watch;
use ease_platform::events::{self, WinEvent};
use ease_platform::monitor;
use ease_platform::startup;
use ease_platform::tray::TrayIcon;
use ease_platform::wallpaper;
use ease_platform::window;
use ease_shapes::{Color, IRect};
use ease_ui::{HostBridge, UpdateInfo};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Console::{
    AttachConsole, SetConsoleCtrlHandler, ATTACH_PARENT_PROCESS, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW, KillTimer,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetTimer, TranslateMessage, MSG,
    SPI_SETDESKWALLPAPER, SPI_SETWORKAREA, WM_APP, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_ENDSESSION,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

const CLASS_NAME: PCWSTR = w!("EaseMessageWindow");
const WAKE_MSG: u32 = WM_APP + 1;
const RELOAD_MSG: u32 = WM_APP + 2;
const OPEN_SETTINGS_MSG: u32 = WM_APP + 3;
const TOGGLE_PAUSE_MSG: u32 = WM_APP + 4;
const OPEN_UPDATE_MSG: u32 = WM_APP + 5;
const CHECK_UPDATE_MSG: u32 = WM_APP + 6;
const INSTALL_UPDATE_MSG: u32 = WM_APP + 7;
const TRAY_MSG: u32 = WM_APP + 10;
const WM_DWMCOLORIZATIONCOLORCHANGED: u32 = 0x0320;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const SWEEP_TIMER_ID: usize = 1;
const UPDATE_INIT_TIMER_ID: usize = 2;
const UPDATE_POLL_TIMER_ID: usize = 3;
const RELAYOUT_TIMER_ID: usize = 4;
const SWEEP_DEBOUNCE_MS: u32 = 120;
const RELAYOUT_DEBOUNCE_MS: u32 = 450;
const UPDATE_INIT_DELAY_MS: u32 = 30_000;
const UPDATE_POLL_INTERVAL_MS: u32 = 6 * 60 * 60 * 1000;
const MOVE_COOLDOWN: Duration = Duration::from_millis(150);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const HELP: &str = "ease [option]
  (nothing)       start Ease, or open Settings if already running
  --settings      open the liquid-glass Settings window
  --update        check GitHub Releases and open the Update & Changelog window
  --install       install to %LOCALAPPDATA%\\Programs\\Ease, enable startup, and launch
  --uninstall     stop Ease, disable startup, remove installed copy, restore DWM defaults
  --startup       enable launching this executable with Windows
  --no-startup    disable launching Ease with Windows
  --verbose, -v   print diagnostic events to the attached console
  --reload        reload %LOCALAPPDATA%\\Ease\\config.toml in the running Ease instance
  --init-config   create default %LOCALAPPDATA%\\Ease\\config.toml if missing
  --quit          stop the running Ease instance and restore DWM defaults
  --restore       restore DWM corner/border defaults on all visible windows
  --version       print version
  --help, -h      show this help";

static MSG_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

fn config_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Ease").join("config.toml")
}

fn ensure_config_file() -> Option<PathBuf> {
    let path = config_path();
    if path.exists() {
        return Some(path);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, Config::default().to_toml());
    Some(path)
}

fn try_load_config(verbose: bool) -> Option<Config> {
    let path = ensure_config_file().unwrap_or_else(config_path);
    let text = std::fs::read_to_string(&path).ok()?;
    match Config::parse(&text) {
        Ok(cfg) => {
            if verbose {
                println!("[ease] loaded config from {}", path.display());
            }
            Some(cfg)
        }
        Err(err) => {
            eprintln!("[ease] invalid config at {}: {err}", path.display());
            None
        }
    }
}

fn load_config(verbose: bool) -> Config {
    try_load_config(verbose).unwrap_or_default()
}

#[derive(Default)]
struct WindowState {
    modified: bool,
    elevated_skip: bool,
    cooldown: Option<Instant>,
    soft_maximized: bool,
    placed_zone: Option<(SnapZone, IRect)>,
    pre_max_rect: Option<IRect>,
    restored_edges: Option<Edges>,
}

struct Engine {
    config: Config,
    verbose: bool,
    msg_hwnd: HWND,
    tray: TrayIcon,
    bridge: HostBridge,
    paused: Arc<AtomicBool>,
    update_info: Arc<Mutex<UpdateInfo>>,
    wallpaper_accent: Option<Color>,
    system_accent: Option<Color>,
    active_border: u32,
    inactive_border: u32,
    active_hwnd: isize,
    dragging_hwnd: Option<isize>,
    windows: HashMap<isize, WindowState>,
}

impl Engine {
    fn new(
        config: Config,
        verbose: bool,
        msg_hwnd: HWND,
        wallpaper_accent: Option<Color>,
        system_accent: Option<Color>,
    ) -> Self {
        let (active_border, inactive_border) = config.dwm_border_colorrefs(wallpaper_accent, system_accent);
        let tray = TrayIcon::new(msg_hwnd, TRAY_MSG, "Ease");
        let bridge = HostBridge {
            daemon_hwnd: window::id(msg_hwnd),
            reload_msg: RELOAD_MSG,
            toggle_pause_msg: TOGGLE_PAUSE_MSG,
            open_settings_msg: OPEN_SETTINGS_MSG,
            open_update_msg: OPEN_UPDATE_MSG,
            check_update_msg: CHECK_UPDATE_MSG,
            install_update_msg: INSTALL_UPDATE_MSG,
            quit_msg: WM_CLOSE,
            config_path: config_path(),
            version: concat!("v", env!("CARGO_PKG_VERSION")),
        };
        Self {
            config,
            verbose,
            msg_hwnd,
            tray,
            bridge,
            paused: Arc::new(AtomicBool::new(false)),
            update_info: Arc::new(Mutex::new(UpdateInfo::default())),
            wallpaper_accent,
            system_accent,
            active_border,
            inactive_border,
            active_hwnd: 0,
            dragging_hwnd: None,
            windows: HashMap::new(),
        }
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    fn open_settings(&self, close_if_open: bool) {
        ease_ui::menu::close_if_open();
        ease_ui::settings::toggle(
            self.bridge.clone(),
            self.paused.clone(),
            self.update_info.clone(),
            close_if_open,
        );
    }

    fn show_tray_menu(&self) {
        ease_ui::menu::show(
            self.bridge.clone(),
            self.paused.clone(),
            self.update_info.clone(),
        );
    }

    fn open_update_window(&self) {
        ease_ui::menu::close_if_open();
        ease_ui::update::open(self.bridge.clone(), self.update_info.clone());
    }

    fn check_updates(&self, auto_popup: bool) {
        update::check_async(
            window::id(self.msg_hwnd),
            OPEN_UPDATE_MSG,
            self.update_info.clone(),
            auto_popup,
            self.verbose,
        );
    }

    fn install_update(&self) {
        update::install_async(
            window::id(self.msg_hwnd),
            WM_CLOSE,
            self.update_info.clone(),
            self.verbose,
        );
    }

    fn toggle_pause(&mut self) {
        let now_paused = !self.is_paused();
        self.paused.store(now_paused, Ordering::Relaxed);
        if now_paused {
            self.restore_all();
            self.tray.set_tip("Ease (Paused)");
            if self.verbose {
                println!("[ease] paused");
            }
        } else {
            self.tray.set_tip("Ease");
            for st in self.windows.values_mut() {
                st.elevated_skip = false;
            }
            self.sweep_all();
            if self.verbose {
                println!("[ease] resumed");
            }
        }
        ease_ui::settings::notify_refresh();
    }

    fn readd_tray(&mut self) {
        let tip = if self.is_paused() { "Ease (Paused)" } else { "Ease" };
        self.tray.add(tip);
    }

    fn schedule_sweep(&self) {
        unsafe {
            let _ = SetTimer(Some(self.msg_hwnd), SWEEP_TIMER_ID, SWEEP_DEBOUNCE_MS, None);
        }
    }

    fn on_sweep_timer(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.msg_hwnd), SWEEP_TIMER_ID);
        }
        if self.dragging_hwnd.is_none() {
            self.sweep_all();
        }
    }

    fn schedule_relayout(&self) {
        unsafe {
            let _ = SetTimer(Some(self.msg_hwnd), RELAYOUT_TIMER_ID, RELAYOUT_DEBOUNCE_MS, None);
        }
    }

    fn on_relayout_timer(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.msg_hwnd), RELAYOUT_TIMER_ID);
        }
        if self.dragging_hwnd.is_none() {
            self.relayout_tracked(true);
            self.sweep_all();
        }
    }

    fn prune_dead(&mut self) {
        self.windows.retain(|&h, _| window::exists(h));
        if self.active_hwnd != 0 && !window::exists(self.active_hwnd) {
            self.active_hwnd = 0;
        }
        if self.dragging_hwnd.is_some_and(|h| !window::exists(h)) {
            self.dragging_hwnd = None;
        }
    }

    fn border_for(&self, h: isize) -> u32 {
        if h == self.active_hwnd {
            self.active_border
        } else {
            self.inactive_border
        }
    }

    fn style_for(&self, info: &WindowInfo, h: isize) -> (ResolvedRule, CornerStyle, u32) {
        let rule = resolve_rule(info, &self.config);
        let corner = rule.corner_style;
        let border = if rule.active_border_color.is_some() || rule.inactive_border_color.is_some() {
            let (a, i) = self
                .config
                .resolve_dwm_colors(&rule, self.wallpaper_accent, self.system_accent);
            if h == self.active_hwnd { a } else { i }
        } else {
            self.border_for(h)
        };
        (rule, corner, border)
    }

    fn padded_rect_for(&self, zone: SnapZone, work_area: IRect, dpi: u32) -> IRect {
        let (pl, pt, pr, pb) = self.config.resolved_outer_padding();
        let outer = (
            scale_px(pl, dpi),
            scale_px(pt, dpi),
            scale_px(pr, dpi),
            scale_px(pb, dpi),
        );
        let inner = scale_px(self.config.snap_gap, dpi);
        target_visible_rect_edges(zone, work_area, outer, inner)
    }

    fn max_padded_rect(&self, work_area: IRect, dpi: u32) -> IRect {
        self.padded_rect_for(SnapZone::Maximized, work_area, dpi)
    }

    fn process_window(&mut self, h: isize) {
        if self.is_paused()
            || h == 0
            || !window::exists(h)
            || self.windows.get(&h).is_some_and(|s| s.elevated_skip)
            || window::is_d3d_fullscreen()
        {
            return;
        }
        let Some(insp) = window::inspect(h) else {
            return;
        };
        if classify(&insp.info, &self.config) != Decision::Manage {
            return;
        }

        let (rule, corner, border) = self.style_for(&insp.info, h);
        if !window::apply_dwm_style(h, corner, Some(border)) {
            if self.verbose {
                println!("[ease] skip elevated/protected hwnd=0x{h:x} ({})", insp.info.exe_name);
            }
            self.windows.entry(h).or_default().elevated_skip = true;
            return;
        }
        self.windows.entry(h).or_default().modified = true;

        if rule.mode == WindowMode::Float {
            if let Some(st) = self.windows.get_mut(&h) {
                st.soft_maximized = false;
                st.placed_zone = None;
            }
            return;
        }

        let cooling = self
            .windows
            .get(&h)
            .and_then(|s| s.cooldown)
            .is_some_and(|t| t.elapsed() < MOVE_COOLDOWN);
        if cooling {
            return;
        }

        let max_vis = self.max_padded_rect(insp.monitor.work_area, insp.monitor.dpi);
        let tol = scale_px(14, insp.monitor.dpi);

        // Track floating geometry & true restored frame edges so un-maximize toggles cleanly.
        if !insp.info.maximized {
            let detected = detect_snap(insp.visible_rect, insp.monitor.work_area, false, tol);
            let target_opt = detected.map(|z| (z, self.padded_rect_for(z, insp.monitor.work_area, insp.monitor.dpi)));
            let st = self.windows.entry(h).or_default();
            st.restored_edges = Some(insp.edges);
            if !needs_move(insp.visible_rect, max_vis, tol) {
                st.soft_maximized = true;
                st.placed_zone = Some((SnapZone::Maximized, max_vis));
            } else if !insp.arranged && detected.is_none() {
                st.soft_maximized = false;
                if st
                    .placed_zone
                    .is_some_and(|(_, r)| needs_move(insp.visible_rect, r, 4))
                {
                    st.placed_zone = None;
                }
                if !is_nearly_full(insp.visible_rect, insp.monitor.work_area) {
                    st.pre_max_rect = Some(insp.visible_rect);
                }
            } else {
                st.soft_maximized = false;
                if let Some((zone, target)) = target_opt {
                    if !needs_move(insp.visible_rect, target, 4) {
                        st.placed_zone = Some((zone, target));
                    }
                }
            }
        } else if self.config.soft_maximize && self.windows.get(&h).is_some_and(|s| s.soft_maximized) {
            let (restore_vis, edges) = {
                let st = self.windows.entry(h).or_default();
                st.soft_maximized = false;
                st.placed_zone = None;
                let r = st
                    .pre_max_rect
                    .filter(|r| !is_nearly_full(*r, insp.monitor.work_area))
                    .unwrap_or_else(|| fallback_restore_rect(insp.monitor.work_area));
                let e = st.restored_edges.unwrap_or_default();
                (r, e)
            };
            // Second maximize click on a soft-maximized window -> native GPU DWM shrink restore.
            if window::restore_animated(h, restore_vis, edges) {
                self.windows.entry(h).or_default().cooldown = Some(Instant::now());
                let _ = window::apply_dwm_style(h, corner, Some(border));
                if self.verbose {
                    println!(
                        "[ease] un-maximized hwnd=0x{h:x} -> ({}, {}) {}x{}",
                        restore_vis.left,
                        restore_vis.top,
                        restore_vis.width(),
                        restore_vis.height()
                    );
                }
            } else {
                self.windows.entry(h).or_default().elevated_skip = true;
            }
            return;
        }

        if let Some((zone, target_vis, _target_win)) = plan_window_rect(
            insp.visible_rect,
            insp.monitor.work_area,
            insp.edges,
            insp.info.maximized,
            insp.arranged,
            insp.monitor.dpi,
            &self.config,
        ) {
            if window::soft_move(h, target_vis, insp.info.maximized, insp.arranged) {
                let _ = window::apply_dwm_style(h, corner, Some(border));
                let st = self.windows.entry(h).or_default();
                st.cooldown = Some(Instant::now());
                // Re-apply DWM rounding + border after SWP_FRAMECHANGED so corners stay rounded.
                st.soft_maximized = matches!(zone, SnapZone::Maximized);
                st.placed_zone = Some((zone, target_vis));
                if self.verbose {
                    println!(
                        "[ease] padded hwnd=0x{h:x} zone={zone:?} -> ({}, {}) {}x{}",
                        target_vis.left,
                        target_vis.top,
                        target_vis.width(),
                        target_vis.height()
                    );
                }
            } else {
                if self.verbose {
                    println!("[ease] soft_move denied hwnd=0x{h:x} ({})", insp.info.exe_name);
                }
                self.windows.entry(h).or_default().elevated_skip = true;
            }
        } else if insp.arranged && self.config.pad_snapped {
            // Custom-width Snap Assist split (e.g. 60/40): clear Windows' arranged flag in place
            // so DWM stops forcing sharp 0px corners.
            if window::soft_move(h, insp.visible_rect, false, true) {
                self.windows.entry(h).or_default().cooldown = Some(Instant::now());
                let _ = window::apply_dwm_style(h, corner, Some(border));
                if self.verbose {
                    println!(
                        "[ease] un-arranged custom snap hwnd=0x{h:x} ({})",
                        insp.info.exe_name
                    );
                }
            } else {
                self.windows.entry(h).or_default().elevated_skip = true;
            }
        }
    }

    fn on_movesize_end(&mut self, h: isize) {
        self.dragging_hwnd = None;
        if let Some(insp) = window::inspect(h) {
            if !insp.info.maximized {
                let tol = scale_px(14, insp.monitor.dpi);
                if detect_snap(insp.visible_rect, insp.monitor.work_area, false, tol).is_none() {
                    let st = self.windows.entry(h).or_default();
                    st.soft_maximized = false;
                    if !is_nearly_full(insp.visible_rect, insp.monitor.work_area) {
                        st.pre_max_rect = Some(insp.visible_rect);
                    }
                }
            }
        }
        // Sweep all visible windows so Snap Assist sibling windows get padded & rounded too.
        self.sweep_all();
    }

    fn sync_active_border(&mut self) {
        if self.is_paused() {
            return;
        }
        let fg = window::foreground();
        let next = if fg != 0 && !window::is_d3d_fullscreen() {
            window::inspect(fg)
                .filter(|insp| classify(&insp.info, &self.config) == Decision::Manage)
                .map_or(0, |_| fg)
        } else {
            0
        };

        let prev = self.active_hwnd;
        self.active_hwnd = next;

        if prev != 0
            && prev != next
            && self.windows.get(&prev).is_some_and(|s| s.modified)
            && window::exists(prev)
        {
            let (corner, border) = window::inspect(prev)
                .map(|insp| {
                    let (_, c, b) = self.style_for(&insp.info, prev);
                    (c, b)
                })
                .unwrap_or((self.config.corner_style, self.inactive_border));
            let _ = window::apply_dwm_style(prev, corner, Some(border));
        }
        // Always re-apply on the active window so apps that reset their DWM border/corners keep ours.
        if next != 0
            && !self.windows.get(&next).is_some_and(|s| s.elevated_skip)
            && window::exists(next)
        {
            let (corner, border) = window::inspect(next)
                .map(|insp| {
                    let (_, c, b) = self.style_for(&insp.info, next);
                    (c, b)
                })
                .unwrap_or((self.config.corner_style, self.active_border));
            if window::apply_dwm_style(next, corner, Some(border)) {
                self.windows.entry(next).or_default().modified = true;
            } else {
                self.windows.entry(next).or_default().elevated_skip = true;
            }
        }
    }

    fn forget(&mut self, h: isize) {
        self.windows.remove(&h);
        if self.dragging_hwnd == Some(h) {
            self.dragging_hwnd = None;
        }
        if self.active_hwnd == h {
            self.active_hwnd = 0;
        }
    }

    /// Re-pad windows that are still sitting in a zone Ease placed them in (e.g. after a
    /// `config.toml` padding/gap change or a display / Smooth work-area / power-resume change).
    fn relayout_tracked(&mut self, from_env_change: bool) {
        if self.is_paused() || window::is_d3d_fullscreen() {
            return;
        }
        let tracked: Vec<(isize, SnapZone, IRect)> = self
            .windows
            .iter()
            .filter_map(|(&h, s)| s.placed_zone.map(|(z, r)| (h, z, r)))
            .collect();
        for (h, zone, prev_rect) in tracked {
            if !window::exists(h) || self.windows.get(&h).is_some_and(|s| s.elevated_skip) {
                continue;
            }
            let Some(insp) = window::inspect(h) else {
                continue;
            };
            if classify(&insp.info, &self.config) != Decision::Manage || insp.info.minimized {
                continue;
            }
            let (rule, corner, border) = self.style_for(&insp.info, h);
            if rule.mode != WindowMode::Manage {
                continue;
            }
            // Only evict manually moved windows on config reload; during display / work-area /
            // sleep-wake changes Windows shifts windows first, so keep them tracked and re-pad.
            if !from_env_change && needs_move(insp.visible_rect, prev_rect, 6) {
                if let Some(st) = self.windows.get_mut(&h) {
                    st.placed_zone = None;
                }
                continue;
            }
            let enabled = match zone {
                SnapZone::Maximized => self.config.soft_maximize,
                _ => self.config.pad_snapped,
            };
            if !enabled {
                continue;
            }
            let target_vis = self.padded_rect_for(zone, insp.monitor.work_area, insp.monitor.dpi);
            if !target_vis.is_empty() && needs_move(insp.visible_rect, target_vis, 2) {
                if window::soft_move(h, target_vis, insp.info.maximized, insp.arranged) {
                    let _ = window::apply_dwm_style(h, corner, Some(border));
                    let st = self.windows.entry(h).or_default();
                    st.cooldown = Some(Instant::now());
                    st.placed_zone = Some((zone, target_vis));
                }
            }
        }
    }

    fn reload_config(&mut self) {
        let Some(next) = try_load_config(self.verbose) else {
            return;
        };
        if next == self.config {
            return;
        }
        self.config = next;
        let (a, i) = self
            .config
            .dwm_border_colorrefs(self.wallpaper_accent, self.system_accent);
        self.active_border = a;
        self.inactive_border = i;

        for st in self.windows.values_mut() {
            st.elevated_skip = false;
        }
        self.prune_dead();

        // Restore DWM defaults on any previously managed window that is now excluded.
        let existing: Vec<isize> = self
            .windows
            .iter()
            .filter_map(|(&h, s)| s.modified.then_some(h))
            .collect();
        for h in existing {
            if let Some(insp) = window::inspect(h) {
                if classify(&insp.info, &self.config) != Decision::Manage {
                    window::restore_dwm_style(h);
                    self.forget(h);
                }
            }
        }

        self.relayout_tracked(false);
        self.sweep_all();
        if self.verbose {
            println!(
                "[ease] reloaded config (style={:?}, outer_padding={}, snap_gap={})",
                self.config.border_style, self.config.outer_padding, self.config.snap_gap
            );
        }
    }

    fn sweep_all(&mut self) {
        if self.is_paused() {
            return;
        }
        self.prune_dead();
        self.active_hwnd = window::foreground();
        for h in window::enum_top_level() {
            self.process_window(h);
        }
        self.sync_active_border();
    }

    fn refresh_accents(&mut self) {
        self.wallpaper_accent = wallpaper::accent_color();
        self.system_accent = wallpaper::system_accent_color();
        let (a, i) = self
            .config
            .dwm_border_colorrefs(self.wallpaper_accent, self.system_accent);
        self.active_border = a;
        self.inactive_border = i;
        if self.verbose {
            println!(
                "[ease] accents updated (wallpaper={:?}, system={:?})",
                self.wallpaper_accent.map(|c| c.hex()),
                self.system_accent.map(|c| c.hex())
            );
        }
        let all: Vec<isize> = self
            .windows
            .iter()
            .filter_map(|(&h, s)| s.modified.then_some(h))
            .collect();
        for h in all {
            if window::exists(h) {
                let (corner, border) = window::inspect(h)
                    .map(|insp| {
                        let (_, c, b) = self.style_for(&insp.info, h);
                        (c, b)
                    })
                    .unwrap_or((self.config.corner_style, self.border_for(h)));
                let _ = window::apply_dwm_style(h, corner, Some(border));
            }
        }
        ease_ui::settings::notify_refresh();
    }

    fn restore_all(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.msg_hwnd), SWEEP_TIMER_ID);
            let _ = KillTimer(Some(self.msg_hwnd), RELAYOUT_TIMER_ID);
        }
        let mut count = 0usize;
        for (&h, st) in self.windows.iter_mut() {
            if st.modified {
                window::restore_dwm_style(h);
                st.modified = false;
                count += 1;
            }
        }
        if self.verbose {
            println!("[ease] restored DWM attributes on {count} window(s)");
        }
    }
}

thread_local! {
    static ENGINE: std::cell::RefCell<Option<Engine>> = const { std::cell::RefCell::new(None) };
    static EVENTS_RX: std::cell::RefCell<Option<Receiver<WinEvent>>> = const { std::cell::RefCell::new(None) };
}

fn drain_events() {
    let batch: Vec<WinEvent> = EVENTS_RX.with_borrow(|rx| {
        let Some(rx) = rx else { return Vec::new() };
        rx.try_iter().collect()
    });
    if batch.is_empty() {
        return;
    }
    ENGINE.with_borrow_mut(|engine| {
        let Some(engine) = engine else { return };
        let mut last_loc_hwnd: Option<isize> = None;
        let mut need_sweep = false;

        for ev in batch {
            match ev {
                WinEvent::Foreground(h) => {
                    engine.dragging_hwnd = None;
                    engine.sync_active_border();
                    engine.process_window(h);
                    need_sweep = true;
                }
                WinEvent::MoveSizeStart(h) => {
                    engine.dragging_hwnd = Some(h);
                }
                WinEvent::MoveSizeEnd(h) => {
                    engine.on_movesize_end(h);
                    need_sweep = true;
                }
                WinEvent::Shown(h) | WinEvent::MinimizeEnd(h) => {
                    engine.process_window(h);
                    need_sweep = true;
                }
                WinEvent::LocationChange(h) => {
                    last_loc_hwnd = Some(h);
                }
                WinEvent::MinimizeStart(_) => {
                    engine.sync_active_border();
                }
                WinEvent::Destroyed(h) => {
                    engine.forget(h);
                    engine.sync_active_border();
                }
            }
        }

        if let Some(h) = last_loc_hwnd {
            if engine.dragging_hwnd != Some(h) {
                engine.process_window(h);
                need_sweep = true;
            }
        }

        if need_sweep {
            engine.schedule_sweep();
        }
    });
}

unsafe extern "system" fn wnd_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WAKE_MSG => {
            drain_events();
            LRESULT(0)
        }
        RELOAD_MSG => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.reload_config();
                }
            });
            LRESULT(0)
        }
        OPEN_SETTINGS_MSG => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.open_settings(false);
                }
            });
            LRESULT(0)
        }
        TOGGLE_PAUSE_MSG => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.toggle_pause();
                }
            });
            LRESULT(0)
        }
        OPEN_UPDATE_MSG => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.open_update_window();
                }
            });
            LRESULT(0)
        }
        CHECK_UPDATE_MSG => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.check_updates(false);
                }
            });
            LRESULT(0)
        }
        INSTALL_UPDATE_MSG => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.install_update();
                }
            });
            LRESULT(0)
        }
        TRAY_MSG => {
            let ev = (l.0 & 0xffff) as u32;
            if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                ENGINE.with_borrow(|e| {
                    if let Some(e) = e {
                        e.open_settings(true);
                    }
                });
            } else if ev == WM_RBUTTONUP {
                ENGINE.with_borrow(|e| {
                    if let Some(e) = e {
                        e.show_tray_menu();
                    }
                });
            }
            LRESULT(0)
        }
        WM_TIMER if w.0 == SWEEP_TIMER_ID => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.on_sweep_timer();
                }
            });
            LRESULT(0)
        }
        WM_TIMER if w.0 == UPDATE_INIT_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(h), UPDATE_INIT_TIMER_ID);
                let _ = SetTimer(Some(h), UPDATE_POLL_TIMER_ID, UPDATE_POLL_INTERVAL_MS, None);
            }
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.check_updates(true);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if w.0 == UPDATE_POLL_TIMER_ID => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.check_updates(true);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if w.0 == RELAYOUT_TIMER_ID => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.on_relayout_timer();
                }
            });
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.schedule_relayout();
                }
            });
            LRESULT(0)
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETWORKAREA.0 as usize => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.schedule_relayout();
                }
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST if matches!(w.0, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) => {
            ENGINE.with_borrow(|e| {
                if let Some(e) = e {
                    e.schedule_relayout();
                }
            });
            LRESULT(0)
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER.0 as usize => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.refresh_accents();
                }
            });
            LRESULT(0)
        }
        WM_DWMCOLORIZATIONCOLORCHANGED => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.refresh_accents();
                }
            });
            LRESULT(0)
        }
        WM_ENDSESSION if w.0 != 0 => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.restore_all();
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(h);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            ease_ui::menu::close_if_open();
            ease_ui::settings::close_if_open();
            ease_ui::update::close_if_open();
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.tray.remove();
                    e.restore_all();
                }
            });
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ if msg != 0 && msg == TASKBAR_CREATED_MSG.load(Ordering::Relaxed) => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.readd_tray();
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, w, l) },
    }
}

unsafe extern "system" fn ctrl_handler(ctrl_type: u32) -> BOOL {
    if matches!(ctrl_type, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT) {
        let h = MSG_HWND.load(Ordering::Relaxed);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(Some(window::hwnd(h)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        return true.into();
    }
    false.into()
}

fn stop_running_and_wait(target_path: Option<&Path>) {
    if let Some(h) = find_existing() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(3) {
        let gone = find_existing().is_none();
        let unlocked = target_path
            .is_none_or(|p| !p.exists() || std::fs::OpenOptions::new().write(true).open(p).is_ok());
        if gone && unlocked {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn find_existing() -> Option<HWND> {
    unsafe { FindWindowW(CLASS_NAME, None).ok().filter(|h| !h.is_invalid()) }
}

fn create_message_window() -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        // Hidden top-level WS_POPUP (not HWND_MESSAGE) so we receive WM_DISPLAYCHANGE and WM_SETTINGCHANGE.
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS_NAME,
            w!("Ease"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

fn main() {
    monitor::set_dpi_aware();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "--verbose" || a == "-v");
    let wants_console = verbose
        || args.iter().any(|a| {
            matches!(
                a.as_str(),
                "--help"
                    | "-h"
                    | "/?"
                    | "--version"
                    | "--reload"
                    | "--init-config"
                    | "--install"
                    | "--uninstall"
                    | "--startup"
                    | "--no-startup"
            )
        });
    if wants_console {
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }

    if args.iter().any(|a| matches!(a.as_str(), "--help" | "-h" | "/?")) {
        println!("{HELP}");
        return;
    }

    if args.iter().any(|a| a == "--version") {
        println!("Ease {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if args.iter().any(|a| a == "--reload") {
        if let Some(h) = find_existing() {
            unsafe {
                let _ = PostMessageW(Some(h), RELOAD_MSG, WPARAM(0), LPARAM(0));
            }
            println!("[ease] reloaded config");
        } else {
            eprintln!("[ease] not running");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--init-config") {
        if let Some(p) = ensure_config_file() {
            println!("{}", p.display());
        }
        return;
    }

    if args.iter().any(|a| a == "--install") {
        let dest = startup::installed_exe();
        let current = std::env::current_exe().unwrap_or_default();
        stop_running_and_wait(Some(&dest));
        if current != dest {
            if let Err(err) = std::fs::create_dir_all(startup::install_dir())
                .and_then(|_| std::fs::copy(&current, &dest).map(|_| ()))
            {
                eprintln!("[ease] install failed: {err}");
                std::process::exit(1);
            }
        }
        if let Err(err) = startup::set_autostart(&dest, true) {
            eprintln!("[ease] failed to enable startup: {err}");
            std::process::exit(1);
        }
        if let Err(err) = Command::new(&dest).creation_flags(CREATE_NO_WINDOW).spawn() {
            eprintln!("[ease] installed, but failed to launch {}: {err}", dest.display());
            std::process::exit(1);
        }
        println!("[ease] installed and enabled startup: {}", dest.display());
        return;
    }

    if args.iter().any(|a| a == "--uninstall") {
        let dest = startup::installed_exe();
        let current = std::env::current_exe().unwrap_or_default();
        stop_running_and_wait(Some(&dest));
        let _ = startup::set_autostart(&dest, false);
        for h in window::enum_top_level() {
            window::restore_dwm_style(h);
        }
        if current != dest && dest.exists() {
            if let Err(err) = std::fs::remove_file(&dest) {
                eprintln!("[ease] failed to remove {}: {err}", dest.display());
            } else {
                let _ = std::fs::remove_dir(startup::install_dir());
            }
        }
        println!("[ease] uninstalled and removed startup entry");
        return;
    }

    if args.iter().any(|a| a == "--startup") {
        let current = std::env::current_exe().unwrap_or_default();
        if let Err(err) = startup::set_autostart(&current, true) {
            eprintln!("[ease] failed to enable startup: {err}");
            std::process::exit(1);
        }
        println!("[ease] startup enabled: {}", current.display());
        return;
    }

    if args.iter().any(|a| a == "--no-startup") {
        let current = std::env::current_exe().unwrap_or_default();
        if let Err(err) = startup::set_autostart(&current, false) {
            eprintln!("[ease] failed to disable startup: {err}");
            std::process::exit(1);
        }
        println!("[ease] startup disabled");
        return;
    }

    if args.iter().any(|a| a == "--quit") {
        stop_running_and_wait(None);
        return;
    }

    if args.iter().any(|a| a == "--restore") {
        let mut count = 0usize;
        for h in window::enum_top_level() {
            window::restore_dwm_style(h);
            count += 1;
        }
        if verbose {
            println!("[ease] restored DWM attributes across {count} visible window(s)");
        }
        return;
    }

    if args.first().is_some_and(|a| a == "--handover") {
        let old_pid = args.get(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let ver = args.get(2).map_or("", |s| s.as_str());
        update::run_handover(old_pid, ver, CLASS_NAME);
        return;
    }

    let open_settings_on_start = args.iter().any(|a| a == "--settings");
    let open_update_on_start = args.iter().any(|a| a == "--update");

    if let Some(existing) = find_existing() {
        unsafe {
            if open_update_on_start {
                let _ = PostMessageW(Some(existing), CHECK_UPDATE_MSG, WPARAM(0), LPARAM(0));
                let _ = PostMessageW(Some(existing), OPEN_UPDATE_MSG, WPARAM(0), LPARAM(0));
            } else {
                // Running `ease.exe` or `ease.exe --settings` while already running opens Settings.
                let _ = PostMessageW(Some(existing), OPEN_SETTINGS_MSG, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }

    update::clean_leftovers();

    TASKBAR_CREATED_MSG.store(
        unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        Ordering::Relaxed,
    );

    let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };

    let config = load_config(verbose);
    let msg_hwnd = match create_message_window() {
        Ok(h) => h,
        Err(err) => {
            eprintln!("[ease] failed to create message window: {err}");
            if com_ok {
                unsafe { CoUninitialize() };
            }
            std::process::exit(1);
        }
    };
    MSG_HWND.store(window::id(msg_hwnd), Ordering::Relaxed);
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }

    let accent = wallpaper::accent_color();
    let sys_accent = wallpaper::system_accent_color();
    if verbose {
        println!(
            "[ease] native DWM borders active (style={:?}, wallpaper={:?}, system={:?})",
            config.border_style,
            accent.map(|c| c.hex()),
            sys_accent.map(|c| c.hex())
        );
    }

    let mut engine = Engine::new(config, verbose, msg_hwnd, accent, sys_accent);
    engine.sweep_all();
    if open_update_on_start {
        engine.check_updates(false);
        engine.open_update_window();
    } else if open_settings_on_start {
        engine.open_settings(false);
    }
    unsafe {
        let _ = SetTimer(Some(msg_hwnd), UPDATE_INIT_TIMER_ID, UPDATE_INIT_DELAY_MS, None);
    }
    ENGINE.set(Some(engine));

    let (tx, rx) = mpsc::channel();
    EVENTS_RX.set(Some(rx));
    let main_tid = unsafe { GetCurrentThreadId() };
    events::watch(main_tid, WAKE_MSG, tx);
    if let Some(cfg_dir) = config_path().parent() {
        config_watch::watch_dir(cfg_dir.to_path_buf(), window::id(msg_hwnd), RELOAD_MSG);
    }

    if verbose {
        println!("[ease] running (Ctrl+C or `ease --quit` to exit)");
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WAKE_MSG {
                drain_events();
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    ENGINE.with_borrow_mut(|e| {
        if let Some(e) = e {
            e.restore_all();
        }
    });

    if com_ok {
        unsafe { CoUninitialize() };
    }
}
