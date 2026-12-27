//! Zero-polling directory watcher for live `%LOCALAPPDATA%\Ease\config.toml` reloads.

use crate::window;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
};
use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Watch `dir` for file changes and post `reload_msg` to `msg_hwnd` (debounced 150ms).
pub fn watch_dir(dir: PathBuf, msg_hwnd: isize, reload_msg: u32) {
    let _ = std::thread::Builder::new()
        .name("ease-config-watch".to_string())
        .spawn(move || unsafe {
            let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
            let Ok(handle) = FindFirstChangeNotificationW(
                PCWSTR(wide.as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
            ) else {
                return;
            };
            if handle.is_invalid() {
                return;
            }

            loop {
                if WaitForSingleObject(handle, INFINITE) != WAIT_OBJECT_0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
                if !window::exists(msg_hwnd) {
                    break;
                }
                let _ = PostMessageW(Some(window::hwnd(msg_hwnd)), reload_msg, WPARAM(0), LPARAM(0));
                if FindNextChangeNotification(handle).is_err() {
                    break;
                }
            }

            let _ = FindCloseChangeNotification(handle);
        });
}
