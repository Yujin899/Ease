#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Ease daemon: Smooth-compatible native DWM rounded borders and DPI-aware window padding.

use ease_core::{
    classify, detect_snap, fallback_restore_rect, is_nearly_full, needs_move, plan_window_rect, scale_px,
    target_visible_rect_edges, Config, Decision, Edges, SnapZone,
};
use ease_platform::config_watch;
use ease_platform::events::{self, WinEvent};
use ease_platform::monitor;
use ease_platform::startup;
use ease_platform::wallpaper;
use ease_platform::window;
use ease_shapes::{Color, IRect};
use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver};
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
    PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, TranslateMessage, MSG, SPI_SETDESKWALLPAPER,
    SPI_SETWORKAREA, WM_APP, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const CLASS_NAME: PCWSTR = w!("EaseMessageWindow");
const WAKE_MSG: u32 = WM_APP + 1;
const RELOAD_MSG: u32 = WM_APP + 2;
const WM_DWMCOLORIZATIONCOLORCHANGED: u32 = 0x0320;
const SWEEP_TIMER_ID: usize = 1;
const SWEEP_DEBOUNCE_MS: u32 = 120;
const MOVE_COOLDOWN: Duration = Duration::from_millis(150);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const HELP: &str = "ease [option]
  (nothing)       start the background companion daemon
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

struct Engine {
    config: Config,
    verbose: bool,
    msg_hwnd: HWND,
    wallpaper_accent: Option<Color>,
    system_accent: Option<Color>,
    active_border: u32,
    inactive_border: u32,
    active_hwnd: isize,
    modified: HashSet<isize>,
    elevated_skip: HashSet<isize>,
    cooldown: HashMap<isize, Instant>,
    dragging_hwnd: Option<isize>,
    soft_maximized: HashSet<isize>,
    placed_zone: HashMap<isize, (SnapZone, IRect)>,
    pre_max_rect: HashMap<isize, IRect>,
    restored_edges: HashMap<isize, Edges>,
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
        Self {
            config,
            verbose,
            msg_hwnd,
            wallpaper_accent,
            system_accent,
            active_border,
            inactive_border,
            active_hwnd: 0,
            modified: HashSet::new(),
            elevated_skip: HashSet::new(),
            cooldown: HashMap::new(),
            dragging_hwnd: None,
            soft_maximized: HashSet::new(),
            placed_zone: HashMap::new(),
            pre_max_rect: HashMap::new(),
            restored_edges: HashMap::new(),
        }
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

    fn border_for(&self, h: isize) -> u32 {
        if h == self.active_hwnd {
            self.active_border
        } else {
            self.inactive_border
        }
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
        if h == 0 || !window::exists(h) || self.elevated_skip.contains(&h) || window::is_d3d_fullscreen() {
            return;
        }
        let Some(insp) = window::inspect(h) else {
            return;
        };
        if classify(&insp.info, &self.config) != Decision::Manage {
            return;
        }

        if !window::apply_dwm_style(h, Some(self.border_for(h))) {
            if self.verbose {
                println!("[ease] skip elevated/protected hwnd=0x{h:x} ({})", insp.info.exe_name);
            }
            self.elevated_skip.insert(h);
            return;
        }
        self.modified.insert(h);

        let cooling = self
            .cooldown
            .get(&h)
            .is_some_and(|t| t.elapsed() < MOVE_COOLDOWN);
        if cooling {
            return;
        }

        let max_vis = self.max_padded_rect(insp.monitor.work_area, insp.monitor.dpi);
        let tol = scale_px(14, insp.monitor.dpi);

        // Track floating geometry & true restored frame edges so un-maximize toggles cleanly.
        if !insp.info.maximized {
            self.restored_edges.insert(h, insp.edges);
            let detected = detect_snap(insp.visible_rect, insp.monitor.work_area, false, tol);
            if !needs_move(insp.visible_rect, max_vis, tol) {
                self.soft_maximized.insert(h);
                self.placed_zone.insert(h, (SnapZone::Maximized, max_vis));
            } else if !insp.arranged && detected.is_none() {
                self.soft_maximized.remove(&h);
                if self
                    .placed_zone
                    .get(&h)
                    .is_some_and(|(_, r)| needs_move(insp.visible_rect, *r, 4))
                {
                    self.placed_zone.remove(&h);
                }
                if !is_nearly_full(insp.visible_rect, insp.monitor.work_area) {
                    self.pre_max_rect.insert(h, insp.visible_rect);
                }
            } else {
                self.soft_maximized.remove(&h);
                if let Some(zone) = detected {
                    let target = self.padded_rect_for(zone, insp.monitor.work_area, insp.monitor.dpi);
                    if !needs_move(insp.visible_rect, target, 4) {
                        self.placed_zone.insert(h, (zone, target));
                    }
                }
            }
        } else if self.config.soft_maximize && self.soft_maximized.remove(&h) {
            self.placed_zone.remove(&h);
            // Second maximize click on a soft-maximized window -> native GPU DWM shrink restore.
            let restore_vis = self
                .pre_max_rect
                .get(&h)
                .copied()
                .filter(|r| !is_nearly_full(*r, insp.monitor.work_area))
                .unwrap_or_else(|| fallback_restore_rect(insp.monitor.work_area));
            let edges = self.restored_edges.get(&h).copied().unwrap_or_default();
            if window::restore_animated(h, restore_vis, edges) {
                self.cooldown.insert(h, Instant::now());
                let _ = window::apply_dwm_style(h, Some(self.border_for(h)));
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
                self.elevated_skip.insert(h);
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
                self.cooldown.insert(h, Instant::now());
                // Re-apply DWM rounding + border after SWP_FRAMECHANGED so corners stay rounded.
                let _ = window::apply_dwm_style(h, Some(self.border_for(h)));
                if matches!(zone, SnapZone::Maximized) {
                    self.soft_maximized.insert(h);
                } else {
                    self.soft_maximized.remove(&h);
                }
                self.placed_zone.insert(h, (zone, target_vis));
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
                self.elevated_skip.insert(h);
            }
        } else if insp.arranged && self.config.pad_snapped {
            // Custom-width Snap Assist split (e.g. 60/40): clear Windows' arranged flag in place
            // so DWM stops forcing sharp 0px corners.
            if window::soft_move(h, insp.visible_rect, false, true) {
                self.cooldown.insert(h, Instant::now());
                let _ = window::apply_dwm_style(h, Some(self.border_for(h)));
                if self.verbose {
                    println!(
                        "[ease] un-arranged custom snap hwnd=0x{h:x} ({})",
                        insp.info.exe_name
                    );
                }
            } else {
                self.elevated_skip.insert(h);
            }
        }
    }

    fn on_movesize_end(&mut self, h: isize) {
        self.dragging_hwnd = None;
        if let Some(insp) = window::inspect(h) {
            if !insp.info.maximized {
                let tol = scale_px(14, insp.monitor.dpi);
                if detect_snap(insp.visible_rect, insp.monitor.work_area, false, tol).is_none() {
                    self.soft_maximized.remove(&h);
                    if !is_nearly_full(insp.visible_rect, insp.monitor.work_area) {
                        self.pre_max_rect.insert(h, insp.visible_rect);
                    }
                }
            }
        }
        // Sweep all visible windows so Snap Assist sibling windows get padded & rounded too.
        self.sweep_all();
    }

    fn sync_active_border(&mut self) {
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

        if prev != 0 && prev != next && self.modified.contains(&prev) && window::exists(prev) {
            let _ = window::apply_dwm_style(prev, Some(self.inactive_border));
        }
        // Always re-apply on the active window so apps that reset their DWM border/corners keep ours.
        if next != 0 && !self.elevated_skip.contains(&next) && window::exists(next) {
            if window::apply_dwm_style(next, Some(self.active_border)) {
                self.modified.insert(next);
            } else {
                self.elevated_skip.insert(next);
            }
        }
    }

    fn forget(&mut self, h: isize) {
        self.modified.remove(&h);
        self.elevated_skip.remove(&h);
        self.cooldown.remove(&h);
        self.soft_maximized.remove(&h);
        self.placed_zone.remove(&h);
        self.pre_max_rect.remove(&h);
        self.restored_edges.remove(&h);
        if self.dragging_hwnd == Some(h) {
            self.dragging_hwnd = None;
        }
        if self.active_hwnd == h {
            self.active_hwnd = 0;
        }
    }

    /// Re-pad windows that are still sitting in a zone Ease placed them in (e.g. after a
    /// `config.toml` padding/gap change or a display / Smooth work-area change).
    fn relayout_tracked(&mut self) {
        if window::is_d3d_fullscreen() {
            return;
        }
        let tracked: Vec<(isize, SnapZone, IRect)> = self
            .placed_zone
            .iter()
            .map(|(&h, &(z, r))| (h, z, r))
            .collect();
        for (h, zone, prev_rect) in tracked {
            if !window::exists(h) || self.elevated_skip.contains(&h) {
                continue;
            }
            let Some(insp) = window::inspect(h) else {
                continue;
            };
            if classify(&insp.info, &self.config) != Decision::Manage || insp.info.minimized {
                continue;
            }
            // Only re-pad if the user hasn't manually moved/resized the window since Ease placed it.
            if needs_move(insp.visible_rect, prev_rect, 6) {
                self.placed_zone.remove(&h);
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
                    self.cooldown.insert(h, Instant::now());
                    let _ = window::apply_dwm_style(h, Some(self.border_for(h)));
                    self.placed_zone.insert(h, (zone, target_vis));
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

        // Restore DWM defaults on any previously managed window that is now excluded.
        let existing: Vec<isize> = self.modified.iter().copied().collect();
        for h in existing {
            if !window::exists(h) {
                self.forget(h);
                continue;
            }
            if let Some(insp) = window::inspect(h) {
                if classify(&insp.info, &self.config) != Decision::Manage {
                    window::restore_dwm_style(h);
                    self.forget(h);
                }
            }
        }

        self.relayout_tracked();
        self.sweep_all();
        if self.verbose {
            println!(
                "[ease] reloaded config (style={:?}, outer_padding={}, snap_gap={})",
                self.config.border_style, self.config.outer_padding, self.config.snap_gap
            );
        }
    }

    fn sweep_all(&mut self) {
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
        let all: Vec<isize> = self.modified.iter().copied().collect();
        for h in all {
            if window::exists(h) {
                let _ = window::apply_dwm_style(h, Some(self.border_for(h)));
            }
        }
    }

    fn restore_all(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.msg_hwnd), SWEEP_TIMER_ID);
        }
        let count = self.modified.len();
        for h in self.modified.drain() {
            window::restore_dwm_style(h);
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
        WM_TIMER if w.0 == SWEEP_TIMER_ID => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.on_sweep_timer();
                }
            });
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.relayout_tracked();
                    e.sweep_all();
                }
            });
            LRESULT(0)
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETWORKAREA.0 as usize => {
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.relayout_tracked();
                    e.sweep_all();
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
            ENGINE.with_borrow_mut(|e| {
                if let Some(e) = e {
                    e.restore_all();
                }
            });
            unsafe { PostQuitMessage(0) };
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

    if find_existing().is_some() {
        eprintln!("[ease] already running (use `ease --quit` to stop)");
        return;
    }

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
