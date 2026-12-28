//! Window inspection, DWM corner/border styling, and DPI-exact soft moves.

use crate::monitor::{self, MonitorInfo};
use ease_core::{CornerStyle, Edges, WindowInfo};
use ease_shapes::{irect, IRect};
use windows::core::{w, BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_DEFAULT,
    DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT,
    DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowPlacement,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowArranged, IsWindowVisible,
    IsZoomed, SetWindowPlacement, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, GW_HWNDPREV, GW_OWNER,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, WINDOWPLACEMENT,
    WINDOW_EX_STYLE, WINDOW_STYLE, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_MAXIMIZE, WS_POPUP, WS_THICKFRAME,
};

pub fn hwnd(h: isize) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(h as _)
}

pub fn id(h: windows::Win32::Foundation::HWND) -> isize {
    h.0 as isize
}

pub fn exists(h: isize) -> bool {
    h != 0 && unsafe { IsWindow(Some(hwnd(h))).as_bool() }
}

pub fn is_arranged(h: isize) -> bool {
    h != 0 && unsafe { IsWindowArranged(hwnd(h)).as_bool() }
}

pub fn foreground() -> isize {
    unsafe { id(GetForegroundWindow()) }
}

pub fn is_d3d_fullscreen() -> bool {
    unsafe { SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN) }
}

fn from_rect(r: RECT) -> IRect {
    irect(r.left, r.top, r.right, r.bottom)
}

fn class_name(h: windows::Win32::Foundation::HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn window_title(h: windows::Win32::Foundation::HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// List deduplicated `(exe_basename, friendly_title)` for open top-level apps (for Exclusions UI).
pub fn list_running_apps() -> Vec<(String, String)> {
    use std::collections::HashSet;
    let empty_cfg = ease_core::Config::default();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for h in enum_top_level() {
        let Some(insp) = inspect(h) else { continue };
        if ease_core::classify(&insp.info, &empty_cfg) != ease_core::Decision::Manage {
            continue;
        }
        let exe = std::path::Path::new(&insp.info.exe_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if exe.is_empty() {
            continue;
        }
        let key = exe.to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let title = window_title(hwnd(h));
        let label = if title.is_empty() {
            exe.trim_end_matches(".exe").to_string()
        } else {
            title
        };
        out.push((exe, label));
    }
    out.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    out
}

fn cloaked(h: windows::Win32::Foundation::HWND) -> bool {
    let mut v = 0u32;
    unsafe {
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut v as *mut _ as _, size_of::<u32>() as u32);
    }
    v != 0
}

fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(p);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Enumerate all visible top-level HWNDs from front to back.
pub fn enum_top_level() -> Vec<isize> {
    unsafe extern "system" fn collect(h: windows::Win32::Foundation::HWND, data: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(h).as_bool() } {
            let out = unsafe { &mut *(data.0 as *mut Vec<isize>) };
            out.push(id(h));
        }
        true.into()
    }
    let mut out = Vec::with_capacity(128);
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

#[derive(Clone, Debug)]
pub struct Inspected {
    pub hwnd: isize,
    pub info: WindowInfo,
    pub arranged: bool,
    pub visible_rect: IRect,
    pub edges: Edges,
    pub monitor: MonitorInfo,
}

fn measure_rects(w: windows::Win32::Foundation::HWND) -> Option<(IRect, IRect)> {
    let mut raw = RECT::default();
    unsafe { GetWindowRect(w, &mut raw) }.ok()?;
    let window_rect = from_rect(raw);

    let mut ext = raw;
    let visible_rect = if unsafe {
        DwmGetWindowAttribute(
            w,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext as *mut _ as _,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
    {
        from_rect(ext)
    } else {
        window_rect
    };
    Some((window_rect, visible_rect))
}

/// Read all properties required for filtering and padding decisions.
pub fn inspect(h: isize) -> Option<Inspected> {
    if !exists(h) {
        return None;
    }
    let w = hwnd(h);
    let monitor = monitor::for_window(h)?;
    let (window_rect, visible_rect) = measure_rects(w)?;

    let edges = Edges::from_rects(window_rect, visible_rect);
    let class = class_name(w);

    let style = WINDOW_STYLE(unsafe { GetWindowLongW(w, GWL_STYLE) } as u32);
    let ex = WINDOW_EX_STYLE(unsafe { GetWindowLongW(w, GWL_EXSTYLE) } as u32);
    let visible = unsafe { IsWindowVisible(w).as_bool() };
    let minimized = unsafe { IsIconic(w).as_bool() };
    let zoomed = unsafe { IsZoomed(w).as_bool() };
    let arranged = unsafe { IsWindowArranged(w).as_bool() };
    let has_owner = unsafe { GetWindow(w, GW_OWNER).is_ok_and(|o| !o.is_invalid()) };

    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
    // Store apps host a child CoreWindow inside ApplicationFrameWindow.
    if class == "ApplicationFrameWindow" {
        if let Ok(child) = unsafe { FindWindowExW(Some(w), None, w!("Windows.UI.Core.CoreWindow"), None) } {
            unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
        }
    }
    let exe_name = process_path(pid).unwrap_or_default();

    let info = WindowInfo {
        exe_name,
        class_name: class,
        title: window_title(w),
        visible,
        cloaked: cloaked(w),
        minimized,
        maximized: zoomed || style.contains(WS_MAXIMIZE),
        has_thickframe: style.contains(WS_THICKFRAME),
        has_caption: style.contains(WS_CAPTION),
        is_popup: style.contains(WS_POPUP),
        is_toolwindow: ex.contains(WS_EX_TOOLWINDOW),
        is_noactivate: ex.contains(WS_EX_NOACTIVATE),
        is_click_through: ex.contains(WS_EX_TRANSPARENT | WS_EX_LAYERED),
        is_appwindow: ex.contains(WS_EX_APPWINDOW),
        has_owner,
        window_rect,
        monitor_rect: monitor.monitor_rect,
    };

    Some(Inspected {
        hwnd: h,
        info,
        arranged,
        visible_rect,
        edges,
        monitor,
    })
}

/// Apply native Windows 11 corner rounding preference and an optional DWM border COLORREF
/// (`0x00BBGGRR` or `DWM_COLOR_NONE` / `DWM_COLOR_DEFAULT`).
/// Returns `false` if Windows rejects the call (e.g. elevated window).
pub fn apply_dwm_style(h: isize, corner: CornerStyle, border_colorref: Option<u32>) -> bool {
    let w = hwnd(h);
    let corner_pref = match corner {
        CornerStyle::Round => DWMWCP_ROUND,
        CornerStyle::RoundSmall => DWMWCP_ROUNDSMALL,
        CornerStyle::Square => DWMWCP_DONOTROUND,
        CornerStyle::Default => DWMWCP_DEFAULT,
    }
    .0 as u32;
    let ok = unsafe {
        DwmSetWindowAttribute(
            w,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as _,
            size_of::<u32>() as u32,
        )
    }
    .is_ok();
    if !ok {
        return false;
    }
    if let Some(color) = border_colorref {
        let _ = unsafe {
            DwmSetWindowAttribute(
                w,
                DWMWA_BORDER_COLOR,
                &color as *const _ as _,
                size_of::<u32>() as u32,
            )
        };
    }
    true
}

/// Restore DWM corner preference and border color to Windows defaults.
pub fn restore_dwm_style(h: isize) {
    if !exists(h) {
        return;
    }
    let w = hwnd(h);
    let corner = DWMWCP_DEFAULT.0 as u32;
    let border = DWMWA_COLOR_DEFAULT;
    unsafe {
        let _ = DwmSetWindowAttribute(
            w,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as _,
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            w,
            DWMWA_BORDER_COLOR,
            &border as *const _ as _,
            size_of::<u32>() as u32,
        );
    }
}

struct TransitionGuard(windows::Win32::Foundation::HWND);

impl TransitionGuard {
    fn disable(w: windows::Win32::Foundation::HWND) -> Self {
        let on: u32 = 1;
        unsafe {
            let _ = DwmSetWindowAttribute(
                w,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &on as *const _ as _,
                size_of::<u32>() as u32,
            );
        }
        Self(w)
    }
}

impl Drop for TransitionGuard {
    fn drop(&mut self) {
        let off: u32 = 0;
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.0,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &off as *const _ as _,
                size_of::<u32>() as u32,
            );
        }
    }
}

/// Restore a maximized window to `restore_vis` while keeping Windows 11's native 144Hz GPU
/// DWM shrink transition enabled (no `TransitionGuard`, no interrupting `SetWindowPos`).
pub fn restore_animated(h: isize, restore_vis: IRect, restored_edges: Edges) -> bool {
    if !exists(h) {
        return false;
    }
    let w = hwnd(h);
    unsafe {
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if GetWindowPlacement(w, &mut wp).is_err() {
            return false;
        }
        let target_win = ease_core::apply_frame_edges(restore_vis, restored_edges);
        let (off_x, off_y) = monitor::for_window(h)
            .map(|m| (m.work_area.left - m.monitor_rect.left, m.work_area.top - m.monitor_rect.top))
            .unwrap_or((0, 0));
        wp.showCmd = SW_SHOWNORMAL.0 as u32;
        wp.rcNormalPosition = RECT {
            left: target_win.left - off_x,
            top: target_win.top - off_y,
            right: target_win.right - off_x,
            bottom: target_win.bottom - off_y,
        };
        SetWindowPlacement(w, &wp).is_ok()
    }
}

/// Move a window so its *visible* frame lands exactly on `target_vis` in screen coordinates.
/// If `was_maximized` or `was_arranged` (Windows 11 Aero Snap / Snap Assist), disables DWM
/// transition animations briefly and clears the maximized/arranged state via `SetWindowPlacement`
/// (preserving focus and Z-order for background windows), then re-measures its true restored
/// invisible frame edges and applies one bounded corrective delta pass.
pub fn soft_move(h: isize, target_vis: IRect, was_maximized: bool, was_arranged: bool) -> bool {
    if !exists(h) {
        return false;
    }
    let w = hwnd(h);
    unsafe {
        let needs_unarrange = was_maximized || was_arranged;
        let _guard = needs_unarrange.then(|| TransitionGuard::disable(w));
        let is_fg = GetForegroundWindow() == w;
        let prev_z = (needs_unarrange && !is_fg)
            .then(|| GetWindow(w, GW_HWNDPREV).ok())
            .flatten()
            .filter(|p| !p.is_invalid());

        if needs_unarrange {
            let mut wp = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let placed = if GetWindowPlacement(w, &mut wp).is_ok() {
                let (off_x, off_y) = monitor::for_window(h)
                    .map(|m| (m.work_area.left - m.monitor_rect.left, m.work_area.top - m.monitor_rect.top))
                    .unwrap_or((0, 0));
                wp.showCmd = if is_fg {
                    SW_SHOWNORMAL.0 as u32
                } else {
                    SW_SHOWNOACTIVATE.0 as u32
                };
                wp.rcNormalPosition = RECT {
                    left: target_vis.left - off_x,
                    top: target_vis.top - off_y,
                    right: target_vis.right - off_x,
                    bottom: target_vis.bottom - off_y,
                };
                SetWindowPlacement(w, &wp).is_ok()
            } else {
                false
            };
            if !placed || (was_arranged && IsWindowArranged(w).as_bool()) {
                let cmd = if is_fg { SW_RESTORE } else { SW_SHOWNOACTIVATE };
                let _ = ShowWindow(w, cmd);
            }
        }
        let Some((cur_win, cur_vis)) = measure_rects(w) else {
            return false;
        };
        let true_edges = Edges::from_rects(cur_win, cur_vis);
        let target_win = ease_core::apply_frame_edges(target_vis, true_edges);

        let (insert_after, flags) = match prev_z {
            Some(after) => (Some(after), SWP_NOACTIVATE | SWP_FRAMECHANGED),
            None => (None, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED),
        };
        if SetWindowPos(
            w,
            insert_after,
            target_win.left,
            target_win.top,
            target_win.width(),
            target_win.height(),
            flags,
        )
        .is_err()
        {
            return false;
        }

        // One corrective delta pass for Electron/Chromium apps that alter frame insets post-move.
        if let Some((post_win, post_vis)) = measure_rects(w) {
            let dl = target_vis.left - post_vis.left;
            let dt = target_vis.top - post_vis.top;
            let dr = target_vis.right - post_vis.right;
            let db = target_vis.bottom - post_vis.bottom;
            let any_diff = dl != 0 || dt != 0 || dr != 0 || db != 0;
            let bounded = dl.abs() <= 120 && dt.abs() <= 120 && dr.abs() <= 120 && db.abs() <= 120;
            if any_diff && bounded {
                let corrected = irect(
                    post_win.left + dl,
                    post_win.top + dt,
                    post_win.right + dr,
                    post_win.bottom + db,
                );
                let _ = SetWindowPos(
                    w,
                    None,
                    corrected.left,
                    corrected.top,
                    corrected.width(),
                    corrected.height(),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }

        true
    }
}
