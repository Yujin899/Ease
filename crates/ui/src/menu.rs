//! Compact Smooth-grade liquid-glass right-click context menu for Ease's tray icon.

use crate::controls::{g, Spot, Ui};
use crate::gfx::{Gfx, Layer};
use crate::glass::{GlassPanel, GlidingFrame};
use crate::{resolve_palette, HostBridge, UpdateInfo};
use ease_core::Config;
use ease_platform::{monitor, window};
use ease_shapes::{rect, Palette};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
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
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer, ShowWindow,
    TranslateMessage, IDC_ARROW, MSG, SW_SHOWNORMAL, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_TIMER, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;

const MENU_CLASS: PCWSTR = w!("EaseTrayGlassMenu");
const CLOSE_TIMER_ID: usize = 1;
const CLOSE_ANIM_MS: u32 = 110;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const MENU_W: f32 = 216.0;
const MENU_H: f32 = 186.0;
const SHADOW_PAD: f32 = 28.0;
const RADIUS: f32 = 16.0;

static MENU_HWND: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone, Copy, Debug)]
enum MenuAction {
    OpenUpdate,
    OpenSettings,
    TogglePause,
    Reload,
    Quit,
}

/// Show the liquid-glass tray menu anchored near the current pointer position.
pub fn show(bridge: HostBridge, paused: Arc<AtomicBool>, update: Arc<Mutex<UpdateInfo>>) {
    close_if_open();
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let _ = std::thread::Builder::new()
        .name("ease-tray-menu".to_string())
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Err(err) = run_menu(bridge, paused, update, pt) {
                    eprintln!("[ease-ui] menu error: {err:?}");
                }
            }));
        });
}

pub fn close_if_open() {
    let existing = MENU_HWND.load(Ordering::SeqCst);
    if existing != 0 && window::exists(existing) {
        unsafe {
            let _ = PostMessageW(Some(window::hwnd(existing)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

struct MenuState {
    hwnd: HWND,
    bridge: HostBridge,
    paused: Arc<AtomicBool>,
    update_ver: Option<String>,
    menu_h: f32,
    gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    glass: GlassPanel,
    layer: Layer,
    hover: GlidingFrame,
    scale: f32,
    pal: Palette,
    spots: Vec<Spot<MenuAction>>,
    tracking_mouse: bool,
    closing: bool,
}

thread_local! {
    static MENU: RefCell<Option<MenuState>> = const { RefCell::new(None) };
}

impl MenuState {
    fn paint(&mut self) {
        let pal = self.pal;
        let paused = self.paused.load(Ordering::Relaxed);
        let update_ver = self.update_ver.clone();
        let mut spots = Vec::new();

        let _ = self.layer.paint(MENU_W, self.menu_h, self.scale, |p| {
            let mut ui = Ui::new(p, pal);
            let mut a = ui.p.area().inset(8.0, 8.0);

            if let Some(ver) = &update_ver {
                let r = a.cut_top(38.0).inset(0.0, 1.0);
                ui.push_spot(r, Some(10.0), MenuAction::OpenUpdate);
                let mut q = r.inset(10.0, 0.0);
                ui.p.icon(g::DOWNLOAD, q.cut_left(18.0), 14.0, pal.accent);
                q.cut_left(10.0);
                ui.text(&format!("Update to {ver}"), q, 13.0, 600, pal.text);
                ui.p.circle(r.right() - 14.0, r.cy(), 3.5, pal.accent);
            }

            let items: [(char, &str, bool, MenuAction); 3] = [
                (g::SETTINGS, "Settings", false, MenuAction::OpenSettings),
                (
                    if paused { g::PLAY } else { g::PAUSE },
                    if paused { "Resume Ease" } else { "Pause Ease" },
                    true,
                    MenuAction::TogglePause,
                ),
                (g::REFRESH, "Reload config", false, MenuAction::Reload),
            ];

            for (gl, label, dot, act) in items {
                let r = a.cut_top(38.0).inset(0.0, 1.0);
                ui.push_spot(r, Some(10.0), act);
                let mut q = r.inset(10.0, 0.0);
                ui.p.icon(gl, q.cut_left(18.0), 14.0, pal.dim);
                q.cut_left(10.0);
                ui.text(label, q, 13.0, 400, pal.text);
                if dot {
                    ui.p.circle(
                        r.right() - 14.0,
                        r.cy(),
                        3.5,
                        if paused { pal.warn } else { pal.good },
                    );
                }
            }

            let div = a.cut_top(12.0);
            ui.p.fill(rect(div.x + 8.0, div.cy(), div.w - 16.0, 1.0), 0.0, pal.line);

            let quit_r = a.cut_top(38.0).inset(0.0, 1.0);
            ui.push_spot(quit_r, Some(10.0), MenuAction::Quit);
            let mut q = quit_r.inset(10.0, 0.0);
            ui.p.icon(g::POWER, q.cut_left(18.0), 14.0, pal.bad);
            q.cut_left(10.0);
            ui.text("Quit Ease", q, 13.0, 500, pal.bad);

            spots = ui.spots;
        });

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

    fn hit(&self, x: f32, y: f32) -> Option<&Spot<MenuAction>> {
        self.spots.iter().rev().find(|s| s.r.contains(x, y))
    }
}

unsafe extern "system" fn menu_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (l.0 & 0xffff) as i16 as i32;
            let y = ((l.0 >> 16) & 0xffff) as i16 as i32;
            MENU.with_borrow_mut(|st| {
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
            MENU.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.tracking_mouse = false;
                    let _ = st.hover.hide();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (l.0 & 0xffff) as i16 as i32;
            let y = ((l.0 >> 16) & 0xffff) as i16 as i32;
            MENU.with_borrow_mut(|st| {
                let Some(st) = st else { return };
                let (px, py) = st.to_panel_dip(x, y);
                if let Some(s) = st.hit(px, py) {
                    let msg_id = match s.action {
                        MenuAction::OpenUpdate => st.bridge.open_update_msg,
                        MenuAction::OpenSettings => st.bridge.open_settings_msg,
                        MenuAction::TogglePause => st.bridge.toggle_pause_msg,
                        MenuAction::Reload => st.bridge.reload_msg,
                        MenuAction::Quit => st.bridge.quit_msg,
                    };
                    let _ = PostMessageW(Some(window::hwnd(st.bridge.daemon_hwnd)), msg_id, WPARAM(0), LPARAM(0));
                }
                st.begin_close();
            });
            LRESULT(0)
        }
        WM_ACTIVATE if (w.0 & 0xffff) == WA_INACTIVE as usize => {
            MENU.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.begin_close();
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => {
            MENU.with_borrow_mut(|st| {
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
            MENU.with_borrow_mut(|st| {
                if let Some(st) = st {
                    st.begin_close();
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            MENU.with_borrow_mut(|st| {
                if let Some(st) = st.take() {
                    st.gfx.trim();
                }
            });
            MENU_HWND.store(0, Ordering::SeqCst);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

fn run_menu(
    bridge: HostBridge,
    paused: Arc<AtomicBool>,
    update: Arc<Mutex<UpdateInfo>>,
    anchor: POINT,
) -> Result<()> {
    let update_ver = update
        .lock()
        .ok()
        .and_then(|u| u.newer().map(|r| format!("v{}", r.version)));
    let menu_h = if update_ver.is_some() { MENU_H + 38.0 } else { MENU_H };
    unsafe {
        let ro_ok = RoInitialize(RO_INIT_SINGLETHREADED).is_ok();
        let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?;

        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(menu_proc),
            hInstance: inst.into(),
            lpszClassName: MENU_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let mon = monitor::for_window(window::foreground())
            .or_else(|| monitor::for_window(bridge.daemon_hwnd));
        let dpi = mon.map_or(96, |m| m.dpi);
        let scale = dpi.max(96) as f32 / 96.0;
        let pad_px = (SHADOW_PAD * scale).round() as i32;
        let card_w = (MENU_W * scale).round() as i32;
        let card_h = (menu_h * scale).round() as i32;
        let win_w = card_w + pad_px * 2;
        let win_h = card_h + pad_px * 2;
        let gap = (10.0 * scale).round() as i32;

        // Open below cursor when near top bar (Smooth top bar), or above cursor when near bottom.
        let (card_x, card_y) = if let Some(m) = mon {
            let mid_y = (m.monitor_rect.top + m.monitor_rect.bottom) / 2;
            let y = if anchor.y < mid_y {
                anchor.y + gap
            } else {
                anchor.y - card_h - gap
            };
            let x = (anchor.x - card_w / 2)
                .clamp(m.monitor_rect.left + gap, m.monitor_rect.right - card_w - gap);
            let y = y.clamp(m.monitor_rect.top + gap, m.monitor_rect.bottom - card_h - gap);
            (x, y)
        } else {
            (anchor.x - card_w / 2, anchor.y + gap)
        };

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            MENU_CLASS,
            w!("Ease Menu"),
            WS_POPUP,
            card_x - pad_px,
            card_y - pad_px,
            win_w,
            win_h,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        MENU_HWND.store(window::id(hwnd), Ordering::SeqCst);

        let enable = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &enable as *const _ as _, 4);

        let gfx = Gfx::new()?;
        let target = gfx
            .compositor
            .cast::<ICompositorDesktopInterop>()?
            .CreateDesktopWindowTarget(hwnd, false)?;

        let panel_px = rect(pad_px as f32, pad_px as f32, card_w as f32, card_h as f32);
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

        let mut st = MenuState {
            hwnd,
            bridge,
            paused,
            update_ver,
            menu_h,
            gfx,
            _target: target,
            glass,
            layer,
            hover,
            scale,
            pal,
            spots: Vec::new(),
            tracking_mouse: false,
            closing: false,
        };
        st.paint();
        let _ = st.glass.pop_in();
        MENU.set(Some(st));

        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        MENU_HWND.store(0, Ordering::SeqCst);
        if ro_ok {
            RoUninitialize();
        }
        Ok(())
    }
}
