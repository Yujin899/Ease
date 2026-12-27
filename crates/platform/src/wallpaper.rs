//! Lightweight wallpaper accent colour extraction via Windows Imaging Component (WIC).

use ease_shapes::color::{accent, Color};
use std::path::PathBuf;
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

fn wallpaper_path() -> Option<PathBuf> {
    let mut buf = [0u16; 512];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
        if p.is_file() {
            return Some(p);
        }
    }
    // Fallback to Windows' transcoded wallpaper copy.
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from)?;
    let transcoded = appdata.join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
    transcoded.is_file().then_some(transcoded)
}

/// Sample the current desktop wallpaper (downscaled to <=96px via WIC) and extract
/// a Smooth-compatible accent colour. Returns `None` for greyscale/unreadable wallpapers.
pub fn accent_color() -> Option<Color> {
    let path = wallpaper_path()?;
    let hpath = HSTRING::from(path.as_os_str());

    let rgba = unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(&hpath, None, GENERIC_READ, WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut src: IWICBitmapSource = frame.cast().ok()?;

        let (mut w, mut h) = (0u32, 0u32);
        src.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        const MAX_DIM: u32 = 96;
        if w.max(h) > MAX_DIM {
            let k = MAX_DIM as f64 / w.max(h) as f64;
            w = ((w as f64 * k) as u32).max(1);
            h = ((h as f64 * k) as u32).max(1);
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler.Initialize(&src, w, h, WICBitmapInterpolationModeFant).ok()?;
            src = scaler.cast().ok()?;
        }

        let conv = factory.CreateFormatConverter().ok()?;
        conv.Initialize(
            &src,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;

        let mut rgba = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut rgba).ok()?;
        rgba
    };

    accent(&rgba)
}

/// Read the Windows Personalization accent colour from `HKCU\Software\Microsoft\Windows\DWM\AccentColor`
/// (`0xAABBGGRR` DWORD).
pub fn system_accent_color() -> Option<Color> {
    let mut val = 0u32;
    let mut len = size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut _ as _),
            Some(&mut len),
        )
    }
    .is_ok();
    if !ok {
        return None;
    }
    Some(Color {
        r: (val & 0xff) as f32 / 255.0,
        g: ((val >> 8) & 0xff) as f32 / 255.0,
        b: ((val >> 16) & 0xff) as f32 / 255.0,
        a: 1.0,
    })
}

/// Returns `true` when Windows is configured for Dark mode (`AppsUseLightTheme == 0`).
pub fn system_uses_dark_theme() -> bool {
    let mut val = 0u32;
    let mut len = size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut _ as _),
            Some(&mut len),
        )
    }
    .is_ok();
    !ok || val == 0
}
