//! Pure, OS-independent logic for Ease: config, window eligibility filtering,
//! and soft-maximize / snap-zone geometry calculations.
pub mod config;
pub mod filter;
pub mod layout;
pub mod release;

pub use config::{BorderStyle, Config, UiTheme};
pub use filter::{classify, is_fullscreen_window, Decision, IgnoreReason, WindowInfo};
pub use layout::{
    apply_frame_edges, detect_snap, fallback_restore_rect, is_nearly_full, needs_move, plan_window_rect, scale_px,
    target_visible_rect, target_visible_rect_edges, Edges, SnapZone,
};
pub use release::{Note, Release, UpdateMemory, Version};
