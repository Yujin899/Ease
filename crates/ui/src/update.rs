//! Smooth-style liquid-glass Update Available & Changelog window.

use crate::controls::{g, ButtonKind, Spot, Ui};
use crate::gfx::{Gfx, Layer};
use crate::glass::{GlassPanel, GlidingFrame};
use crate::{resolve_palette, HostBridge, UpdateInfo, UpdateStage};
use ease_core::{Config, Note, Release, Version};
use ease_platform::{monitor, window};
use ease_shapes::{rect, Palette, Rect};
use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::*;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, RoInitialize, RoUninitialize, DQTAT_COM_STA,
    DQTYPE_THREAD_CURRENT, RO_INIT_SINGLETHREADED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer,
    ShowWindow, TranslateMessage, HTCAPTION, IDC_ARROW, MSG, SW_SHOWNORMAL, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_TIMER, WNDCLASSW,
    WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;

const UPDATE_CLASS: PCWSTR = w!("EaseUpdateGlassWindow");
const CLOSE_TIMER_ID: usize = 1;
const CLOSE_ANIM_MS: u32 = 120;
const REFRESH_MSG: u32 = WM_APP + 21;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PANEL_W: f32 = 460.0;
const PANEL_H: f32 = 420.0;
const SHADOW_PAD: f32 = 32.0;
const RADIUS: f32 = 22.0;
const PAD: f32 = 22.0;

static UPDATE_HWND: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone, Debug)]
enum UpdateAction {
    Close,
    Install,
    Check,
    OpenUrl(String),
}

/// Open or focus the liquid-glass Update & Changelog window.
pub fn open(bridge: HostBridge, info: Arc<Mutex<UpdateInfo>>) {
    let existing = UPDATE_HWND.load(Ordering::SeqCst);
    if existing != 0 && window::exists(existing) {
        unsafe {
            let _ = ShowWindow(window::hwnd(existing), SW_SHOWNORMAL);
            let _ = SetForegroundWindow(window::hwnd(existing));
            let _ = PostMessageW(Some(window::hwnd(existing)), REFRESH_MSG, WPARAM(0), LPARAM(0));
        }
        return;
    }

    let _ = std::thread::Builder::new()
        .name("ease-update-ui".to_string())
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Err(err) = run_update_window(bridge, info) {
                    eprintln!("[ease-ui] update window error: {err:?}");
                }
            }));
        });
}

pub fn notify_refresh() {
    let existing = UPDATE_HWND.load(Ordering::SeqCst);
    if existing != 0 && window::exists(existing) {
        unsafe {
            let _ = PostMessageW(Some(window::hwnd(existing)), REFRESH_MSG, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn close_if_open() {
    let existing = UPDATE_HWND.load(Ordering::SeqCst);
    if existing != 0 && window::exists(existing) {
        unsafe {
            let _ = PostMessageW(Some(window::hwnd(existing)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

struct UpdateWinState {
    hwnd: HWND,
    bridge: HostBridge,
    info: Arc<Mutex<UpdateInfo>>,
    gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    glass: GlassPanel,
    layer: Layer,
    hover: GlidingFrame,
    scale: f32,
    pal: Palette,
    scroll_y: f32,
    max_scroll: f32,
    spots: Vec<Spot<UpdateAction>>,
    tracking_mouse: bool,
    closing: bool,
}

thread_local! {
    static UPD: RefCell<Option<UpdateWinState>> = const { RefCell::new(None) };
}

impl UpdateWinState {
    fn paint(&mut self) {
        let pal = self.pal;
        let snapshot = self
            .info
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let own = Version::own();
        let newer = snapshot.newer().cloned();
        let mut scroll_y = self.scroll_y;
        let mut max_scroll = 0.0f32;
        let mut spots = Vec::new();

        let _ = self.layer.paint(PANEL_W, PANEL_H, self.scale, |p| {
            let mut ui = Ui::new(p, pal);
            let mut a = ui.p.area().inset(PAD, PAD);

            // Header with Ease emblem, title, subtitle, and Close button.
            let mut head = a.cut_top(48.0);
            ui.icon_button(rect(head.right() - 30.0, head.y, 30.0, 30.0), g::CLOSE, UpdateAction::Close);
            head.cut_right(36.0);
            ui.brand_mark(head.cut_left(40.0).center(38.0, 38.0));
            head.cut_left(12.0);
            let shown_ver = snapshot.release.as_ref().map_or(own, |r| r.version);
            ui.text(
                &format!("Ease {shown_ver}"),
                rect(head.x, head.y + 1.0, head.w, 25.0),
                19.0,
                600,
                pal.text,
            );
            let sub = match (&snapshot.stage, newer.is_some()) {
                (_, true) => format!("You have {own} — a new release is ready"),
                (UpdateStage::Checking, _) => "Checking GitHub Releases…".to_string(),
                (UpdateStage::UpToDate, _) => "You're running the latest version".to_string(),
                (UpdateStage::Failed(_), _) => "Update check could not complete".to_string(),
                _ => format!("Installed version {own}"),
            };
            ui.text(&sub, rect(head.x, head.y + 27.0, head.w, 18.0), 12.5, 400, pal.dim);

            // Footer controls (38px tall).
            let mut foot = a.cut_bottom(38.0);
            a.cut_bottom(14.0);

            // Optional error message above footer.
            if let UpdateStage::Failed(err) = &snapshot.stage {
                let eh = ui.p.measure_wrap(err, 12.0, 400, a.w).1.ceil().min(48.0);
                let er = a.cut_bottom(eh + 8.0);
                ui.para(err, rect(er.x, er.y + 4.0, er.w, eh), 12.0, pal.bad);
            }

            // Changelog card in the middle.
            a.cut_top(14.0);
            ui.p.fill(a, 14.0, pal.card);
            let notes_box = a.inset(14.0, 12.0);
            let total_h = measure_notes(&ui, snapshot.release.as_ref(), notes_box.w - 8.0);
            max_scroll = (total_h - notes_box.h).max(0.0);
            scroll_y = scroll_y.clamp(0.0, max_scroll);

            ui.p.clip(notes_box);
            let content_w = if max_scroll > 0.0 { notes_box.w - 8.0 } else { notes_box.w };
            draw_notes(
                &ui,
                snapshot.release.as_ref(),
                &snapshot.stage,
                rect(notes_box.x, notes_box.y - scroll_y, content_w, total_h + 24.0),
            );
            ui.p.unclip();

            if max_scroll > 0.5 && total_h > 0.0 {
                let track_h = notes_box.h - 4.0;
                let thumb_h = ((notes_box.h / total_h) * track_h).clamp(24.0, track_h);
                let thumb_y = notes_box.y + 2.0 + (scroll_y / max_scroll) * (track_h - thumb_h);
                ui.p.fill(
                    rect(notes_box.right() - 3.0, thumb_y, 3.0, thumb_h),
                    1.5,
                    pal.dim.alpha(0.35),
                );
            }

            // Footer: morphs into Smooth's dual-clipped progress bar while downloading/applying.
            match snapshot.stage {
                UpdateStage::Downloading(frac) => {
                    let v = frac.clamp(0.0, 1.0);
                    let pct = (v * 100.0).round() as u32;
                    let label = format!("Downloading update… {pct}%");
                    let done = foot.w * v;
                    for (x, w, bg, fg) in [
                        (foot.x + done, foot.w - done, pal.track, pal.text),
                        (foot.x, done, pal.accent, pal.on_accent),
                    ] {
                        if w > 0.5 {
                            ui.p.clip(rect(x, foot.y, w, foot.h));
                            ui.p.fill(foot, 12.0, bg);
                            ui.center(&label, foot, 13.0, 600, fg);
                            ui.p.unclip();
                        }
                    }
                }
                UpdateStage::Applying => {
                    ui.p.fill(foot, 12.0, pal.accent);
                    ui.center("Verifying & restarting Ease…", foot, 13.0, 600, pal.on_accent);
                }
                _ => {
                    if let Some(rel) = &snapshot.release {
                        let label = "All changes";
                        let w = ui.p.measure(label, 12.5, 600) + 22.0;
                        let left_r = foot.cut_left(w);
                        ui.button(left_r, None, label, ButtonKind::Quiet, UpdateAction::OpenUrl(rel.page.clone()));
                    }
                    if newer.is_some() {
                        let lbl = if matches!(snapshot.stage, UpdateStage::Failed(_)) {
                            "Try again"
                        } else {
                            "Update now"
                        };
                        let w = (ui.p.measure(lbl, 12.5, 600) + 34.0).max(108.0);
                        ui.button(
                            foot.cut_right(w),
                            Some(g::DOWNLOAD),
                            lbl,
                            ButtonKind::Primary,
                            UpdateAction::Install,
                        );
                        foot.cut_right(6.0);
                        let lw = ui.p.measure("Later", 12.5, 600) + 24.0;
                        ui.button(foot.cut_right(lw), None, "Later", ButtonKind::Quiet, UpdateAction::Close);
                    } else {
                        let cw = ui.p.measure("Close", 12.5, 600) + 28.0;
                        ui.button(foot.cut_right(cw), None, "Close", ButtonKind::Normal, UpdateAction::Close);
                        if !matches!(snapshot.stage, UpdateStage::Checking) {
                            foot.cut_right(6.0);
                            let rw = ui.p.measure("Check again", 12.5, 600) + 26.0;
                            ui.button(foot.cut_right(rw), None, "Check again", ButtonKind::Quiet, UpdateAction::Check);
                        }
                    }
                }
            }

            spots = ui.spots;
        });

        self.scroll_y = scroll_y;
        self.max_scroll = max_scroll;
        self.spots = spots;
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

    fn hit(&self, x: f32, y: f32) -> Option<&Spot<UpdateAction>> {
        self.spots.iter().rev().find(|s| s.r.contains(x, y))
    }
}

fn measure_notes(ui: &Ui<'_, '_, UpdateAction>, release: Option<&Release>, w: f32) -> f32 {
    let Some(rel) = release else {
        return 32.0;
    };
    if rel.notes.is_empty() {
        return 32.0;
    }
    let mut y = 0.0;
    for (i, n) in rel.notes.iter().enumerate() {
        let (text, indent, size, weight, gap) = match n {
            Note::Head(t) => (t.as_str(), 0.0, 12.5, 600, if i > 0 { 12.0 } else { 0.0 }),
            Note::Item(t) => (t.as_str(), 14.0, 13.0, 400, 7.0),
            Note::Text(t) => (t.as_str(), 0.0, 13.0, 400, 7.0),
        };
        let h = ui.p.measure_wrap(text, size, weight, (w - indent).max(40.0)).1.ceil();
        y += gap + h;
    }
    y + 4.0
}

fn draw_notes(ui: &Ui<'_, '_, UpdateAction>, release: Option<&Release>, stage: &UpdateStage, area: Rect) {
    let Some(rel) = release else {
        let msg = if matches!(stage, UpdateStage::Checking) {
            "Fetching latest release notes from GitHub…"
        } else {
            "No newer release found on GitHub yet."
        };
        ui.para(msg, area, 13.0, ui.c.dim);
        return;
    };
    if rel.notes.is_empty() {
        ui.para("Open 'All changes' below to read the full release notes on GitHub.", area, 13.0, ui.c.dim);
        return;
    }
    let mut y = area.y;
    for (i, n) in rel.notes.iter().enumerate() {
        match n {
            Note::Head(t) => {
                if i > 0 {
                    y += 12.0;
                }
                let h = ui.p.measure_wrap(t, 12.5, 600, area.w).1.ceil();
                ui.text(t, rect(area.x, y, area.w, h + 2.0), 12.5, 600, ui.c.dim);
                y += h;
            }
            Note::Item(t) => {
                if i > 0 {
                    y += 7.0;
                }
                ui.p.circle(area.x + 4.0, y + 8.5, 2.5, ui.c.accent);
                let h = ui.para(t, rect(area.x + 14.0, y, (area.w - 14.0).max(40.0), 400.0), 13.0, ui.c.text);
                y += h.ceil();
            }
            Note::Text(t) => {
                if i > 0 {
                    y += 7.0;
                }
                let h = ui.para(t, rect(area.x, y, area.w, 400.0), 13.0, ui.c.text);
                y += h.ceil();
            }
        }
    }
}

unsafe extern "system" fn update_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        REFRESH_MSG => {
            UPD.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.paint();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (l.0 & 0xffff) as i16 as i32;
            let y = ((l.0 >> 16) & 0xffff) as i16 as i32;
            UPD.with_borrow_mut(|st| {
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
                if let Some(s) = st.hit(px, py) {
                    if let Some(rad) = s.glow {
                        let _ = st.hover.go(s.r.scale(st.scale), rad * st.scale);
                    }
                } else {
                    let _ = st.hover.hide();
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            UPD.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.tracking_mouse = false;
                    let _ = st.hover.hide();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (l.0 & 0xffff) as i16 as i32;
            let y = ((l.0 >> 16) & 0xffff) as i16 as i32;
            let mut drag = false;
            UPD.with_borrow_mut(|st| {
                let Some(st) = st else { return };
                let (px, py) = st.to_panel_dip(x, y);
                if let Some(s) = st.hit(px, py).cloned() {
                    match s.action {
                        UpdateAction::Close => st.begin_close(),
                        UpdateAction::Install => {
                            let _ = PostMessageW(
                                Some(window::hwnd(st.bridge.daemon_hwnd)),
                                st.bridge.install_update_msg,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        UpdateAction::Check => {
                            let _ = PostMessageW(
                                Some(window::hwnd(st.bridge.daemon_hwnd)),
                                st.bridge.check_update_msg,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        UpdateAction::OpenUrl(url) => {
                            let _ = Command::new("explorer.exe")
                                .arg(url)
                                .creation_flags(CREATE_NO_WINDOW)
                                .spawn();
                        }
                    }
                } else if rect(0.0, 0.0, PANEL_W, PANEL_H).contains(px, py) {
                    drag = true;
                }
            });
            if drag {
                let _ = ReleaseCapture();
                let _ = SendMessageW(h, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as i16) as f32;
            UPD.with_borrow_mut(|st| {
                let Some(st) = st else { return };
                if st.max_scroll > 0.0 {
                    st.scroll_y = (st.scroll_y - delta * 0.42).clamp(0.0, st.max_scroll);
                    st.paint();
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => {
            UPD.with_borrow_mut(|st| {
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
            UPD.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.begin_close();
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            UPD.with_borrow_mut(|st| {
                if let Some(st) = st.take() {
                    st.gfx.trim();
                }
            });
            UPDATE_HWND.store(0, Ordering::SeqCst);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

fn run_update_window(bridge: HostBridge, info: Arc<Mutex<UpdateInfo>>) -> Result<()> {
    unsafe {
        let ro_ok = RoInitialize(RO_INIT_SINGLETHREADED).is_ok();
        let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?;

        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(update_proc),
            hInstance: inst.into(),
            lpszClassName: UPDATE_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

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
            (260, 160)
        };

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            UPDATE_CLASS,
            w!("Ease Update"),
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
        UPDATE_HWND.store(window::id(hwnd), Ordering::SeqCst);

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
        let config = std::fs::read_to_string(&bridge.config_path)
            .ok()
            .and_then(|t| Config::parse(&t).ok())
            .unwrap_or_default();
        let (pal, _, _) = resolve_palette(&config);
        glass.apply_palette(&pal)?;

        let hover = GlidingFrame::new(&gfx, (panel_px.w, panel_px.h), pal.glow)?;
        let layer = gfx.layer()?;
        let kids = glass.content.Children()?;
        kids.InsertAtTop(&hover.visual)?;
        kids.InsertAtTop(&layer.visual)?;
        target.SetRoot(&glass.root)?;

        let mut st = UpdateWinState {
            hwnd,
            bridge,
            info,
            gfx,
            _target: target,
            glass,
            layer,
            hover,
            scale,
            pal,
            scroll_y: 0.0,
            max_scroll: 0.0,
            spots: Vec::new(),
            tracking_mouse: false,
            closing: false,
        };
        st.paint();
        let _ = st.glass.pop_in();
        UPD.set(Some(st));

        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        UPDATE_HWND.store(0, Ordering::SeqCst);
        if ro_ok {
            RoUninitialize();
        }
        Ok(())
    }
}
