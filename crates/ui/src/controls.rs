//! Smooth-style immediate-mode Direct2D UI controls and hit-test spots.

use crate::gfx::{Align, Painter, TextStyle};
use ease_shapes::{rect, rgb, Color, Palette, Rect};

/// Segoe Fluent Icons glyphs.
pub mod g {
    pub const LAYOUT: char = '\u{E8A9}';
    pub const BRUSH: char = '\u{E771}';
    pub const SHIELD: char = '\u{EA18}';
    pub const SETTINGS: char = '\u{E713}';
    pub const CLOSE: char = '\u{E711}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const POWER: char = '\u{E7E8}';
    pub const PAUSE: char = '\u{E769}';
    pub const PLAY: char = '\u{E768}';
    pub const REFRESH: char = '\u{E72C}';
    pub const DOWNLOAD: char = '\u{E896}';
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Normal,
    Danger,
    Quiet,
}

#[derive(Clone, Debug)]
pub struct Spot<A> {
    pub r: Rect,
    pub glow: Option<f32>,
    pub action: A,
}

pub struct Ui<'a, 'p, A> {
    pub p: &'a mut Painter<'p>,
    pub c: Palette,
    pub spots: Vec<Spot<A>>,
    pub clip_bounds: Option<Rect>,
}

impl<'a, 'p, A> Ui<'a, 'p, A> {
    pub fn new(p: &'a mut Painter<'p>, c: Palette) -> Self {
        Self {
            p,
            c,
            spots: Vec::new(),
            clip_bounds: None,
        }
    }

    pub fn text(&self, s: &str, r: Rect, size: f32, weight: u16, color: Color) {
        self.p.text(
            s,
            r,
            TextStyle {
                size,
                weight,
                align: Align::Left,
                color,
                wrap: false,
            },
        );
    }

    pub fn center(&self, s: &str, r: Rect, size: f32, weight: u16, color: Color) {
        self.p.text(
            s,
            r,
            TextStyle {
                size,
                weight,
                align: Align::Center,
                color,
                wrap: false,
            },
        );
    }

    pub fn right(&self, s: &str, r: Rect, size: f32, weight: u16, color: Color) {
        self.p.text(
            s,
            r,
            TextStyle {
                size,
                weight,
                align: Align::Right,
                color,
                wrap: false,
            },
        );
    }

    pub fn para(&self, s: &str, r: Rect, size: f32, color: Color) -> f32 {
        let h = self.p.measure_wrap(s, size, 400, r.w).1;
        self.p.text(
            s,
            rect(r.x, r.y, r.w, h.min(r.h) + 2.0),
            TextStyle {
                size,
                weight: 400,
                align: Align::Left,
                color,
                wrap: true,
            },
        );
        h
    }

    pub fn push_spot(&mut self, r: Rect, glow: Option<f32>, action: A) {
        let r = if let Some(b) = self.clip_bounds {
            let x1 = r.x.max(b.x);
            let y1 = r.y.max(b.y);
            let x2 = r.right().min(b.right());
            let y2 = r.bottom().min(b.bottom());
            if x2 <= x1 || y2 <= y1 {
                return;
            }
            rect(x1, y1, x2 - x1, y2 - y1)
        } else {
            r
        };
        self.spots.push(Spot { r, glow, action });
    }

    /// Minimal Ease iridescent app emblem (matching `res/ease.ico` palette).
    pub fn brand_mark(&self, r: Rect) {
        self.p.fill_gradient(
            r,
            6.5,
            &[
                (0.0, rgb(0x282934)),
                (1.0, rgb(0x16171e)),
            ],
            false,
        );
        self.p.stroke(r, 6.5, 1.0, Color::WHITE.alpha(0.18));
        // Three glowing ribbon bars forming a sleek stylized "E".
        let bar_x = r.x + r.w * 0.24;
        let bar_w = r.w * 0.52;
        let bar_h = (r.h * 0.14).max(2.6);
        let gap = r.h * 0.22;
        let top_y = r.cy() - gap - bar_h * 0.5;
        let mid_y = r.cy() - bar_h * 0.5;
        let bot_y = r.cy() + gap - bar_h * 0.5;
        self.p.fill_gradient(
            rect(bar_x, top_y, bar_w, bar_h),
            bar_h / 2.0,
            &[(0.0, rgb(0xff6b8b)), (1.0, rgb(0xffa45b))],
            true,
        );
        self.p.fill_gradient(
            rect(bar_x, mid_y, bar_w * 0.84, bar_h),
            bar_h / 2.0,
            &[(0.0, rgb(0x4be8b0)), (1.0, rgb(0x52c4ff))],
            true,
        );
        self.p.fill_gradient(
            rect(bar_x, bot_y, bar_w, bar_h),
            bar_h / 2.0,
            &[(0.0, rgb(0x4da8ff)), (1.0, rgb(0x8878ff))],
            true,
        );
    }

    pub fn icon_button(&mut self, r: Rect, glyph: char, action: A) {
        self.p.icon(glyph, r, 14.5, self.c.dim);
        self.push_spot(r, Some(r.h / 2.0), action);
    }

    pub fn button(&mut self, r: Rect, glyph: Option<char>, label: &str, kind: ButtonKind, action: A) {
        let (bg, fg) = match kind {
            ButtonKind::Primary => (self.c.accent, self.c.on_accent),
            ButtonKind::Normal => (self.c.track, self.c.text),
            ButtonKind::Danger => (self.c.bad.alpha(0.18), self.c.bad),
            ButtonKind::Quiet => (Color::BLACK.alpha(0.0), self.c.dim),
        };
        let q = (r.h / 2.0).min(12.0);
        self.p.fill(r, q, bg);
        match glyph {
            Some(gl) if label.is_empty() => self.p.icon(gl, r, 14.0, fg),
            Some(gl) => {
                let w = self.p.measure(label, 12.5, 600) + 22.0;
                let mut row = r.center(w.min(r.w - 12.0), r.h);
                self.p.icon(gl, row.cut_left(16.0), 13.5, fg);
                row.cut_left(6.0);
                self.text(label, row, 12.5, 600, fg);
            }
            None => self.center(label, r.inset(8.0, 0.0), 12.5, 600, fg),
        }
        self.push_spot(r, Some(q), action);
    }

    /// Pill toggle switch; the entire card `r` is clickable.
    pub fn toggle(&mut self, r: Rect, pad: f32, radius: f32, on: bool, action: A) {
        let t = rect(r.right() - pad - 42.0, r.cy() - 12.0, 42.0, 24.0);
        self.p
            .fill(t, 12.0, if on { self.c.accent } else { self.c.track });
        let knob_x = if on { t.right() - 12.0 } else { t.x + 12.0 };
        self.p.circle(
            knob_x,
            t.cy(),
            8.5,
            if on { self.c.on_accent } else { self.c.dim },
        );
        self.push_spot(r, Some(radius), action);
    }

    /// Smooth-style thick pill slider with full-radius accent bar.
    pub fn slider(&mut self, r: Rect, fraction: f32, action: A) {
        let v = fraction.clamp(0.0, 1.0);
        let q = r.h / 2.0;
        self.p.fill(r, q, self.c.track);
        let fill_w = (r.h + (r.w - r.h) * v).max(r.h);
        self.p.fill(rect(r.x, r.y, fill_w, r.h), q, self.c.accent);
        // Subtle crisp handle dot inside the pill tip.
        self.p
            .circle(r.x + fill_w - q, r.cy(), (q * 0.34).max(3.0), self.c.on_accent.alpha(0.9));
        self.push_spot(r, None, action);
    }

    /// Smooth-style segmented picker (`well` container + `raised` active pill).
    pub fn segments(&mut self, r: Rect, items: &[(&str, bool, A)])
    where
        A: Clone,
    {
        self.p.fill(r, 11.5, self.c.well);
        let cells = r.inset(3.0, 3.0).columns(items.len(), 3.0);
        for ((label, on, act), cell) in items.iter().zip(cells) {
            if *on {
                self.p.fill(cell, 9.0, self.c.raised);
            }
            self.center(
                label,
                cell.inset(4.0, 0.0),
                12.5,
                if *on { 600 } else { 400 },
                if *on { self.c.text } else { self.c.dim },
            );
            self.push_spot(cell, Some(9.0), act.clone());
        }
    }

    /// Circular colour swatch with crisp active selection ring.
    pub fn swatch(&mut self, cx: f32, cy: f32, radius: f32, color: Color, selected: bool, action: A) {
        if selected {
            self.p.circle_stroke(cx, cy, radius + 3.0, 2.0, self.c.text);
        }
        self.p.circle(cx, cy, radius, color);
        self.p
            .circle_stroke(cx, cy, radius, 1.0, Color::WHITE.alpha(0.22));
        let hit = rect(cx - radius - 4.0, cy - radius - 4.0, (radius + 4.0) * 2.0, (radius + 4.0) * 2.0);
        self.push_spot(hit, Some(radius + 4.0), action);
    }
}
