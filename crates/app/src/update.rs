//! Crash-safe GitHub Releases auto-checker, SHA-256 verifier, and self-swap handover updater.

use ease_core::release::{parse_release, Release, UpdateMemory, Version, MAX_BINARY_BYTES, REPO};
use ease_platform::{web, window};
use ease_ui::{UpdateInfo, UpdateStage};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

fn current_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn new_exe(exe: &Path) -> PathBuf {
    exe.with_extension("new.exe")
}

fn old_exe(exe: &Path) -> PathBuf {
    exe.with_extension("old.exe")
}

fn memory_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Ease").join("update.json")
}

fn load_memory() -> UpdateMemory {
    std::fs::read_to_string(memory_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_memory(mem: &UpdateMemory) {
    let p = memory_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(mem) {
        let _ = std::fs::write(p, json);
    }
}

/// Remove leftover `.new.exe` / `.old.exe` files after a successful update.
pub fn clean_leftovers() {
    let exe = current_exe();
    for f in [new_exe(&exe), old_exe(&exe)] {
        let _ = std::fs::remove_file(f);
    }
    let mut mem = load_memory();
    let own = Version::own().to_string();
    if mem.ran != own {
        mem.ran = own;
        mem.failed.clear();
        save_memory(&mem);
    }
}

/// Check GitHub Releases in the background. When `auto_popup` is true (scheduled check), pops the
/// liquid-glass Update & Changelog window once per newly seen version.
pub fn check_async(
    daemon_hwnd: isize,
    open_update_msg: u32,
    info: Arc<Mutex<UpdateInfo>>,
    auto_popup: bool,
    verbose: bool,
) {
    if let Ok(mut guard) = info.lock() {
        if matches!(
            guard.stage,
            UpdateStage::Checking | UpdateStage::Downloading(_) | UpdateStage::Applying
        ) {
            return;
        }
        guard.stage = UpdateStage::Checking;
    }
    ease_ui::settings::notify_refresh();
    ease_ui::update::notify_refresh();

    let _ = std::thread::Builder::new()
        .name("ease-update-check".to_string())
        .spawn(move || {
            let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
            match web::get_text(&url) {
                Ok(body) => {
                    if let Some(rel) = parse_release(&body) {
                        let own = Version::own();
                        let is_newer = rel.version > own;
                        if verbose {
                            println!(
                                "[ease] latest release v{} (installed v{}, newer={is_newer})",
                                rel.version, own
                            );
                        }
                        if let Ok(mut g) = info.lock() {
                            g.stage = if is_newer {
                                UpdateStage::Available
                            } else {
                                UpdateStage::UpToDate
                            };
                            g.release = Some(rel.clone());
                        }
                        ease_ui::settings::notify_refresh();
                        ease_ui::update::notify_refresh();

                        if is_newer && auto_popup {
                            let mut mem = load_memory();
                            if mem.should_notify(rel.version) {
                                save_memory(&mem);
                                unsafe {
                                    let _ = PostMessageW(
                                        Some(window::hwnd(daemon_hwnd)),
                                        open_update_msg,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            }
                        }
                    } else {
                        if let Ok(mut g) = info.lock() {
                            g.stage = UpdateStage::UpToDate;
                        }
                        ease_ui::settings::notify_refresh();
                        ease_ui::update::notify_refresh();
                    }
                }
                Err(err) => {
                    if verbose {
                        eprintln!("[ease] update check failed: {err}");
                    }
                    if let Ok(mut g) = info.lock() {
                        g.stage = if auto_popup {
                            UpdateStage::Idle
                        } else {
                            UpdateStage::Failed("Could not reach GitHub Releases. Check your connection.".into())
                        };
                    }
                    ease_ui::settings::notify_refresh();
                    ease_ui::update::notify_refresh();
                }
            }
        });
}

/// Download, verify (size + SHA-256 + `--version`), swap in place, and hand over to the new binary.
pub fn install_async(daemon_hwnd: isize, quit_msg: u32, info: Arc<Mutex<UpdateInfo>>, verbose: bool) {
    let release = {
        let Ok(mut g) = info.lock() else { return };
        if matches!(g.stage, UpdateStage::Downloading(_) | UpdateStage::Applying) {
            return;
        }
        let Some(rel) = g.newer().cloned() else { return };
        g.stage = UpdateStage::Downloading(0.0);
        rel
    };
    ease_ui::settings::notify_refresh();
    ease_ui::update::notify_refresh();

    let _ = std::thread::Builder::new()
        .name("ease-update-install".to_string())
        .spawn(move || {
            match download_and_swap(&release, &info) {
                Ok(()) => {
                    if verbose {
                        println!("[ease] update v{} staged; handing over", release.version);
                    }
                    unsafe {
                        let _ = PostMessageW(Some(window::hwnd(daemon_hwnd)), quit_msg, WPARAM(0), LPARAM(0));
                    }
                }
                Err(msg) => {
                    if verbose {
                        eprintln!("[ease] update install failed: {msg}");
                    }
                    if let Ok(mut g) = info.lock() {
                        g.stage = UpdateStage::Failed(msg);
                    }
                    ease_ui::settings::notify_refresh();
                    ease_ui::update::notify_refresh();
                }
            }
        });
}

fn download_and_swap(rel: &Release, info: &Arc<Mutex<UpdateInfo>>) -> Result<(), String> {
    let mut last_pct = 0u64;
    let bytes = web::fetch_bytes(&rel.url, MAX_BINARY_BYTES as usize, |got| {
        let pct = (got as u64 * 100 / rel.size.max(1)).min(100);
        if pct >= last_pct + 2 {
            last_pct = pct;
            if let Ok(mut g) = info.lock() {
                g.stage = UpdateStage::Downloading(pct as f32 / 100.0);
            }
            ease_ui::update::notify_refresh();
        }
    })
    .map_err(|e| format!("Download failed: {e}"))?;

    if let Ok(mut g) = info.lock() {
        g.stage = UpdateStage::Applying;
    }
    ease_ui::update::notify_refresh();

    if bytes.len() as u64 != rel.size {
        return Err("Downloaded file size did not match GitHub release.".into());
    }
    let expected_sha = rel
        .sha256
        .as_deref()
        .ok_or_else(|| "Release is missing a SHA-256 checksum — aborted for safety.".to_string())?;
    let actual = web::sha256_hex(&bytes).ok_or_else(|| "SHA-256 verification unavailable.".to_string())?;
    if actual != expected_sha {
        return Err("SHA-256 checksum mismatch — aborted for safety.".into());
    }

    let exe = current_exe();
    let staged = new_exe(&exe);
    let backup = old_exe(&exe);

    {
        let mut f = std::fs::File::create(&staged)
            .map_err(|e| format!("Could not write staged update ({}): {e}", staged.display()))?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("Could not flush staged update: {e}"))?;
    }

    // Smoke-test the downloaded binary (`--version`) before touching the installed copy.
    let expected_ver = format!("Ease {}", rel.version);
    if probe_version(&staged).as_deref() != Some(expected_ver.as_str()) {
        let _ = std::fs::remove_file(&staged);
        return Err("Downloaded binary failed startup self-check.".into());
    }

    // Clear any lingering old backup from a previous update.
    let since = Instant::now();
    while backup.exists() && std::fs::remove_file(&backup).is_err() && since.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(150));
    }

    // Windows allows renaming a running executable even while it cannot be overwritten.
    std::fs::rename(&exe, &backup)
        .and_then(|_| {
            std::fs::rename(&staged, &exe).inspect_err(|_| {
                let _ = std::fs::rename(&backup, &exe);
            })
        })
        .map_err(|e| format!("Could not swap executable: {e}"))?;

    Command::new(&backup)
        .args(["--handover", &std::process::id().to_string(), &rel.version.to_string()])
        .creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            let _ = std::fs::rename(&exe, &staged);
            let _ = std::fs::rename(&backup, &exe);
            format!("Could not launch handover helper: {e}")
        })
}

fn probe_version(exe: &Path) -> Option<String> {
    let mut child = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .ok()?;
    let ok = wait_child(&mut child, Duration::from_secs(20));
    if ok.is_none() {
        let _ = child.kill();
    }
    let out = child.wait_with_output().ok()?;
    ok.filter(|s| *s)
        .map(|_| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn wait_child(child: &mut Child, timeout: Duration) -> Option<bool> {
    let since = Instant::now();
    loop {
        if let Ok(Some(st)) = child.try_wait() {
            return Some(st.success());
        }
        if since.elapsed() > timeout {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_for_pid_exit(pid: u32, timeout_ms: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, timeout_ms);
            let _ = CloseHandle(h);
        }
    }
}

/// Runs as `ease.old.exe --handover <old_pid> <new_ver>`: waits for the old process to exit,
/// launches the new `ease.exe`, verifies it starts cleanly, and rolls back automatically on failure.
pub fn run_handover(old_pid: u32, version: &str, msg_class: PCWSTR) {
    wait_for_pid_exit(old_pid, 15_000);

    let me = current_exe();
    let target = me.with_extension("").with_extension("exe");
    if target == me {
        return;
    }

    let launched = Command::new(&target)
        .creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0)
        .spawn();

    let healthy = launched.is_ok_and(|mut child| {
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(12) {
            if let Ok(Some(st)) = child.try_wait() {
                return st.success();
            }
            let alive = unsafe { FindWindowW(msg_class, None).ok().is_some_and(|h| !h.is_invalid()) };
            if alive {
                return true;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let _ = child.kill();
        false
    });

    if !healthy {
        // Automatic rollback to the previous working executable.
        let bad = new_exe(&target);
        let _ = std::fs::remove_file(&bad);
        let _ = std::fs::rename(&target, &bad);
        if std::fs::rename(&me, &target).is_ok() {
            let mut mem = load_memory();
            mem.failed = version.to_string();
            save_memory(&mem);
            let _ = Command::new(&target)
                .creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0)
                .spawn();
        }
    }
}
