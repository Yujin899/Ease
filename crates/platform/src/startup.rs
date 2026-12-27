//! Current-user Windows startup registration (`HKCU\...\Run`) and install paths.

use std::path::{Path, PathBuf};
use windows::core::{Result, HSTRING};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Task Manager's enabled/disabled override for `Run` entries.
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APP_NAME: &str = "Ease";

pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Programs").join("Ease")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("ease.exe")
}

/// Enable or disable Ease in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,
/// clearing any stale Task Manager `StartupApproved\Run` override so it shows as Enabled.
pub fn set_autostart(exe_path: &Path, enabled: bool) -> Result<()> {
    let name = HSTRING::from(APP_NAME);
    let approved = HSTRING::from(APPROVED_KEY);
    let run = HSTRING::from(RUN_KEY);

    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &approved, &name);
    }

    if enabled {
        let cmd = format!("\"{}\"", exe_path.display());
        let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &run,
                &name,
                REG_SZ.0,
                Some(wide.as_ptr() as _),
                (wide.len() * 2) as u32,
            )
            .ok()
        }
    } else {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &run, &name);
        }
        Ok(())
    }
}

/// Returns `true` when Ease is registered in `HKCU\...\Run` and not disabled in Task Manager.
pub fn is_autostart_enabled() -> bool {
    let name = HSTRING::from(APP_NAME);
    let run = HSTRING::from(RUN_KEY);
    let mut len = 0u32;
    let present = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &run,
            &name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut len),
        )
    }
    .is_ok()
        && len > 2;
    if !present {
        return false;
    }

    let approved = HSTRING::from(APPROVED_KEY);
    let mut buf = [0u8; 16];
    let mut blen = buf.len() as u32;
    let has_approved = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &approved,
            &name,
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut blen),
        )
    }
    .is_ok()
        && blen > 0;
    // Task Manager sets the low bit of byte 0 when disabled (e.g. 0x03).
    !has_approved || (buf[0] & 1) == 0
}
