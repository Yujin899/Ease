# Ease

A lightweight Windows 11 window-framing companion built in pure Rust to pair cleanly with [Smooth](https://github.com/fursonek/smooth) without modifying it.

## Features (v2)

- **Native Windows 11 DWM Borders** — Uses `DWMWCP_ROUND` and `DWMWA_BORDER_COLOR` directly inside each window's own frame: zero overlay lag, zero detachment, zero DLL injection.
  - **Active / Inactive distinction:** Focused window gets a crisp accent-tinted hairline (derived from your wallpaper by default, matching Smooth, or your Windows accent color), while unfocused windows stay quiet dark grey (`#2a2a2e`).
  - **Border styles:** `wallpaper_accent` (default, updates live on wallpaper change), `system_accent` (Windows Personalization accent, updates live), `glass_rim` (neutral `#6e6e78` hairline), or `custom` hex colors.
- **Smooth-Style Liquid-Glass Settings & Tray UI** — Built natively in pure Rust with `Windows.UI.Composition` (`HostBackdropBrush` + saturation lift + wallpaper-tinted glass + top-lit rim + soft contact shadow) and Direct2D/DirectWrite on WARP. Spins up on demand and releases memory when closed.
  - **Layout, Borders, Exclusions & System pages:** Live padding & snap-gap sliders, live active/inactive corner preview, colour swatches, one-click open-app exclusions, Pause/Resume, Start with Windows, and Auto/Dark/Light glass theme.
  - **System Tray icon & glass quick menu:** Integrates cleanly into Smooth's Tray island (left-click toggles Settings, right-click opens a matching liquid-glass menu).
- **Auto-Updates & Changelog** — Checks GitHub Releases in the background over native WinHTTP, pops open a liquid-glass Changelog card once per new release, verifies file size + BCrypt SHA-256 + `--version` smoke test, and swaps in place with automatic rollback on failure.
- **DPI-Aware Window Padding** — Respects Smooth's AppBar work area (`GetMonitorInfoW -> rcWork`) with zero hardcoded bar heights.
  - **Soft-maximize:** Converts maximized windows into padded floating windows inside `rcWork`, compensating for invisible `DWMWA_EXTENDED_FRAME_BOUNDS` edges with a 1-pass delta correction for consistent gaps across Chromium/Electron/Win32 apps.
  - **Maximize ↔ Un-maximize toggle:** Remembers each window's floating size (with a centered 72% × 76% fallback if already full-sized on launch) and uses Windows 11's native GPU DWM shrink transition on restore.
  - **Snapped windows:** Applies matching outer margins and inner gaps to snapped halves and quarters, clearing Windows 11's `IsWindowArranged` state so side-by-side windows stay rounded too.
- **Zero-Polling & Safe** — Sleeps in `GetMessageW` with a `SetWinEventHook` listener thread and OS directory watch on `config.toml` (auto-reloads edits live, ~0% idle CPU). Explicitly ignores `smooth.exe`, `ease.exe`, system shell classes, overlays, owned dialogs, non-resizable windows, elevated apps (graceful skip), and fullscreen games/videos. Restores DWM defaults cleanly on exit or `--restore`.

## Usage

```powershell
ease.exe                # start Ease, or open Settings if already running
ease.exe --settings     # open the liquid-glass Settings window
ease.exe --update       # check GitHub Releases and open the Update & Changelog window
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
corner_style = "round"              # "round" | "round_small" | "square" | "default"
active_border_color = "#6e6e78"
inactive_border_color = "none"      # "none" | "default" | "#rrggbb"

soft_maximize = true
pad_snapped = true
ui_theme = "auto"             # "auto" | "dark" | "light"

exclude_exes = []             # e.g. ["vlc.exe"] (treated as mode = "ignore")
exclude_classes = []

# Optional per-window rules (first matching rule wins):
# [[window_rules]]
# exe = "spotify.exe"
# mode = "float"              # "manage" | "float" | "ignore"
# corner_style = "round_small"
# active_border_color = "#1db954"
# inactive_border_color = "none"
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
