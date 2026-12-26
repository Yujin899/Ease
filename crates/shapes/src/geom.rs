//! Floating-point and integer rectangle primitives.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }

    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        rect(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }

    pub fn offset(&self, dx: f32, dy: f32) -> Rect {
        rect(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn scale(&self, k: f32) -> Rect {
        rect(self.x * k, self.y * k, self.w * k, self.h * k)
    }
}

/// Integer pixel rectangle matching Win32 `RECT` coordinates (`right`/`bottom` exclusive).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub const fn irect(left: i32, top: i32, right: i32, bottom: i32) -> IRect {
    IRect {
        left,
        top,
        right,
        bottom,
    }
}

impl IRect {
    pub const fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> IRect {
        IRect {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub fn inset(&self, dx: i32, dy: i32) -> IRect {
        self.inset_edges(dx, dy, dx, dy)
    }

    pub fn inset_edges(&self, l: i32, t: i32, r: i32, b: i32) -> IRect {
        let left = self.left + l;
        let top = self.top + t;
        let right = (self.right - r).max(left);
        let bottom = (self.bottom - b).max(top);
        irect(left, top, right, bottom)
    }

    pub fn expand_edges(&self, l: i32, t: i32, r: i32, b: i32) -> IRect {
        irect(self.left - l, self.top - t, self.right + r, self.bottom + b)
    }

    pub fn to_rect(&self) -> Rect {
        rect(
            self.left as f32,
            self.top as f32,
            self.width() as f32,
            self.height() as f32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irect_inset_and_expand() {
        let r = irect(0, 40, 1920, 1080);
        assert_eq!(r.width(), 1920);
        assert_eq!(r.height(), 1040);

        let padded = r.inset(10, 10);
        assert_eq!(padded, irect(10, 50, 1910, 1070));

        let expanded = padded.expand_edges(7, 0, 7, 7);
        assert_eq!(expanded, irect(3, 50, 1917, 1077));
        assert_eq!(padded.to_rect(), rect(10.0, 50.0, 1900.0, 1020.0));
    }

    #[test]
    fn irect_inset_clamps_non_negative() {
        let r = irect(10, 10, 20, 20);
        assert!(r.inset(20, 20).is_empty());
    }
}
