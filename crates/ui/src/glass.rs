//! Smooth-grade liquid glass surface: live HostBackdrop blur + saturation boost, wallpaper-tinted
//! vertical gradient, top-lit luminous 1px rim, soft 9-grid contact shadow, and spring-animated
//! gliding selection / hover frames.

use crate::effect::SaturationEffect;
use crate::gfx::Gfx;
use ease_shapes::{Color, Palette, Rect};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use windows::core::*;
use windows::Foundation::{IReference, PropertyValue, TimeSpan};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::UI::Composition::*;
use windows_numerics::{Vector2, Vector3};

pub fn ui_color(c: Color) -> windows::UI::Color {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    windows::UI::Color {
        A: q(c.a),
        R: q(c.r),
        G: q(c.g),
        B: q(c.b),
    }
}

fn single(v: f32) -> Result<IReference<f32>> {
    PropertyValue::CreateSingle(v)?.cast()
}

fn span(d: Duration) -> TimeSpan {
    TimeSpan {
        Duration: (d.as_nanos() / 100) as i64,
    }
}

fn ease_out(c: &Compositor) -> Result<CubicBezierEasingFunction> {
    c.CreateCubicBezierEasingFunction(Vector2 { X: 0.16, Y: 1.0 }, Vector2 { X: 0.3, Y: 1.0 })
}

pub fn fade(v: &impl Interface, from: Option<f32>, to: f32, time: Duration) -> Result<()> {
    let v: Visual = v.cast()?;
    if time.is_zero() {
        v.SetOpacity(to)?;
        return Ok(());
    }
    let c = v.Compositor()?;
    let a = c.CreateScalarKeyFrameAnimation()?;
    if let Some(f) = from {
        a.InsertKeyFrame(0.0, f)?;
    }
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(&c)?)?;
    a.SetDuration(span(time))?;
    v.StartAnimation(h!("Opacity"), &a)
}

pub fn zoom(v: &impl Interface, from: Option<f32>, to: f32, time: Duration) -> Result<()> {
    let v: Visual = v.cast()?;
    let c = v.Compositor()?;
    let a = c.CreateScalarKeyFrameAnimation()?;
    if let Some(f) = from {
        a.InsertKeyFrame(0.0, f)?;
    }
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(&c)?)?;
    a.SetDuration(span(time.max(Duration::from_millis(1))))?;
    for prop in [h!("Scale.X"), h!("Scale.Y")] {
        v.StartAnimation(prop, &a)?;
    }
    Ok(())
}

fn spring_to(o: &impl Interface, prop: &HSTRING, to: f32, damping: f32, period_ms: u64) -> Result<()> {
    let o: CompositionObject = o.cast()?;
    let c = o.Compositor()?;
    let a = c.CreateSpringScalarAnimation()?;
    a.SetDampingRatio(damping)?;
    a.SetPeriod(span(Duration::from_millis(period_ms)))?;
    a.SetFinalValue(&single(to)?)?;
    o.StartAnimation(prop, &a)
}

fn shadow_pixels(n: u32, reach: f32, corner: f32, strength: f32) -> Vec<u8> {
    let half = n as f32 / 2.0;
    let edge = half - reach;
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (px, py) = ((x as f32 + 0.5 - half).abs(), (y as f32 + 0.5 - half).abs());
            let (qx, qy) = (px - edge + corner, py - edge + corner);
            let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner;
            let soft = (1.0 - (d / reach + 0.12).clamp(0.0, 1.0)).powi(3) * 0.62;
            let tight = (1.0 - (d / (reach * 0.22)).clamp(0.0, 1.0)).powi(2) * 0.30;
            let a = ((soft + tight) * strength).clamp(0.0, 1.0);
            out.extend_from_slice(&[0, 0, 0, (a * 255.0).round() as u8]);
        }
    }
    out
}

pub struct GlassPanel {
    gfx: Rc<Gfx>,
    pub root: ContainerVisual,
    backdrop: SpriteVisual,
    tint: SpriteVisual,
    shadow: SpriteVisual,
    rim_shape: CompositionSpriteShape,
    pub content: ContainerVisual,
    panel_px: Rect,
    scale: f32,
}

impl GlassPanel {
    /// Build a liquid-glass card at `panel_px` (physical pixels inside the window) with `radius_px`.
    pub fn new(gfx: &Rc<Gfx>, win_px: (f32, f32), panel_px: Rect, radius_px: f32, scale: f32) -> Result<Self> {
        let c = &gfx.compositor;
        let root = c.CreateContainerVisual()?;
        root.SetSize(Vector2 { X: win_px.0, Y: win_px.1 })?;
        root.SetCenterPoint(Vector3 {
            X: panel_px.cx(),
            Y: panel_px.cy(),
            Z: 0.0,
        })?;

        let shadow = c.CreateSpriteVisual()?;

        let geo = c.CreateRoundedRectangleGeometry()?;
        geo.SetOffset(Vector2 {
            X: panel_px.x,
            Y: panel_px.y,
        })?;
        geo.SetSize(Vector2 {
            X: panel_px.w,
            Y: panel_px.h,
        })?;
        geo.SetCornerRadius(Vector2 {
            X: radius_px,
            Y: radius_px,
        })?;

        let body = c.CreateContainerVisual()?;
        body.SetSize(Vector2 { X: win_px.0, Y: win_px.1 })?;
        body.SetClip(&c.CreateGeometricClipWithGeometry(&geo)?)?;

        let backdrop = c.CreateSpriteVisual()?;
        let tint = c.CreateSpriteVisual()?;
        for v in [&backdrop, &tint] {
            v.SetOffset(Vector3 {
                X: panel_px.x,
                Y: panel_px.y,
                Z: 0.0,
            })?;
            v.SetSize(Vector2 {
                X: panel_px.w,
                Y: panel_px.h,
            })?;
            body.Children()?.InsertAtTop(v)?;
        }

        let content = c.CreateContainerVisual()?;
        content.SetOffset(Vector3 {
            X: panel_px.x,
            Y: panel_px.y,
            Z: 0.0,
        })?;
        content.SetSize(Vector2 {
            X: panel_px.w,
            Y: panel_px.h,
        })?;
        body.Children()?.InsertAtTop(&content)?;

        // Top-lit luminous 1px glass rim.
        let rim = c.CreateShapeVisual()?;
        rim.SetSize(Vector2 { X: win_px.0, Y: win_px.1 })?;
        let line = c.CreateRoundedRectangleGeometry()?;
        line.SetOffset(Vector2 {
            X: panel_px.x + 0.5,
            Y: panel_px.y + 0.5,
        })?;
        line.SetSize(Vector2 {
            X: (panel_px.w - 1.0).max(0.0),
            Y: (panel_px.h - 1.0).max(0.0),
        })?;
        line.SetCornerRadius(Vector2 {
            X: (radius_px - 0.5).max(0.0),
            Y: (radius_px - 0.5).max(0.0),
        })?;
        let rim_shape = c.CreateSpriteShapeWithGeometry(&line)?;
        rim_shape.SetStrokeThickness(1.0)?;
        rim.Shapes()?.Append(&rim_shape)?;

        let kids = root.Children()?;
        kids.InsertAtTop(&shadow)?;
        kids.InsertAtTop(&body)?;
        kids.InsertAtTop(&rim)?;

        Ok(Self {
            gfx: gfx.clone(),
            root,
            backdrop,
            tint,
            shadow,
            rim_shape,
            content,
            panel_px,
            scale,
        })
    }

    pub fn apply_palette(&self, p: &Palette) -> Result<()> {
        let c = &self.gfx.compositor;

        // Live HostBackdrop blur + subtle saturation lift (just like Smooth!).
        if let Ok(behind) = c.CreateHostBackdropBrush() {
            let src = CompositionEffectSourceParameter::Create(h!("behind"))?;
            let fx = SaturationEffect::new(src.cast::<IGraphicsEffectSource>()?, if p.dark { 1.55 } else { 1.35 });
            if let Ok(factory) = c.CreateEffectFactory(&fx) {
                if let Ok(brush) = factory.CreateBrush() {
                    let _ = brush.SetSourceParameter(h!("behind"), &behind);
                    self.backdrop.SetBrush(&brush)?;
                } else {
                    self.backdrop.SetBrush(&behind)?;
                }
            } else {
                self.backdrop.SetBrush(&behind)?;
            }
        } else {
            self.backdrop
                .SetBrush(&c.CreateColorBrushWithColor(ui_color(p.solid))?)?;
        }

        // Subtle wallpaper-accented vertical glass tint.
        let tint = c.CreateLinearGradientBrush()?;
        tint.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        tint.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        tint.ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(0.0, ui_color(p.tint.0))?)?;
        tint.ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(1.0, ui_color(p.tint.1))?)?;
        self.tint.SetBrush(&tint)?;

        // Top-lit glass rim (brighter along top edge, fading gently toward bottom).
        let rim = c.CreateLinearGradientBrush()?;
        rim.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        rim.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        rim.ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(0.0, ui_color(p.rim))?)?;
        rim.ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(1.0, ui_color(p.rim.alpha(p.rim.a * 0.30)))?)?;
        self.rim_shape.SetStrokeBrush(&rim)?;

        // Soft 9-grid contact + ambient drop shadow.
        let reach = (32.0 * self.scale).round();
        let corner = (22.0 * self.scale).round();
        let inset = reach + corner;
        let n = (inset * 2.0) as u32 + 2;
        let strength = if p.dark { 0.72 } else { 0.32 };
        let px = shadow_pixels(n, reach, corner, strength);
        let layer = self.gfx.layer()?;
        layer.paint(n as f32, n as f32, 1.0, |pt| pt.raw(n, n, &px))?;
        layer.stretch()?;
        let nine = c.CreateNineGridBrush()?;
        nine.SetInsets(inset)?;
        nine.SetSource(layer.brush())?;
        self.shadow.SetBrush(&nine)?;
        self.shadow.SetOffset(Vector3 {
            X: self.panel_px.x - reach,
            Y: self.panel_px.y - reach + (reach * 0.18).round(),
            Z: 0.0,
        })?;
        self.shadow.SetSize(Vector2 {
            X: self.panel_px.w + reach * 2.0,
            Y: self.panel_px.h + reach * 2.0,
        })?;
        Ok(())
    }

    pub fn pop_in(&self) -> Result<()> {
        fade(&self.root, Some(0.0), 1.0, Duration::from_millis(180))?;
        zoom(&self.root, Some(0.94), 1.0, Duration::from_millis(180))
    }

    pub fn pop_out(&self) -> Result<()> {
        fade(&self.root, None, 0.0, Duration::from_millis(110))?;
        zoom(&self.root, None, 0.96, Duration::from_millis(110))
    }
}

/// Spring-gliding rounded highlight (used for Smooth's gliding active nav pill and hover glow).
pub struct GlidingFrame {
    pub visual: ShapeVisual,
    geo: CompositionRoundedRectangleGeometry,
    shape: CompositionSpriteShape,
    at: Cell<Option<Rect>>,
}

impl GlidingFrame {
    pub fn new(gfx: &Gfx, area_px: (f32, f32), col: Color) -> Result<Self> {
        let c = &gfx.compositor;
        let visual = c.CreateShapeVisual()?;
        visual.SetSize(Vector2 {
            X: area_px.0,
            Y: area_px.1,
        })?;
        visual.SetOpacity(0.0)?;
        let geo = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geo)?;
        visual.Shapes()?.Append(&shape)?;
        let f = Self {
            visual,
            geo,
            shape,
            at: Cell::new(None),
        };
        f.set_color(gfx, col)?;
        Ok(f)
    }

    pub fn set_color(&self, gfx: &Gfx, col: Color) -> Result<()> {
        let b = gfx.compositor.CreateColorBrushWithColor(ui_color(col))?;
        self.shape.SetFillBrush(&b)
    }

    pub fn go(&self, r_px: Rect, radius_px: f32) -> Result<()> {
        let was = self.at.replace(Some(r_px));
        if was == Some(r_px) {
            return Ok(());
        }
        let q = radius_px.min(r_px.w / 2.0).min(r_px.h / 2.0);
        self.geo.SetCornerRadius(Vector2 { X: q, Y: q })?;
        if was.is_some() {
            spring_to(&self.geo, h!("Offset.X"), r_px.x, 0.86, 46)?;
            spring_to(&self.geo, h!("Offset.Y"), r_px.y, 0.86, 46)?;
            spring_to(&self.geo, h!("Size.X"), r_px.w, 0.86, 46)?;
            spring_to(&self.geo, h!("Size.Y"), r_px.h, 0.86, 46)?;
        } else {
            self.geo.SetOffset(Vector2 { X: r_px.x, Y: r_px.y })?;
            self.geo.SetSize(Vector2 { X: r_px.w, Y: r_px.h })?;
            fade(&self.visual, None, 1.0, Duration::from_millis(90))?;
        }
        Ok(())
    }

    pub fn hide(&self) -> Result<()> {
        if self.at.take().is_some() {
            fade(&self.visual, None, 0.0, Duration::from_millis(90))?;
        }
        Ok(())
    }
}
