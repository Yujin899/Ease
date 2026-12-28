//! Smooth-grade liquid-glass Settings window for Ease v2.
//!
//! Runs on a dedicated STA thread so Direct2D/WARP and `Windows.UI.Composition` only exist in
//! memory while Settings is open, dropping cleanly back to 0% CPU when closed.

use crate::controls::{g, ButtonKind, Spot, Ui};
use crate::gfx::{Gfx, Layer};
use crate::glass::{GlassPanel, GlidingFrame};
use crate::{resolve_palette, save_config_atomic, HostBridge, UpdateInfo, UpdateStage};
use ease_core::{BorderStyle, Config, CornerStyle, UiTheme, WindowMode, DWM_COLOR_DEFAULT, DWM_COLOR_NONE};
use ease_platform::{monitor, startup, window};
use ease_shapes::{rect, rgb, Color, Palette, Rect};
use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, RoInitialize, RoUninitialize, DQTAT_COM_STA,
    DQTYPE_THREAD_CURRENT, RO_INIT_SINGLETHREADED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer,
    ShowWindow, TranslateMessage, CS_DBLCLKS, HTCAPTION, IDC_ARROW, MSG, SW_SHOWNORMAL, WM_APP, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN,
    WM_TIMER, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;

const SETTINGS_CLASS: PCWSTR = w!("EaseSettingsGlassWindow");
const CLOSE_TIMER_ID: usize = 1;
const CLOSE_ANIM_MS: u32 = 120;
const REFRESH_MSG: u32 = WM_APP + 20;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PANEL_W: f32 = 760.0;
const PANEL_H: f32 = 520.0;
const SHADOW_PAD: f32 = 34.0;
const RADIUS: f32 = 22.0;
const NAV_W: f32 = 196.0;
const ROW_PAD: f32 = 16.0;
const ROW_RADIUS: f32 = 14.0;

static SETTINGS_HWND: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Layout,
    Borders,
    Apps,
    System,
}

impl Page {
    const ALL: [Page; 4] = [Page::Layout, Page::Borders, Page::Apps, Page::System];

    fn meta(self) -> (char, &'static str) {
        match self {
            Page::Layout => (g::LAYOUT, "Layout"),
            Page::Borders => (g::BRUSH, "Borders"),
            Page::Apps => (g::APPS, "Apps"),
            Page::System => (g::SETTINGS, "System"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlideKind {
    OuterPadding,
    SnapGap,
    PadTop,
    PadBottom,
    PadLeft,
    PadRight,
}

#[derive(Clone, Debug)]
enum Action {
    Page(Page),
    Close,
    Slide(SlideKind),
    TogglePerSide,
    ToggleSoftMax,
    TogglePadSnapped,
    BorderStyle(BorderStyle),
    CornerStyle(CornerStyle),
    ToggleHideInactiveBorder,
    ActiveColor(&'static str),
    InactiveColor(&'static str),
    SetAppMode(String, WindowMode),
    RefreshApps,
    TogglePause,
    ToggleAutostart,
    Theme(UiTheme),
    OpenConfigFolder,
    CheckUpdate,
    OpenUpdate,
    QuitDaemon,
}

const ACTIVE_SWATCHES: [&str; 8] = [
    "#7aa2ff", "#64d2ff", "#5ce0b8", "#c084fc", "#f472b6", "#fb923c", "#facc15", "#a1a1aa",
];
const INACTIVE_SWATCHES: [&str; 4] = ["#2a2a2e", "#3a3a42", "#1c1c20", "#52525c"];

/// Toggle the liquid-glass Settings window: focus/close if open, or spawn on a dedicated UI thread.
pub fn toggle(bridge: HostBridge, paused: Arc<AtomicBool>, update: Arc<Mutex<UpdateInfo>>, close_if_open: bool) {
    let existing = SETTINGS_HWND.load(Ordering::SeqCst);
    if existing != 0 && window::exists(existing) {
        unsafe {
            if close_if_open {
                let _ = PostMessageW(Some(window::hwnd(existing)), WM_CLOSE, WPARAM(0), LPARAM(0));
            } else {
                let _ = ShowWindow(window::hwnd(existing), SW_SHOWNORMAL);
                let _ = SetForegroundWindow(window::hwnd(existing));
            }
        }
        return;
    }

    let _ = std::thread::Builder::new()
        .name("ease-settings-ui".to_string())
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Err(err) = run_window(bridge, paused, update) {
                    eprintln!("[ease-ui] settings error: {err:?}");
                }
            }));
        });
}

/// Notify an open Settings window to refresh its palette/state (e.g. after wallpaper or pause change).
pub fn notify_refresh() {
    let existing = SETTINGS_HWND.load(Ordering::SeqCst);
    if existing != 0 && window::exists(existing) {
        unsafe {
            let _ = PostMessageW(Some(window::hwnd(existing)), REFRESH_MSG, WPARAM(0), LPARAM(0));
        }
    }
}

/// Close the Settings window if it is open (called when the daemon exits).
pub fn close_if_open() {
    let existing = SETTINGS_HWND.load(Ordering::SeqCst);
    if existing != 0 && window::exists(existing) {
        unsafe {
            let _ = PostMessageW(Some(window::hwnd(existing)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

struct SettingsState {
    hwnd: HWND,
    bridge: HostBridge,
    paused: Arc<AtomicBool>,
    update: Arc<Mutex<UpdateInfo>>,
    gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    glass: GlassPanel,
    layer: Layer,
    nav_ring: GlidingFrame,
    hover_glow: GlidingFrame,
    scale: f32,
    pal: Palette,
    wall_accent: Option<Color>,
    sys_accent: Option<Color>,
    config: Config,
    page: Page,
    per_side_expanded: bool,
    autostart: bool,
    running_apps: Vec<(String, String)>,
    scroll_y: f32,
    max_scroll: f32,
    body_rect: Rect,
    spots: Vec<Spot<Action>>,
    active_nav_rect: Option<Rect>,
    dragging_slider: Option<(SlideKind, Rect)>,
    last_save: Instant,
    tracking_mouse: bool,
    closing: bool,
}

thread_local! {
    static STATE: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
}

impl SettingsState {
    fn load_disk_config(path: &std::path::Path) -> Config {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| Config::parse(&t).ok())
            .unwrap_or_default()
    }

    fn persist_and_notify(&mut self, force: bool) {
        if !force && self.last_save.elapsed() < Duration::from_millis(35) {
            return;
        }
        self.last_save = Instant::now();
        if save_config_atomic(&self.bridge.config_path, &self.config).is_ok() {
            unsafe {
                let _ = PostMessageW(
                    Some(window::hwnd(self.bridge.daemon_hwnd)),
                    self.bridge.reload_msg,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn refresh_palette(&mut self) {
        let (pal, wall, sys) = resolve_palette(&self.config);
        self.pal = pal;
        self.wall_accent = wall;
        self.sys_accent = sys;
        let _ = self.glass.apply_palette(&self.pal);
        let _ = self.nav_ring.set_color(&self.gfx, self.pal.raised);
        let _ = self.hover_glow.set_color(&self.gfx, self.pal.glow);
    }

    fn paint(&mut self) {
        let scale = self.scale;
        let pal = self.pal;
        let page = self.page;
        let cfg = self.config.clone();
        let per_side = self.per_side_expanded;
        let paused = self.paused.load(Ordering::Relaxed);
        let autostart = self.autostart;
        let apps = self.running_apps.clone();
        let wall = self.wall_accent;
        let sys = self.sys_accent;
        let version = self.bridge.version;
        let cfg_display = self.bridge.config_path.display().to_string();
        let update_snap = self.update.lock().map(|g| g.clone()).unwrap_or_default();
        let has_update = update_snap.newer().is_some();
        let mut scroll_y = self.scroll_y;

        let mut spots = Vec::new();
        let mut active_nav = None;
        let mut max_scroll = 0.0f32;
        let mut body_rect = Rect::default();

        let _ = self.layer.paint(PANEL_W, PANEL_H, scale, |p| {
            let mut ui = Ui::new(p, pal);
            let mut full = ui.p.area();

            // Left sidebar navigation rail (Smooth-style).
            let mut nav = full.cut_left(NAV_W).inset(12.0, 14.0);
            let mut brand = nav.cut_top(44.0);
            brand.cut_left(8.0);
            ui.brand_mark(brand.cut_left(24.0).center(24.0, 24.0));
            brand.cut_left(10.0);
            ui.text("Ease", brand.cut_left(48.0), 15.5, 600, pal.text);
            let badge_w = ui.p.measure(version, 10.5, 600) + 12.0;
            let badge = rect(brand.x, brand.cy() - 9.5, badge_w, 19.0);
            ui.p.fill(badge, 9.5, pal.well);
            ui.center(version, badge, 10.5, 600, pal.dim);

            nav.cut_top(8.0);
            for p_item in Page::ALL {
                let r = nav.cut_top(40.0).inset(0.0, 1.5);
                let on = p_item == page;
                let (gl, name) = p_item.meta();
                if on {
                    active_nav = Some(r);
                }
                ui.push_spot(r, Some(11.5), Action::Page(p_item));
                let mut q = r.inset(11.0, 0.0);
                ui.p.icon(gl, q.cut_left(18.0), 15.0, if on { pal.accent } else { pal.dim });
                q.cut_left(11.0);
                ui.text(name, q, 13.0, if on { 600 } else { 400 }, pal.text);
                if p_item == Page::System && has_update {
                    ui.p.circle(r.right() - 14.0, r.cy(), 3.8, pal.accent);
                }
            }

            // Subtle live status pill at bottom of sidebar.
            let status_r = nav.cut_bottom(34.0).inset(4.0, 2.0);
            ui.p.fill(status_r, 11.0, pal.card);
            ui.p.circle(
                status_r.x + 14.0,
                status_r.cy(),
                3.8,
                if paused { pal.warn } else { pal.good },
            );
            ui.text(
                if paused { "Paused" } else { "Active" },
                rect(status_r.x + 25.0, status_r.y, status_r.w - 30.0, status_r.h),
                12.0,
                500,
                pal.dim,
            );

            // Vertical hairline divider.
            ui.p.fill(rect(full.x, full.y + 16.0, 1.0, full.h - 32.0), 0.0, pal.line);

            // Right page header + scrollable body.
            let mut right = full.inset(24.0, 16.0);
            let mut head = right.cut_top(42.0);
            ui.icon_button(head.cut_right(32.0).center(32.0, 32.0), g::CLOSE, Action::Close);
            ui.text(page.meta().1, head, 20.0, 600, pal.text);
            right.cut_top(6.0);
            body_rect = right;

            // Measure total content height (dry pass) so scroll_y clamps cleanly.
            let total_h = measure_page(&mut ui, page, &cfg, per_side, paused, autostart, &apps, &update_snap, wall, sys, version, &cfg_display, body_rect.w);
            max_scroll = (total_h - body_rect.h).max(0.0);
            scroll_y = scroll_y.clamp(0.0, max_scroll);

            ui.p.clip(body_rect);
            ui.clip_bounds = Some(body_rect);
            let content_w = if max_scroll > 0.0 { body_rect.w - 10.0 } else { body_rect.w };
            let list_area = rect(body_rect.x, body_rect.y - scroll_y, content_w, total_h + 40.0);
            let mut list = RowList {
                ui: &mut ui,
                a: list_area,
                dry: false,
            };
            draw_page(&mut list, page, &cfg, per_side, paused, autostart, &apps, &update_snap, wall, sys, version, &cfg_display);
            ui.clip_bounds = None;
            ui.p.unclip();

            // Subtle translucent scrollbar pill when content overflows.
            if max_scroll > 0.5 && total_h > 0.0 {
                let track_h = body_rect.h - 8.0;
                let thumb_h = ((body_rect.h / total_h) * track_h).clamp(28.0, track_h);
                let frac = scroll_y / max_scroll;
                let thumb_y = body_rect.y + 4.0 + frac * (track_h - thumb_h);
                ui.p.fill(
                    rect(body_rect.right() - 4.0, thumb_y, 3.5, thumb_h),
                    1.75,
                    pal.dim.alpha(0.35),
                );
            }

            spots = ui.spots;
        });

        self.scroll_y = scroll_y;
        self.max_scroll = max_scroll;
        self.body_rect = body_rect;
        self.spots = spots;
        self.active_nav_rect = active_nav;
        if let Some(r) = active_nav {
            let _ = self.nav_ring.go(r.scale(scale), 11.5 * scale);
        }
    }

    fn apply_slider(&mut self, kind: SlideKind, r: Rect, panel_x: f32) {
        let q = r.h / 2.0;
        let span = (r.w - r.h).max(1.0);
        let frac = ((panel_x - (r.x + q)) / span).clamp(0.0, 1.0);
        let changed = match kind {
            SlideKind::OuterPadding => {
                let v = (frac * 32.0).round() as i32;
                let prev = self.config.outer_padding;
                self.config.outer_padding = v;
                v != prev
            }
            SlideKind::SnapGap => {
                let v = (frac * 24.0).round() as i32;
                let prev = self.config.snap_gap;
                self.config.snap_gap = v;
                v != prev
            }
            SlideKind::PadTop => {
                let v = (frac * 40.0).round() as i32;
                let prev = self.config.padding_top;
                self.config.padding_top = Some(v);
                prev != Some(v)
            }
            SlideKind::PadBottom => {
                let v = (frac * 40.0).round() as i32;
                let prev = self.config.padding_bottom;
                self.config.padding_bottom = Some(v);
                prev != Some(v)
            }
            SlideKind::PadLeft => {
                let v = (frac * 40.0).round() as i32;
                let prev = self.config.padding_left;
                self.config.padding_left = Some(v);
                prev != Some(v)
            }
            SlideKind::PadRight => {
                let v = (frac * 40.0).round() as i32;
                let prev = self.config.padding_right;
                self.config.padding_right = Some(v);
                prev != Some(v)
            }
        };
        if changed {
            self.paint();
            self.persist_and_notify(false);
        }
    }

    fn on_click(&mut self, action: Action, spot_rect: Rect, panel_x: f32) {
        match action {
            Action::Page(p) => {
                if self.page != p {
                    self.page = p;
                    self.scroll_y = 0.0;
                    if p == Page::Apps {
                        self.running_apps = window::list_running_apps();
                    }
                    let _ = self.hover_glow.hide();
                    self.paint();
                }
            }
            Action::Close => self.begin_close(),
            Action::Slide(kind) => {
                self.dragging_slider = Some((kind, spot_rect));
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.apply_slider(kind, spot_rect, panel_x);
            }
            Action::TogglePerSide => {
                self.per_side_expanded = !self.per_side_expanded;
                if !self.per_side_expanded {
                    self.config.padding_top = None;
                    self.config.padding_bottom = None;
                    self.config.padding_left = None;
                    self.config.padding_right = None;
                    self.persist_and_notify(true);
                } else {
                    let o = self.config.outer_padding;
                    self.config.padding_top.get_or_insert(o);
                    self.config.padding_bottom.get_or_insert(o);
                    self.config.padding_left.get_or_insert(o);
                    self.config.padding_right.get_or_insert(o);
                }
                self.paint();
            }
            Action::ToggleSoftMax => {
                self.config.soft_maximize = !self.config.soft_maximize;
                self.paint();
                self.persist_and_notify(true);
            }
            Action::TogglePadSnapped => {
                self.config.pad_snapped = !self.config.pad_snapped;
                self.paint();
                self.persist_and_notify(true);
            }
            Action::BorderStyle(st) => {
                self.config.border_style = st;
                self.paint();
                self.persist_and_notify(true);
            }
            Action::CornerStyle(cs) => {
                self.config.corner_style = cs;
                self.paint();
                self.persist_and_notify(true);
            }
            Action::ToggleHideInactiveBorder => {
                if self.config.inactive_border_color.eq_ignore_ascii_case("none") {
                    self.config.inactive_border_color = "#2a2a2e".to_string();
                } else {
                    self.config.inactive_border_color = "none".to_string();
                }
                self.paint();
                self.persist_and_notify(true);
            }
            Action::ActiveColor(hex) => {
                self.config.border_style = BorderStyle::Custom;
                self.config.active_border_color = hex.to_string();
                self.paint();
                self.persist_and_notify(true);
            }
            Action::InactiveColor(hex) => {
                self.config.inactive_border_color = hex.to_string();
                self.paint();
                self.persist_and_notify(true);
            }
            Action::SetAppMode(exe, mode) => {
                if self.config.app_mode(&exe) != mode {
                    self.config.set_app_mode(&exe, mode);
                    self.paint();
                    self.persist_and_notify(true);
                }
            }
            Action::RefreshApps => {
                self.running_apps = window::list_running_apps();
                self.paint();
            }
            Action::TogglePause => {
                unsafe {
                    let _ = PostMessageW(
                        Some(window::hwnd(self.bridge.daemon_hwnd)),
                        self.bridge.toggle_pause_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            Action::ToggleAutostart => {
                let next = !self.autostart;
                let exe = if startup::installed_exe().exists() {
                    startup::installed_exe()
                } else {
                    std::env::current_exe().unwrap_or_default()
                };
                if startup::set_autostart(&exe, next).is_ok() {
                    self.autostart = next;
                }
                self.paint();
            }
            Action::Theme(th) => {
                self.config.ui_theme = th;
                self.refresh_palette();
                self.paint();
                self.persist_and_notify(true);
            }
            Action::OpenConfigFolder => {
                if let Some(dir) = self.bridge.config_path.parent() {
                    let _ = Command::new("explorer.exe")
                        .arg(dir)
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn();
                }
            }
            Action::CheckUpdate => {
                unsafe {
                    let _ = PostMessageW(
                        Some(window::hwnd(self.bridge.daemon_hwnd)),
                        self.bridge.check_update_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            Action::OpenUpdate => {
                unsafe {
                    let _ = PostMessageW(
                        Some(window::hwnd(self.bridge.daemon_hwnd)),
                        self.bridge.open_update_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            Action::QuitDaemon => {
                unsafe {
                    let _ = PostMessageW(
                        Some(window::hwnd(self.bridge.daemon_hwnd)),
                        self.bridge.quit_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
                self.begin_close();
            }
        }
    }

    fn begin_close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        let _ = self.glass.pop_out();
        unsafe {
            let _ = SetTimer(Some(self.hwnd), CLOSE_TIMER_ID, CLOSE_ANIM_MS, None);
        }
    }

    fn to_panel_dip(&self, client_x: i32, client_y: i32) -> (f32, f32) {
        (
            client_x as f32 / self.scale - SHADOW_PAD,
            client_y as f32 / self.scale - SHADOW_PAD,
        )
    }

    fn hit(&self, x: f32, y: f32) -> Option<&Spot<Action>> {
        self.spots.iter().rev().find(|s| s.r.contains(x, y))
    }
}

struct RowList<'u, 'a, 'p> {
    ui: &'u mut Ui<'a, 'p, Action>,
    a: Rect,
    dry: bool,
}

impl RowList<'_, '_, '_> {
    fn section(&mut self, title: &str) {
        self.a.cut_top(8.0);
        let r = self.a.cut_top(26.0);
        if !self.dry {
            self.ui.text(title, r.inset(4.0, 0.0), 12.0, 600, self.ui.c.dim);
        }
    }

    fn card(&mut self, title: &str, sub: &str, ctl_w: f32) -> Option<Rect> {
        let h = if sub.is_empty() { 50.0 } else { 62.0 };
        let r = self.a.cut_top(h).inset(0.0, 3.0);
        if self.dry {
            return None;
        }
        let c = self.ui.c;
        self.ui.p.fill(r, ROW_RADIUS, c.card);
        let q = r.inset(ROW_PAD, 0.0);
        let w = (q.w - ctl_w - 14.0).max(40.0);
        if sub.is_empty() {
            self.ui.text(title, rect(q.x, q.y, w, q.h), 13.5, 400, c.text);
        } else {
            self.ui
                .text(title, rect(q.x, q.y + 9.0, w, 20.0), 13.5, 400, c.text);
            self.ui
                .text(sub, rect(q.x, q.y + 29.0, w, 18.0), 12.0, 400, c.faint);
        }
        Some(r)
    }

    fn row(&mut self, title: &str, sub: &str, ctl_w: f32) -> Option<Rect> {
        self.card(title, sub, ctl_w).map(|r| r.inset(ROW_PAD, 0.0))
    }

    fn toggle(&mut self, title: &str, sub: &str, on: bool, act: Action) {
        if let Some(r) = self.card(title, sub, 46.0) {
            self.ui.toggle(r, ROW_PAD, ROW_RADIUS, on, act);
        }
    }

    fn slider(&mut self, title: &str, sub: &str, value: i32, max: i32, kind: SlideKind) {
        if let Some(q) = self.row(title, sub, 232.0) {
            let sl = rect(q.right() - 224.0, q.cy() - 13.0, 168.0, 26.0);
            self.ui
                .slider(sl, value as f32 / max.max(1) as f32, Action::Slide(kind));
            self.ui.right(
                &format!("{value} px"),
                rect(q.right() - 50.0, q.y, 50.0, q.h),
                12.5,
                500,
                self.ui.c.text,
            );
        }
    }

    fn segments(&mut self, title: &str, sub: &str, items: &[(&str, bool, Action)]) {
        let max_item = items
            .iter()
            .map(|i| self.ui.p.measure(i.0, 12.5, 600))
            .fold(0.0, f32::max)
            + 24.0;
        let w = (max_item * items.len() as f32).min((self.a.w - 2.0 * ROW_PAD) * 0.66);
        if let Some(q) = self.row(title, sub, w) {
            let r = rect(q.right() - w, q.cy() - 17.0, w, 34.0);
            self.ui.segments(r, items);
        }
    }

    fn button(&mut self, title: &str, sub: &str, label: &str, glyph: Option<char>, kind: ButtonKind, act: Action) {
        let extra = if glyph.is_some() { 48.0 } else { 30.0 };
        let w = (self.ui.p.measure(label, 12.5, 600) + extra).max(76.0);
        if let Some(q) = self.row(title, sub, w) {
            self.ui
                .button(rect(q.right() - w, q.cy() - 16.0, w, 32.0), glyph, label, kind, act);
        }
    }

    fn note(&mut self, text: &str) {
        let w = (self.a.w - 8.0).max(40.0);
        let h = self.ui.p.measure_wrap(text, 12.0, 400, w).1;
        let r = self.a.cut_top(h + 12.0);
        if !self.dry {
            self.ui
                .para(text, rect(r.x + 4.0, r.y + 4.0, w, h), 12.0, self.ui.c.faint);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn measure_page(
    ui: &mut Ui<'_, '_, Action>,
    page: Page,
    cfg: &Config,
    per_side: bool,
    paused: bool,
    autostart: bool,
    apps: &[(String, String)],
    update: &UpdateInfo,
    wall: Option<Color>,
    sys: Option<Color>,
    version: &str,
    cfg_display: &str,
    w: f32,
) -> f32 {
    let mut l = RowList {
        ui,
        a: rect(0.0, 0.0, w, 10000.0),
        dry: true,
    };
    draw_page(&mut l, page, cfg, per_side, paused, autostart, apps, update, wall, sys, version, cfg_display);
    10000.0 - l.a.h + 12.0
}

fn colorref_to_color(cr: u32) -> Color {
    Color {
        r: (cr & 0xff) as f32 / 255.0,
        g: ((cr >> 8) & 0xff) as f32 / 255.0,
        b: ((cr >> 16) & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_page(
    l: &mut RowList<'_, '_, '_>,
    page: Page,
    cfg: &Config,
    per_side: bool,
    paused: bool,
    autostart: bool,
    apps: &[(String, String)],
    update: &UpdateInfo,
    wall: Option<Color>,
    sys: Option<Color>,
    version: &str,
    cfg_display: &str,
) {
    match page {
        Page::Layout => {
            l.section("Margins & Gaps");
            l.slider(
                "Outer padding",
                "Space between windows and screen edges / Smooth bar",
                cfg.outer_padding,
                32,
                SlideKind::OuterPadding,
            );
            l.slider(
                "Snap gap",
                "Gap between side-by-side snapped windows",
                cfg.snap_gap,
                24,
                SlideKind::SnapGap,
            );
            l.toggle(
                "Custom per-side padding",
                "Override top, bottom, left, and right margins individually",
                per_side,
                Action::TogglePerSide,
            );
            if per_side {
                let (pl, pt, pr, pb) = cfg.resolved_outer_padding();
                l.slider("Top margin", "", pt, 40, SlideKind::PadTop);
                l.slider("Bottom margin", "", pb, 40, SlideKind::PadBottom);
                l.slider("Left margin", "", pl, 40, SlideKind::PadLeft);
                l.slider("Right margin", "", pr, 40, SlideKind::PadRight);
            }
            l.section("Window Behavior");
            l.toggle(
                "Soft-maximize windows",
                "Float maximized windows inside Smooth's work area with rounded corners",
                cfg.soft_maximize,
                Action::ToggleSoftMax,
            );
            l.toggle(
                "Pad snapped windows",
                "Add margins, inner gaps, and rounded corners to side-by-side windows",
                cfg.pad_snapped,
                Action::TogglePadSnapped,
            );
        }

        Page::Borders => {
            // Live active vs. inactive window border preview card.
            let preview_outer = l.a.cut_top(122.0).inset(0.0, 4.0);
            if !l.dry {
                let (a_cr, i_cr) = cfg.dwm_border_colorrefs(wall, sys);
                let active_col = colorref_to_color(a_cr);
                let inactive_col = colorref_to_color(i_cr);
                let c = l.ui.c;
                let (h, _, _) = c.accent.hsl();
                l.ui.p.fill_gradient(
                    preview_outer,
                    16.0,
                    &[
                        (0.0, Color::from_hsl(h, 0.32, if c.dark { 0.14 } else { 0.84 })),
                        (1.0, Color::from_hsl((h + 32.0) % 360.0, 0.28, if c.dark { 0.10 } else { 0.78 })),
                    ],
                    true,
                );
                l.ui.p.stroke(preview_outer, 16.0, 1.0, c.line);

                let inner = preview_outer.inset(14.0, 14.0);
                let cols = inner.columns(2, 10.0);
                let win_bg = if c.dark { rgb(0x16171d) } else { rgb(0x23242c) };
                let mock_r = match cfg.corner_style {
                    CornerStyle::Round | CornerStyle::Default => 10.0,
                    CornerStyle::RoundSmall => 5.0,
                    CornerStyle::Square => 0.0,
                };

                // Active window mock
                let wa = cols[0];
                l.ui.p.fill(wa, mock_r, win_bg);
                l.ui.p.stroke(wa, mock_r, 1.75, active_col);
                l.ui.p.circle(wa.x + 12.0, wa.y + 12.0, 3.0, rgb(0xff5f57));
                l.ui.p.circle(wa.x + 22.0, wa.y + 12.0, 3.0, rgb(0xfebc2e));
                l.ui.p.circle(wa.x + 32.0, wa.y + 12.0, 3.0, rgb(0x28c840));
                l.ui.text(
                    "Active window",
                    rect(wa.x + 12.0, wa.y + 32.0, wa.w - 24.0, 20.0),
                    12.5,
                    600,
                    rgb(0xf4f4f6),
                );
                l.ui.text(
                    &active_col.hex(),
                    rect(wa.x + 12.0, wa.y + 52.0, wa.w - 24.0, 18.0),
                    11.5,
                    400,
                    active_col,
                );

                // Inactive window mock
                let wi = cols[1];
                l.ui.p.fill(wi, mock_r, win_bg.alpha(0.82));
                let inactive_label = if i_cr == DWM_COLOR_NONE {
                    "Hidden (none)".to_string()
                } else if i_cr == DWM_COLOR_DEFAULT {
                    l.ui.p.stroke(wi, mock_r, 1.25, Color::WHITE.alpha(0.28));
                    "System default".to_string()
                } else {
                    l.ui.p.stroke(wi, mock_r, 1.25, inactive_col);
                    inactive_col.hex()
                };
                l.ui.p.circle(wi.x + 12.0, wi.y + 12.0, 3.0, Color::WHITE.alpha(0.2));
                l.ui.p.circle(wi.x + 22.0, wi.y + 12.0, 3.0, Color::WHITE.alpha(0.2));
                l.ui.p.circle(wi.x + 32.0, wi.y + 12.0, 3.0, Color::WHITE.alpha(0.2));
                l.ui.text(
                    "Inactive window",
                    rect(wi.x + 12.0, wi.y + 32.0, wi.w - 24.0, 20.0),
                    12.5,
                    500,
                    Color::WHITE.alpha(0.60),
                );
                l.ui.text(
                    &inactive_label,
                    rect(wi.x + 12.0, wi.y + 52.0, wi.w - 24.0, 18.0),
                    11.5,
                    400,
                    Color::WHITE.alpha(0.40),
                );
            }

            l.section("Window Corners");
            l.segments(
                "Corner rounding",
                "Native Windows 11 DWM corner preset",
                &[
                    ("Standard", cfg.corner_style == CornerStyle::Round, Action::CornerStyle(CornerStyle::Round)),
                    ("Small", cfg.corner_style == CornerStyle::RoundSmall, Action::CornerStyle(CornerStyle::RoundSmall)),
                    ("Square", cfg.corner_style == CornerStyle::Square, Action::CornerStyle(CornerStyle::Square)),
                    ("System", cfg.corner_style == CornerStyle::Default, Action::CornerStyle(CornerStyle::Default)),
                ],
            );

            l.section("Border Style");
            l.segments(
                "Accent source",
                "Applied natively via Windows 11 DWM border colour",
                &[
                    ("Wallpaper", cfg.border_style == BorderStyle::WallpaperAccent, Action::BorderStyle(BorderStyle::WallpaperAccent)),
                    ("System", cfg.border_style == BorderStyle::SystemAccent, Action::BorderStyle(BorderStyle::SystemAccent)),
                    ("Glass", cfg.border_style == BorderStyle::GlassRim, Action::BorderStyle(BorderStyle::GlassRim)),
                    ("Custom", cfg.border_style == BorderStyle::Custom, Action::BorderStyle(BorderStyle::Custom)),
                ],
            );

            l.section("Inactive Window");
            l.toggle(
                "Hide inactive border",
                "Only outline the focused window (Hyprland-style focus pop)",
                cfg.inactive_border_color.eq_ignore_ascii_case("none"),
                Action::ToggleHideInactiveBorder,
            );

            l.section("Custom Swatches");
            // Active border swatch row
            if let Some(q) = l.row("Active border colour", "Click any colour to switch to Custom", 244.0) {
                let start_x = q.right() - (ACTIVE_SWATCHES.len() as f32 * 28.0) + 14.0;
                for (i, hex) in ACTIVE_SWATCHES.iter().enumerate() {
                    if let Some(col) = Color::parse(hex) {
                        let sel = cfg.border_style == BorderStyle::Custom
                            && cfg.active_border_color.eq_ignore_ascii_case(hex);
                        l.ui.swatch(start_x + i as f32 * 28.0, q.cy(), 9.5, col, sel, Action::ActiveColor(hex));
                    }
                }
            }
            // Inactive border swatch row
            if let Some(q) = l.row("Inactive border colour", "Quiet rim for unfocused windows", 140.0) {
                let start_x = q.right() - (INACTIVE_SWATCHES.len() as f32 * 28.0) + 14.0;
                for (i, hex) in INACTIVE_SWATCHES.iter().enumerate() {
                    if let Some(col) = Color::parse(hex) {
                        let sel = cfg.inactive_border_color.eq_ignore_ascii_case(hex);
                        l.ui.swatch(start_x + i as f32 * 28.0, q.cy(), 9.5, col, sel, Action::InactiveColor(hex));
                    }
                }
            }
            l.note("Need an exact hex colour? Edit active_border_color in config.toml—Ease reloads it automatically.");
        }

        Page::Apps => {
            l.section("Open Apps");
            l.button(
                "Detected windows",
                "Set each app to Manage (pad + border), Float (border only), or Ignore",
                "Refresh",
                Some(g::REFRESH),
                ButtonKind::Normal,
                Action::RefreshApps,
            );
            if apps.is_empty() {
                l.note("No manageable desktop apps detected right now.");
            } else {
                for (exe, title) in apps {
                    let mode = cfg.app_mode(exe);
                    l.segments(
                        title,
                        exe,
                        &[
                            ("Manage", mode == WindowMode::Manage, Action::SetAppMode(exe.clone(), WindowMode::Manage)),
                            ("Float", mode == WindowMode::Float, Action::SetAppMode(exe.clone(), WindowMode::Float)),
                            ("Ignore", mode == WindowMode::Ignore, Action::SetAppMode(exe.clone(), WindowMode::Ignore)),
                        ],
                    );
                }
            }

            let saved = cfg.saved_app_exes();
            let extra: Vec<&String> = saved
                .iter()
                .filter(|ex| !apps.iter().any(|(a, _)| a.eq_ignore_ascii_case(ex)))
                .collect();
            if !extra.is_empty() {
                l.section("Saved App Rules");
                for ex in extra {
                    let mode = cfg.app_mode(ex);
                    l.segments(
                        ex,
                        "Saved rule — not currently open",
                        &[
                            ("Manage", mode == WindowMode::Manage, Action::SetAppMode(ex.clone(), WindowMode::Manage)),
                            ("Float", mode == WindowMode::Float, Action::SetAppMode(ex.clone(), WindowMode::Float)),
                            ("Ignore", mode == WindowMode::Ignore, Action::SetAppMode(ex.clone(), WindowMode::Ignore)),
                        ],
                    );
                }
            }
            l.note("For per-app corner rounding or custom border colours, edit [[window_rules]] in config.toml.");
        }

        Page::System => {
            l.section("Updates");
            if let Some(rel) = update.newer() {
                l.button(
                    &format!("Ease {} available", rel.version),
                    "View changelog and install automatically",
                    "View & update",
                    Some(g::DOWNLOAD),
                    ButtonKind::Primary,
                    Action::OpenUpdate,
                );
            } else {
                let sub = match &update.stage {
                    UpdateStage::Checking => "Checking GitHub Releases…".to_string(),
                    UpdateStage::UpToDate => format!("Ease {version} is up to date"),
                    UpdateStage::Failed(err) => err.clone(),
                    _ => format!("Installed {version} — checks automatically in background"),
                };
                l.button(
                    "Software updates",
                    &sub,
                    "Check now",
                    Some(g::REFRESH),
                    ButtonKind::Normal,
                    Action::CheckUpdate,
                );
            }
            l.section("Companion");
            l.toggle(
                "Pause Ease",
                "Temporarily restore default Windows borders without quitting",
                paused,
                Action::TogglePause,
            );
            l.toggle(
                "Start with Windows",
                "Launch Ease automatically when you sign in",
                autostart,
                Action::ToggleAutostart,
            );
            l.section("Appearance");
            l.segments(
                "Settings theme",
                "Glass appearance of this Settings window",
                &[
                    ("Auto", cfg.ui_theme == UiTheme::Auto, Action::Theme(UiTheme::Auto)),
                    ("Dark", cfg.ui_theme == UiTheme::Dark, Action::Theme(UiTheme::Dark)),
                    ("Light", cfg.ui_theme == UiTheme::Light, Action::Theme(UiTheme::Light)),
                ],
            );
            l.section("Files & Control");
            l.button(
                "Configuration file",
                cfg_display,
                "Open folder",
                Some(g::FOLDER),
                ButtonKind::Normal,
                Action::OpenConfigFolder,
            );
            l.button(
                &format!("Ease {version}"),
                "Native Windows 11 window-framing companion for Smooth",
                "Quit Ease",
                Some(g::POWER),
                ButtonKind::Danger,
                Action::QuitDaemon,
            );
        }
    }
}

unsafe extern "system" fn wnd_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        REFRESH_MSG => {
            STATE.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.config = SettingsState::load_disk_config(&st.bridge.config_path);
                    st.refresh_palette();
                    st.paint();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (l.0 & 0xffff) as i16 as i32;
            let y = ((l.0 >> 16) & 0xffff) as i16 as i32;
            STATE.with_borrow_mut(|st| {
                let Some(st) = st else { return };
                if !st.tracking_mouse {
                    st.tracking_mouse = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                let (px, py) = st.to_panel_dip(x, y);
                if let Some((kind, r)) = st.dragging_slider {
                    st.apply_slider(kind, r, px);
                    return;
                }
                if let Some(s) = st.hit(px, py) {
                    if let Some(rad) = s.glow {
                        let _ = st.hover_glow.go(s.r.scale(st.scale), rad * st.scale);
                    } else {
                        let _ = st.hover_glow.hide();
                    }
                } else {
                    let _ = st.hover_glow.hide();
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            STATE.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.tracking_mouse = false;
                    if st.dragging_slider.is_none() {
                        let _ = st.hover_glow.hide();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (l.0 & 0xffff) as i16 as i32;
            let y = ((l.0 >> 16) & 0xffff) as i16 as i32;
            let mut should_drag_window = false;
            STATE.with_borrow_mut(|st| {
                let Some(st) = st else { return };
                let (px, py) = st.to_panel_dip(x, y);
                if let Some(spot) = st.hit(px, py).cloned() {
                    st.on_click(spot.action, spot.r, px);
                } else if rect(0.0, 0.0, PANEL_W, PANEL_H).contains(px, py) {
                    should_drag_window = true;
                }
            });
            if should_drag_window {
                let _ = ReleaseCapture();
                let _ = SendMessageW(h, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            STATE.with_borrow_mut(|st| {
                if let Some(st) = st {
                    if st.dragging_slider.take().is_some() {
                        let _ = ReleaseCapture();
                        st.persist_and_notify(true);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as i16) as f32;
            STATE.with_borrow_mut(|st| {
                let Some(st) = st else { return };
                if st.max_scroll > 0.0 {
                    st.scroll_y = (st.scroll_y - delta * 0.42).clamp(0.0, st.max_scroll);
                    let _ = st.hover_glow.hide();
                    st.paint();
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => {
            STATE.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.begin_close();
                }
            });
            LRESULT(0)
        }
        WM_TIMER if w.0 == CLOSE_TIMER_ID => {
            let _ = KillTimer(Some(h), CLOSE_TIMER_ID);
            let _ = DestroyWindow(h);
            LRESULT(0)
        }
        WM_CLOSE => {
            STATE.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.begin_close();
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            STATE.with_borrow_mut(|st| {
                if let Some(st) = st.take() {
                    st.gfx.trim();
                }
            });
            SETTINGS_HWND.store(0, Ordering::SeqCst);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

fn run_window(bridge: HostBridge, paused: Arc<AtomicBool>, update: Arc<Mutex<UpdateInfo>>) -> Result<()> {
    unsafe {
        let ro_ok = RoInitialize(RO_INIT_SINGLETHREADED).is_ok();
        let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?;

        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: inst.into(),
            lpszClassName: SETTINGS_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        // Center cleanly inside the active monitor's Smooth work area.
        let mut cur = POINT::default();
        let _ = GetCursorPos(&mut cur);
        let mon = monitor::for_window(window::foreground())
            .or_else(|| monitor::for_window(bridge.daemon_hwnd));
        let dpi = mon.map_or(96, |m| m.dpi);
        let scale = dpi.max(96) as f32 / 96.0;
        let win_w = ((PANEL_W + SHADOW_PAD * 2.0) * scale).round() as i32;
        let win_h = ((PANEL_H + SHADOW_PAD * 2.0) * scale).round() as i32;
        let (x, y) = if let Some(m) = mon {
            (
                m.work_area.left + (m.work_area.width() - win_w) / 2,
                m.work_area.top + (m.work_area.height() - win_h) / 2,
            )
        } else {
            (200, 120)
        };

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            SETTINGS_CLASS,
            w!("Ease Settings"),
            WS_POPUP,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        SETTINGS_HWND.store(window::id(hwnd), Ordering::SeqCst);

        let enable = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &enable as *const _ as _, 4);

        let gfx = Gfx::new()?;
        let target = gfx
            .compositor
            .cast::<ICompositorDesktopInterop>()?
            .CreateDesktopWindowTarget(hwnd, false)?;

        let panel_px = rect(
            (SHADOW_PAD * scale).round(),
            (SHADOW_PAD * scale).round(),
            (PANEL_W * scale).round(),
            (PANEL_H * scale).round(),
        );
        let glass = GlassPanel::new(&gfx, (win_w as f32, win_h as f32), panel_px, RADIUS * scale, scale)?;
        let config = SettingsState::load_disk_config(&bridge.config_path);
        let (pal, wall_accent, sys_accent) = resolve_palette(&config);
        glass.apply_palette(&pal)?;

        let nav_ring = GlidingFrame::new(&gfx, (panel_px.w, panel_px.h), pal.raised)?;
        let hover_glow = GlidingFrame::new(&gfx, (panel_px.w, panel_px.h), pal.glow)?;
        let layer = gfx.layer()?;

        let kids = glass.content.Children()?;
        kids.InsertAtTop(&nav_ring.visual)?;
        kids.InsertAtTop(&hover_glow.visual)?;
        kids.InsertAtTop(&layer.visual)?;

        target.SetRoot(&glass.root)?;

        let per_side_expanded = config.padding_top.is_some()
            || config.padding_bottom.is_some()
            || config.padding_left.is_some()
            || config.padding_right.is_some();

        let mut st = SettingsState {
            hwnd,
            bridge,
            paused,
            update,
            gfx,
            _target: target,
            glass,
            layer,
            nav_ring,
            hover_glow,
            scale,
            pal,
            wall_accent,
            sys_accent,
            config,
            page: Page::Layout,
            per_side_expanded,
            autostart: startup::is_autostart_enabled(),
            running_apps: window::list_running_apps(),
            scroll_y: 0.0,
            max_scroll: 0.0,
            body_rect: Rect::default(),
            spots: Vec::new(),
            active_nav_rect: None,
            dragging_slider: None,
            last_save: Instant::now() - Duration::from_secs(1),
            tracking_mouse: false,
            closing: false,
        };
        st.paint();
        let _ = st.glass.pop_in();
        STATE.set(Some(st));

        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        // Sync initial hover state if cursor is already inside.
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
            let _ = PostMessageW(
                Some(hwnd),
                WM_MOUSEMOVE,
                WPARAM(0),
                LPARAM(((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize)),
            );
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SETTINGS_HWND.store(0, Ordering::SeqCst);
        if ro_ok {
            RoUninitialize();
        }
        Ok(())
    }
}
