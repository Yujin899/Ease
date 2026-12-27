# Ease

A lightweight Windows 11 window-framing companion built in pure Rust to pair cleanly with [Smooth](https://github.com/fursonek/smooth) without modifying it.

## Features (v1)

- **Native Windows 11 DWM Borders** — Uses `DWMWCP_ROUND` and `DWMWA_BORDER_COLOR` directly inside each window's own frame: zero overlay lag, zero detachment, zero DLL injection.
  - **Active / Inactive distinction:** Focused window gets a tasteful accent-tinted hairline (derived from your wallpaper by default, matching Smooth, or your Windows accent color), while unfocused windows stay quiet dark grey (`#2a2a2e`).
  - **Border styles:** `wallpaper_accent` (default, updates live on wallpaper change), `system_accent` (Windows Personalization accent, updates live), `glass_rim` (neutral `#52525a` hairline), or `custom` hex colors.
- **DPI-Aware Window Padding** — Respects Smooth's AppBar work area (`GetMonitorInfoW -> rcWork`) with zero hardcoded bar heights.
  - **Soft-maximize:** Converts maximized windows into padded floating windows inside `rcWork`, compensating for invisible `DWMWA_EXTENDED_FRAME_BOUNDS` edges with a 1-pass delta correction for consistent gaps across Chromium/Electron/Win32 apps.
  - **Maximize ↔ Un-maximize toggle:** Remembers each window's floating size (with a centered 72% × 76% fallback if already full-sized on launch) and uses Windows 11's native GPU DWM shrink transition on restore.
  - **Snapped windows:** Applies matching outer margins and inner gaps to snapped halves and quarters, clearing Windows 11's `IsWindowArranged` state so side-by-side windows stay rounded too.
- **Zero-Polling & Safe** — Sleeps in `GetMessageW` with a `SetWinEventHook` listener thread and OS directory watch on `config.toml` (auto-reloads edits live, ~0% idle CPU). Explicitly ignores `smooth.exe`, `ease.exe`, system shell classes, overlays, owned dialogs, non-resizable windows, elevated apps (graceful skip), and fullscreen games/videos. Restores DWM defaults cleanly on exit or `--restore`.

## Usage

```powershell
ease.exe                # start silently in the background
ease.exe --install      # install to %LOCALAPPDATA%\Programs\Ease, enable startup, and launch
ease.exe --uninstall    # stop, disable startup, remove installed copy, restore DWM defaults
ease.exe --startup      # enable launching this executable with Windows
ease.exe --no-startup   # disable launching Ease with Windows
ease.exe --verbose      # attach to console and log events
ease.exe --reload       # reload %LOCALAPPDATA%\Ease\config.toml immediately
ease.exe --init-config  # create default %LOCALAPPDATA%\Ease\config.toml
ease.exe --quit         # stop running instance and restore DWM defaults
ease.exe --restore      # restore DWM defaults on all visible windows
ease.exe --version      # print version
ease.exe --help         # show help
```

## Configuration (`%LOCALAPPDATA%\Ease\config.toml`)

Created automatically on first run:

```toml
outer_padding = 10            # logical px (96 DPI)
# padding_top = 10            # optional per-side overrides
# padding_bottom = 10
# padding_left = 10
# padding_right = 10
snap_gap = 8                  # gap between snapped windows (logical px)

border_style = "wallpaper_accent"   # "wallpaper_accent" | "system_accent" | "glass_rim" | "custom"
active_border_color = "#6e6e78"
inactive_border_color = "#2c2c30"

soft_maximize = true
pad_snapped = true

exclude_exes = []             # e.g. ["vlc.exe"]
exclude_classes = []
```

## Build

Requires Windows 11 x64, [Rust](https://rustup.rs), and the Visual Studio C++ build tools:

```powershell
cargo test --workspace
cargo build --release
```

The single standalone binary is emitted at `target\release\ease.exe`.

## License

Dual-licensed under MIT or Apache-2.0. `crates/shapes` is adapted from Smooth's MIT/Apache-2.0 crate.
