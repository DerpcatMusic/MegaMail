//! Spectrum 2 motion durations and reduced-motion helper.

#![allow(dead_code)]

use std::time::Duration;

use gpui_kit::App;

/// Micro-interactions: hover tint, focus ring, small icon state swaps.
pub const FAST_MS: u64 = 120;
/// Standard transitions: tab selection, popover reveal, rail collapse.
pub const NORMAL_MS: u64 = 180;
/// Larger surface transitions: modal entrance, toast slide, crossfades.
pub const DELIBERATE_MS: u64 = 280;

/// Returns `true` when the app or desktop environment requests reduced motion.
#[inline]
pub fn reduced_motion(cx: &App) -> bool {
    cx.reduce_motion()
}

/// Returns `Duration::ZERO` when reduced motion is active, else `base_ms`.
#[inline]
pub fn duration(base_ms: u64, cx: &App) -> Duration {
    if reduced_motion(cx) {
        Duration::ZERO
    } else {
        Duration::from_millis(base_ms)
    }
}
