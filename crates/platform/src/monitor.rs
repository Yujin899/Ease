//! Monitor geometry, Smooth's `rcWork` work area, and per-monitor DPI queries.

use crate::window::hwnd;
use ease_shapes::{irect, IRect};
use windows::core::BOOL;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub handle: isize,
    pub monitor_rect: IRect,
    pub work_area: IRect,
    pub dpi: u32,
}

/// Enable Per-Monitor V2 DPI awareness before creating windows or querying rects.
pub fn set_dpi_aware() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn from_rect(r: RECT) -> IRect {
    irect(r.left, r.top, r.right, r.bottom)
}

fn query_monitor(m: HMONITOR) -> Option<MonitorInfo> {
    if m.is_invalid() {
        return None;
    }
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(m, &mut info).as_bool() {
            return None;
        }
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        Some(MonitorInfo {
            handle: m.0 as isize,
            monitor_rect: from_rect(info.rcMonitor),
            work_area: from_rect(info.rcWork),
            dpi: dpi_x.max(96),
        })
    }
}

/// Query the monitor (and its current `rcWork` + DPI) nearest to `h`.
pub fn for_window(h: isize) -> Option<MonitorInfo> {
    let m = unsafe { MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST) };
    query_monitor(m)
}

/// Enumerate all connected monitors with their current `rcWork` and DPI.
pub fn all() -> Vec<MonitorInfo> {
    unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
        if let Some(info) = query_monitor(m) {
            out.push(info);
        }
        true.into()
    }
    let mut out = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut out as *mut _ as isize));
    }
    out
}
