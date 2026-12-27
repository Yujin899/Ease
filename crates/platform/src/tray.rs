//! System tray icon (`Shell_NotifyIconW`) compatible with Smooth's Tray island and Explorer.

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, LoadIconW, LoadImageW, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR,
};

const TRAY_UID: u32 = 1;

pub struct TrayIcon {
    hwnd: HWND,
    callback_msg: u32,
    icon: HICON,
    owned_icon: bool,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, callback_msg: u32, tip: &str) -> Self {
        let (icon, owned_icon) = unsafe {
            let inst = GetModuleHandleW(None).ok().map(Into::into);
            let loaded = LoadImageW(inst, PCWSTR(1 as *const u16), IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR)
                .ok()
                .map(|h| HICON(h.0));
            if let Some(ic) = loaded.filter(|i| !i.is_invalid()) {
                (ic, true)
            } else {
                (LoadIconW(None, IDI_APPLICATION).unwrap_or_default(), false)
            }
        };
        let mut tray = Self {
            hwnd,
            callback_msg,
            icon,
            owned_icon,
            added: false,
        };
        tray.add(tip);
        tray
    }

    pub fn add(&mut self, tip: &str) {
        let mut nid = self.base_data();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = self.callback_msg;
        nid.hIcon = self.icon;
        write_tip(&mut nid.szTip, tip);
        self.added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
    }

    pub fn set_tip(&mut self, tip: &str) {
        if !self.added {
            self.add(tip);
            return;
        }
        let mut nid = self.base_data();
        nid.uFlags = NIF_TIP;
        write_tip(&mut nid.szTip, tip);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    pub fn remove(&mut self) {
        if self.added {
            let nid = self.base_data();
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
            self.added = false;
        }
    }

    fn base_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            ..Default::default()
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
        if self.owned_icon && !self.icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

fn write_tip(dst: &mut [u16; 128], text: &str) {
    dst.fill(0);
    for (slot, ch) in dst.iter_mut().take(127).zip(text.encode_utf16()) {
        *slot = ch;
    }
}
