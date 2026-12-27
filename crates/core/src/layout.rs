//! Soft-maximize and snap-zone padding calculations inside Smooth's `rcWork` area.

use crate::config::Config;
use ease_shapes::{irect, IRect};

/// Invisible DWM resize borders surrounding a window (`GetWindowRect` minus `DWMWA_EXTENDED_FRAME_BOUNDS`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Edges {
    pub fn from_rects(window_rect: IRect, extended_bounds: IRect) -> Edges {
        Edges {
            left: (extended_bounds.left - window_rect.left).max(0),
            top: (extended_bounds.top - window_rect.top).max(0),
            right: (window_rect.right - extended_bounds.right).max(0),
            bottom: (window_rect.bottom - extended_bounds.bottom).max(0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapZone {
    Maximized,
    LeftHalf,
    RightHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Convert logical pixels (96 DPI) to physical pixels at `dpi`.
pub fn scale_px(logical: i32, dpi: u32) -> i32 {
    ((logical as f32) * (dpi.max(96) as f32 / 96.0)).round() as i32
}

fn approx_eq(a: IRect, b: IRect, tolerance: i32) -> bool {
    (a.left - b.left).abs() <= tolerance
        && (a.top - b.top).abs() <= tolerance
        && (a.right - b.right).abs() <= tolerance
        && (a.bottom - b.bottom).abs() <= tolerance
}

/// Detect whether a window is maximized or snapped to a standard half/quarter of `work_area`.
pub fn detect_snap(visible: IRect, work_area: IRect, maximized: bool, tolerance: i32) -> Option<SnapZone> {
    if maximized {
        return Some(SnapZone::Maximized);
    }
    if work_area.is_empty() || visible.is_empty() {
        return None;
    }

    let mid_x = work_area.left + work_area.width() / 2;
    let mid_y = work_area.top + work_area.height() / 2;

    let candidates = [
        (
            SnapZone::LeftHalf,
            irect(work_area.left, work_area.top, mid_x, work_area.bottom),
        ),
        (
            SnapZone::RightHalf,
            irect(mid_x, work_area.top, work_area.right, work_area.bottom),
        ),
        (
            SnapZone::TopLeft,
            irect(work_area.left, work_area.top, mid_x, mid_y),
        ),
        (
            SnapZone::TopRight,
            irect(mid_x, work_area.top, work_area.right, mid_y),
        ),
        (
            SnapZone::BottomLeft,
            irect(work_area.left, mid_y, mid_x, work_area.bottom),
        ),
        (
            SnapZone::BottomRight,
            irect(mid_x, mid_y, work_area.right, work_area.bottom),
        ),
    ];

    for (zone, raw) in candidates {
        if approx_eq(visible, raw, tolerance) {
            return Some(zone);
        }
    }
    None
}

/// Compute the target visible frame rectangle inside `work_area` for `zone`,
/// applying per-side outer padding `(left, top, right, bottom)` and splitting `inner_gap` across shared edges.
pub fn target_visible_rect_edges(
    zone: SnapZone,
    work_area: IRect,
    outer: (i32, i32, i32, i32),
    inner_gap: i32,
) -> IRect {
    let (ol, ot, or, ob) = (outer.0.max(0), outer.1.max(0), outer.2.max(0), outer.3.max(0));
    let inner = inner_gap.max(0);
    let gap_a = inner / 2;
    let gap_b = inner - gap_a;

    let inner_area = work_area.inset_edges(ol, ot, or, ob);
    let mid_x = inner_area.left + inner_area.width() / 2;
    let mid_y = inner_area.top + inner_area.height() / 2;

    match zone {
        SnapZone::Maximized => inner_area,
        SnapZone::LeftHalf => irect(inner_area.left, inner_area.top, mid_x - gap_a, inner_area.bottom),
        SnapZone::RightHalf => irect(mid_x + gap_b, inner_area.top, inner_area.right, inner_area.bottom),
        SnapZone::TopLeft => irect(inner_area.left, inner_area.top, mid_x - gap_a, mid_y - gap_a),
        SnapZone::TopRight => irect(mid_x + gap_b, inner_area.top, inner_area.right, mid_y - gap_a),
        SnapZone::BottomLeft => irect(inner_area.left, mid_y + gap_b, mid_x - gap_a, inner_area.bottom),
        SnapZone::BottomRight => irect(mid_x + gap_b, mid_y + gap_b, inner_area.right, inner_area.bottom),
    }
}

/// Compute the target visible frame rectangle inside `work_area` for `zone`,
/// applying uniform `outer_pad` on outer edges and splitting `inner_gap` across shared edges.
pub fn target_visible_rect(zone: SnapZone, work_area: IRect, outer_pad: i32, inner_gap: i32) -> IRect {
    target_visible_rect_edges(zone, work_area, (outer_pad, outer_pad, outer_pad, outer_pad), inner_gap)
}

/// Expand a desired visible frame outward by the window's invisible DWM frame edges.
pub fn apply_frame_edges(visible: IRect, edges: Edges) -> IRect {
    visible.expand_edges(edges.left, edges.top, edges.right, edges.bottom)
}

/// Check whether `current_visible` differs from `target_visible` by more than `tolerance` on any edge.
pub fn needs_move(current_visible: IRect, target_visible: IRect, tolerance: i32) -> bool {
    !approx_eq(current_visible, target_visible, tolerance)
}

/// Returns `true` when `visible` already covers at least 90% of `work_area` in both dimensions
/// (so we never save a full/soft-maximized rect as the un-maximize restore target).
pub fn is_nearly_full(visible: IRect, work_area: IRect) -> bool {
    !work_area.is_empty()
        && visible.width() * 10 >= work_area.width() * 9
        && visible.height() * 10 >= work_area.height() * 9
}

/// Centered floating rectangle (72% width x 76% height of `work_area`) used when un-maximizing
/// a window that had no smaller saved floating rect.
pub fn fallback_restore_rect(work_area: IRect) -> IRect {
    let w = ((work_area.width() as f32) * 0.72).round() as i32;
    let h = ((work_area.height() as f32) * 0.76).round() as i32;
    let x = work_area.left + (work_area.width() - w) / 2;
    let y = work_area.top + (work_area.height() - h) / 2;
    IRect::from_xywh(x, y, w.max(320), h.max(240))
}

/// High-level planner returning `(zone, target_visible, target_window_rect)` when a window
/// should be padded, un-maximized, or un-arranged according to `config`.
pub fn plan_window_rect(
    visible: IRect,
    work_area: IRect,
    edges: Edges,
    maximized: bool,
    arranged: bool,
    dpi: u32,
    config: &Config,
) -> Option<(SnapZone, IRect, IRect)> {
    // Slightly wider tolerance so Windows 11 Snap Assist divider offsets are still detected.
    let tolerance = scale_px(14, dpi);
    let zone = detect_snap(visible, work_area, maximized, tolerance)?;

    match zone {
        SnapZone::Maximized if !config.soft_maximize => return None,
        SnapZone::LeftHalf
        | SnapZone::RightHalf
        | SnapZone::TopLeft
        | SnapZone::TopRight
        | SnapZone::BottomLeft
        | SnapZone::BottomRight
            if !config.pad_snapped =>
        {
            return None;
        }
        _ => {}
    }

    let (pl, pt, pr, pb) = config.resolved_outer_padding();
    let outer = (
        scale_px(pl, dpi),
        scale_px(pt, dpi),
        scale_px(pr, dpi),
        scale_px(pb, dpi),
    );
    let inner = scale_px(config.snap_gap, dpi);
    let target_vis = target_visible_rect_edges(zone, work_area, outer, inner);
    if target_vis.is_empty() {
        return None;
    }

    if !maximized && !arranged && !needs_move(visible, target_vis, 2) {
        return None;
    }

    let target_win = apply_frame_edges(target_vis, edges);
    Some((zone, target_vis, target_win))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: IRect = irect(0, 44, 1920, 1080);

    #[test]
    fn scale_px_handles_standard_dpis() {
        assert_eq!(scale_px(10, 96), 10);
        assert_eq!(scale_px(10, 120), 13);
        assert_eq!(scale_px(10, 144), 15);
        assert_eq!(scale_px(10, 192), 20);
    }

    #[test]
    fn detects_maximize_halves_and_quarters() {
        assert_eq!(detect_snap(WORK, WORK, true, 6), Some(SnapZone::Maximized));
        assert_eq!(detect_snap(irect(0, 44, 960, 1080), WORK, false, 6), Some(SnapZone::LeftHalf));
        assert_eq!(detect_snap(irect(960, 44, 1920, 1080), WORK, false, 6), Some(SnapZone::RightHalf));
        assert_eq!(detect_snap(irect(0, 44, 960, 562), WORK, false, 6), Some(SnapZone::TopLeft));
        assert_eq!(detect_snap(irect(960, 44, 1920, 562), WORK, false, 6), Some(SnapZone::TopRight));
        assert_eq!(detect_snap(irect(0, 562, 960, 1080), WORK, false, 6), Some(SnapZone::BottomLeft));
        assert_eq!(detect_snap(irect(960, 562, 1920, 1080), WORK, false, 6), Some(SnapZone::BottomRight));
        assert_eq!(detect_snap(irect(200, 120, 1200, 800), WORK, false, 6), None);
    }

    #[test]
    fn target_rects_respect_outer_pad_and_inner_gap() {
        let max_r = target_visible_rect(SnapZone::Maximized, WORK, 10, 8);
        assert_eq!(max_r, irect(10, 54, 1910, 1070));

        let left = target_visible_rect(SnapZone::LeftHalf, WORK, 10, 8);
        let right = target_visible_rect(SnapZone::RightHalf, WORK, 10, 8);
        assert_eq!(left.left, 10);
        assert_eq!(right.right, 1910);
        assert_eq!(right.left - left.right, 8);
        assert_eq!(left.width(), right.width());

        let tl = target_visible_rect(SnapZone::TopLeft, WORK, 10, 9);
        let tr = target_visible_rect(SnapZone::TopRight, WORK, 10, 9);
        let bl = target_visible_rect(SnapZone::BottomLeft, WORK, 10, 9);
        let br = target_visible_rect(SnapZone::BottomRight, WORK, 10, 9);
        assert_eq!(tr.left - tl.right, 9);
        assert_eq!(bl.top - tl.bottom, 9);
        assert_eq!(br.top - tr.bottom, 9);
    }

    #[test]
    fn plan_window_rect_compensates_dwm_edges_and_avoids_loops() {
        let cfg = Config::default();
        let edges = Edges::from_rects(irect(93, 100, 1007, 807), irect(100, 100, 1000, 800));
        assert_eq!(edges, Edges { left: 7, top: 0, right: 7, bottom: 7 });

        let (zone, vis, win) = plan_window_rect(WORK, WORK, edges, true, false, 96, &cfg).unwrap();
        assert_eq!(zone, SnapZone::Maximized);
        assert_eq!(vis, irect(10, 54, 1910, 1070));
        assert_eq!(win, irect(3, 54, 1917, 1077));

        let raw_left = irect(0, 44, 960, 1080);
        let (zone, vis_l, _) = plan_window_rect(raw_left, WORK, edges, false, true, 96, &cfg).unwrap();
        assert_eq!(zone, SnapZone::LeftHalf);
        assert_eq!(vis_l, irect(10, 54, 956, 1070));

        // While Windows still reports arranged=true at the padded rect, plan triggers once to un-arrange.
        assert!(plan_window_rect(vis_l, WORK, edges, false, true, 96, &cfg).is_some());
        // Once un-arranged (arranged=false) at the padded rect, planner returns None (no feedback loop).
        assert_eq!(plan_window_rect(vis_l, WORK, edges, false, false, 96, &cfg), None);
    }

    #[test]
    fn plan_respects_feature_toggles() {
        let mut cfg = Config::default();
        cfg.soft_maximize = false;
        assert_eq!(plan_window_rect(WORK, WORK, Edges::default(), true, false, 96, &cfg), None);

        cfg.pad_snapped = false;
        assert_eq!(
            plan_window_rect(irect(0, 44, 960, 1080), WORK, Edges::default(), false, true, 96, &cfg),
            None
        );
    }

    #[test]
    fn per_side_padding_overrides_apply() {
        let cfg = Config {
            outer_padding: 10,
            padding_top: Some(22),
            padding_left: Some(6),
            ..Default::default()
        };
        let (_, vis, _) = plan_window_rect(WORK, WORK, Edges::default(), true, false, 96, &cfg).unwrap();
        assert_eq!(vis, irect(6, 66, 1910, 1070));
    }

    #[test]
    fn fallback_restore_rect_is_centered_inside_work_area() {
        let r = fallback_restore_rect(WORK);
        assert!(r.left > WORK.left && r.right < WORK.right);
        assert!(r.top > WORK.top && r.bottom < WORK.bottom);
        assert!(!is_nearly_full(r, WORK));
        assert!(is_nearly_full(irect(10, 54, 1910, 1070), WORK));
    }

    #[test]
    fn detects_snap_assist_offset_and_does_not_loop() {
        let cfg = Config::default();
        // 8px Snap Assist divider offset on the center seam
        let snap_assist_left = irect(0, 44, 952, 1080);
        let (zone, vis, _) = plan_window_rect(snap_assist_left, WORK, Edges::default(), false, true, 96, &cfg).unwrap();
        assert_eq!(zone, SnapZone::LeftHalf);
        assert_eq!(vis, irect(10, 54, 956, 1070));
        // Already padded & un-arranged -> returns None (no feedback loop even with wider tolerance).
        assert_eq!(plan_window_rect(vis, WORK, Edges::default(), false, false, 96, &cfg), None);
    }
}
