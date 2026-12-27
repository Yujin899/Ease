//! WARP Direct2D + DirectWrite + Windows.UI.Composition drawing surfaces and vector painter.

use ease_shapes::{rect, Color, Rect};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::*;
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Win32::Foundation::{HMODULE, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice3};
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorInterop};
use windows::UI::Composition::*;
use windows_numerics::{Matrix3x2, Vector2};

const ICONS: &str = "Segoe Fluent Icons";
const ICONS_FALLBACK: &str = "Segoe MDL2 Assets";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: u16,
    pub align: Align,
    pub color: Color,
    pub wrap: bool,
}

type FormatKey = (u32, u16, Align, bool, bool);
type WidthCache = HashMap<(String, u32, u16), (f32, f32)>;

pub struct SharedFonts {
    dwrite: IDWriteFactory,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
    tabular: IDWriteTypography,
    widths: RefCell<WidthCache>,
    has_fluent: bool,
    has_var_text: bool,
    has_var_display: bool,
}

impl SharedFonts {
    fn new() -> Result<Self> {
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let tabular = dwrite.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            let has_fluent = font_exists(&dwrite, ICONS);
            let has_var_text = font_exists(&dwrite, "Segoe UI Variable Text");
            let has_var_display = font_exists(&dwrite, "Segoe UI Variable Display");
            Ok(Self {
                dwrite,
                formats: Default::default(),
                tabular,
                widths: Default::default(),
                has_fluent,
                has_var_text,
                has_var_display,
            })
        }
    }

    fn format(&self, size: f32, weight: u16, align: Align, wrap: bool, icon: bool) -> Result<IDWriteTextFormat> {
        let key = ((size * 100.0) as u32, weight, align, wrap, icon);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        unsafe {
            let name = if icon {
                HSTRING::from(if self.has_fluent { ICONS } else { ICONS_FALLBACK })
            } else if size >= 18.0 && self.has_var_display {
                HSTRING::from("Segoe UI Variable Display")
            } else if self.has_var_text {
                HSTRING::from("Segoe UI Variable Text")
            } else {
                HSTRING::from("Segoe UI")
            };
            let f = self.dwrite.CreateTextFormat(
                &name,
                None,
                DWRITE_FONT_WEIGHT(weight as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            f.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            f.SetParagraphAlignment(if wrap {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            })?;
            f.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            if !icon {
                let dots = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
                f.SetTrimming(
                    &DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    },
                    &dots,
                )?;
            }
            self.formats.borrow_mut().insert(key, f.clone());
            Ok(f)
        }
    }

    fn layout(&self, text: &str, size: f32, weight: u16, wrap: Option<f32>) -> Result<IDWriteTextLayout> {
        unsafe {
            let f = self.format(size, weight, Align::Left, wrap.is_some(), false)?;
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let l = self
                .dwrite
                .CreateTextLayout(&utf16, &f, wrap.unwrap_or(1e5), 1e5)?;
            l.SetTypography(
                &self.tabular,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: u32::MAX,
                },
            )?;
            Ok(l)
        }
    }

    pub fn measure(&self, text: &str, size: f32, weight: u16, wrap: Option<f32>) -> (f32, f32) {
        let key = (text.to_string(), (size * 100.0) as u32, weight);
        if let Some(m) = self.widths.borrow().get(&key).filter(|_| wrap.is_none()) {
            return *m;
        }
        let mut m = DWRITE_TEXT_METRICS::default();
        let Ok(()) = self
            .layout(text, size, weight, wrap)
            .and_then(|l| unsafe { l.GetMetrics(&mut m) })
        else {
            return (0.0, 0.0);
        };
        let out = (m.widthIncludingTrailingWhitespace, m.height);
        if wrap.is_none() {
            let mut w = self.widths.borrow_mut();
            if w.len() > 1000 {
                w.clear();
            }
            w.insert(key, out);
        }
        out
    }
}

fn font_exists(dwrite: &IDWriteFactory, name: &str) -> bool {
    unsafe {
        let mut col = None;
        let (mut idx, mut ok) = (0u32, BOOL(0));
        dwrite.GetSystemFontCollection(&mut col, false).is_ok()
            && col.is_some_and(|c: IDWriteFontCollection| {
                c.FindFamilyName(&HSTRING::from(name), &mut idx, &mut ok).is_ok()
            })
            && ok.as_bool()
    }
}

fn d3d_device() -> Result<ID3D11Device> {
    unsafe {
        let mut dev = None;
        let mut last = Error::empty();
        // WARP keeps RAM tiny (~15 MB vs ~110 MB for a hardware D3D11 device); blur & springs still run on GPU.
        for kind in [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] {
            match D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            ) {
                Ok(()) => break,
                Err(e) => last = e,
            }
        }
        dev.ok_or(last)
    }
}

pub struct Gfx {
    pub compositor: Compositor,
    device: ID2D1Device,
    d3d: ID3D11Device,
    surfaces: CompositionGraphicsDevice,
    pub fonts: Rc<SharedFonts>,
}

impl Gfx {
    pub fn new() -> Result<Rc<Self>> {
        unsafe {
            let compositor = Compositor::new()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d3d = d3d_device()?;
            let device = factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
            let surfaces = compositor
                .cast::<ICompositorInterop>()?
                .CreateGraphicsDevice(&device)?;
            Ok(Rc::new(Self {
                compositor,
                device,
                d3d,
                surfaces,
                fonts: Rc::new(SharedFonts::new()?),
            }))
        }
    }

    pub fn layer(self: &Rc<Self>) -> Result<Layer> {
        Ok(Layer {
            visual: self.compositor.CreateSpriteVisual()?,
            brush: self.compositor.CreateSurfaceBrush()?,
            gfx: self.clone(),
            surface: RefCell::new(None),
            size: Cell::new((0, 0)),
        })
    }

    pub fn trim(&self) {
        unsafe {
            self.device.ClearResources(0);
            if let Ok(d) = self.d3d.cast::<IDXGIDevice3>() {
                d.Trim();
            }
        }
    }
}

pub struct Layer {
    pub visual: SpriteVisual,
    brush: CompositionSurfaceBrush,
    gfx: Rc<Gfx>,
    surface: RefCell<Option<CompositionDrawingSurface>>,
    size: Cell<(i32, i32)>,
}

impl Layer {
    pub fn paint(&self, w: f32, h: f32, scale: f32, draw: impl FnOnce(&mut Painter)) -> Result<()> {
        let px = ((w * scale).ceil().max(1.0) as i32, (h * scale).ceil().max(1.0) as i32);
        unsafe {
            let mut slot = self.surface.borrow_mut();
            if slot.is_none() {
                let s = self.gfx.surfaces.CreateDrawingSurface(
                    Size {
                        Width: px.0 as f32,
                        Height: px.1 as f32,
                    },
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    DirectXAlphaMode::Premultiplied,
                )?;
                self.brush.SetSurface(&s)?;
                self.brush.SetStretch(CompositionStretch::None)?;
                self.brush.SetHorizontalAlignmentRatio(0.0)?;
                self.brush.SetVerticalAlignmentRatio(0.0)?;
                self.visual.SetBrush(&self.brush)?;
                *slot = Some(s);
                self.size.set(px);
            }
            let interop: ICompositionDrawingSurfaceInterop = slot.as_ref().unwrap().cast()?;
            if self.size.get() != px {
                interop.Resize(SIZE { cx: px.0, cy: px.1 })?;
                self.size.set(px);
            }
            self.visual.SetSize(Vector2 {
                X: px.0 as f32,
                Y: px.1 as f32,
            })?;
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut at)?;
            dc.SetDpi(96.0, 96.0);
            let base = Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: at.x as f32,
                M32: at.y as f32,
            };
            dc.SetTransform(&base);
            dc.Clear(None);
            draw(&mut Painter::new(&dc, &self.gfx, (w, h)));
            interop.EndDraw()?;
            Ok(())
        }
    }

    pub fn stretch(&self) -> Result<()> {
        self.brush.SetStretch(CompositionStretch::Fill)
    }

    pub fn brush(&self) -> &CompositionSurfaceBrush {
        &self.brush
    }
}

fn d2d_color(v: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: v.r,
        g: v.g,
        b: v.b,
        a: v.a,
    }
}

fn d2d_rect(v: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: v.x,
        top: v.y,
        right: v.right(),
        bottom: v.bottom(),
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub struct Painter<'a> {
    dc: &'a ID2D1DeviceContext,
    gfx: &'a Gfx,
    pub size: (f32, f32),
}

impl<'a> Painter<'a> {
    fn new(dc: &'a ID2D1DeviceContext, gfx: &'a Gfx, size: (f32, f32)) -> Self {
        unsafe {
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        Self { dc, gfx, size }
    }

    pub fn area(&self) -> Rect {
        rect(0.0, 0.0, self.size.0, self.size.1)
    }

    pub fn measure(&self, text: &str, size: f32, weight: u16) -> f32 {
        self.gfx.fonts.measure(text, size, weight, None).0
    }

    pub fn measure_wrap(&self, text: &str, size: f32, weight: u16, max_w: f32) -> (f32, f32) {
        self.gfx.fonts.measure(text, size, weight, Some(max_w))
    }

    fn brush(&self, col: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.dc.CreateSolidColorBrush(&d2d_color(col), None).ok() }
    }

    pub fn fill(&self, a: Rect, radius: f32, col: Color) {
        if col.a <= 0.0 || a.w <= 0.0 || a.h <= 0.0 {
            return;
        }
        let q = radius.min(a.w / 2.0).min(a.h / 2.0);
        if let Some(b) = self.brush(col) {
            unsafe {
                self.dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: d2d_rect(a),
                        radiusX: q,
                        radiusY: q,
                    },
                    &b,
                );
            }
        }
    }

    pub fn fill_gradient(&self, a: Rect, radius: f32, stops: &[(f32, Color)], horizontal: bool) {
        if a.w <= 0.0 || a.h <= 0.0 {
            return;
        }
        let q = radius.min(a.w / 2.0).min(a.h / 2.0);
        let end = if horizontal { (a.right(), a.y) } else { (a.x, a.bottom()) };
        let d2d_stops: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|&(pos, col)| D2D1_GRADIENT_STOP {
                position: pos,
                color: d2d_color(col),
            })
            .collect();
        unsafe {
            let Ok(rt) = self.dc.cast::<ID2D1RenderTarget>() else { return };
            let Ok(col) = rt.CreateGradientStopCollection(&d2d_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else {
                return;
            };
            let Ok(brush) = self.dc.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: v2(a.x, a.y),
                    endPoint: v2(end.0, end.1),
                },
                None,
                &col,
            ) else {
                return;
            };
            self.dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: d2d_rect(a),
                    radiusX: q,
                    radiusY: q,
                },
                &brush,
            );
        }
    }

    pub fn stroke(&self, a: Rect, radius: f32, width: f32, col: Color) {
        if col.a <= 0.0 || a.w <= 0.0 || a.h <= 0.0 {
            return;
        }
        let a = a.inset(width / 2.0, width / 2.0);
        let q = (radius - width / 2.0).max(0.0).min(a.w / 2.0).min(a.h / 2.0);
        if let Some(b) = self.brush(col) {
            unsafe {
                self.dc.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: d2d_rect(a),
                        radiusX: q,
                        radiusY: q,
                    },
                    &b,
                    width,
                    None,
                );
            }
        }
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, col: Color) {
        if col.a <= 0.0 || radius <= 0.0 {
            return;
        }
        if let Some(b) = self.brush(col) {
            unsafe {
                self.dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: v2(x, y),
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &b,
                );
            }
        }
    }

    pub fn circle_stroke(&self, x: f32, y: f32, radius: f32, width: f32, col: Color) {
        if col.a <= 0.0 || radius <= 0.0 {
            return;
        }
        if let Some(b) = self.brush(col) {
            unsafe {
                self.dc.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: v2(x, y),
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &b,
                    width,
                    None,
                );
            }
        }
    }

    pub fn text(&self, s: &str, a: Rect, style: TextStyle) {
        if s.is_empty() || a.w <= 0.0 || a.h <= 0.0 {
            return;
        }
        let Ok(fmt) = self
            .gfx
            .fonts
            .format(style.size, style.weight, style.align, style.wrap, false)
        else {
            return;
        };
        let Some(brush) = self.brush(style.color) else { return };
        let utf16: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.gfx.fonts.dwrite.CreateTextLayout(&utf16, &fmt, a.w, a.h) else {
                return;
            };
            let _ = layout.SetTypography(
                &self.gfx.fonts.tabular,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: u32::MAX,
                },
            );
            self.dc.DrawTextLayout(
                v2(a.x, a.y),
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    pub fn icon(&self, glyph: char, a: Rect, size: f32, col: Color) {
        let Ok(fmt) = self.gfx.fonts.format(size, 400, Align::Center, false, true) else {
            return;
        };
        let Some(brush) = self.brush(col) else { return };
        let mut buf = [0u16; 2];
        let slice = glyph.encode_utf16(&mut buf);
        unsafe {
            self.dc.DrawText(
                slice,
                &fmt,
                &d2d_rect(a),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn clip(&self, a: Rect) {
        unsafe {
            self.dc
                .PushAxisAlignedClip(&d2d_rect(a), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    pub fn unclip(&self) {
        unsafe {
            self.dc.PopAxisAlignedClip();
        }
    }

    /// Blit premultiplied BGRA pixels directly onto the layer (used for the soft 9-grid contact shadow).
    pub fn raw(&self, w: u32, h: u32, bgra: &[u8]) {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe {
            if let Ok(bmp) = self.dc.CreateBitmap(
                D2D_SIZE_U { width: w, height: h },
                Some(bgra.as_ptr() as _),
                w * 4,
                &props,
            ) {
                self.dc.DrawBitmap(
                    &bmp,
                    Some(&D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: w as f32,
                        bottom: h as f32,
                    }),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
        }
    }
}
