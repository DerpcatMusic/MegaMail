//! Spectrum 2 motion durations, reduced-motion helpers, and GPUI Kit 1.1 transitions.

#![allow(dead_code)]

use std::time::Duration;

use gpui_kit::base::animation::{EffectTransition, ease_out_cubic};
use gpui_kit::{AnyElement, App, ElementId, IntoElement, Styled, px};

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

/// Returns `true` when either the user setting or the OS/app prefers reduced motion.
#[inline]
pub fn prefers_reduced(user_pref: bool, cx: &App) -> bool {
    user_pref || cx.reduce_motion()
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

/// Smooth upward fade-and-slide entrance (180ms, `ease_out_cubic`, +8px -> 0px).
pub fn reveal_up<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    reduced: bool,
) -> AnyElement {
    if reduced {
        return el.into_any_element();
    }
    EffectTransition::new(Duration::from_millis(NORMAL_MS))
        .ease(ease_out_cubic)
        .fade(0.0, 1.0)
        .slide_y(px(8.0), px(0.0))
        .apply(el, id)
        .into_any_element()
}

/// Subtle opacity fade-in (120ms, `ease_out_cubic`).
pub fn reveal_fade<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    reduced: bool,
) -> AnyElement {
    if reduced {
        return el.into_any_element();
    }
    EffectTransition::new(Duration::from_millis(FAST_MS))
        .ease(ease_out_cubic)
        .fade(0.0, 1.0)
        .apply(el, id)
        .into_any_element()
}

/// Crisp modal entrance (150ms, `ease_out_cubic`, +12px -> 0px).
pub fn reveal_modal<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    reduced: bool,
) -> AnyElement {
    if reduced {
        return el.into_any_element();
    }
    EffectTransition::new(Duration::from_millis(150))
        .ease(ease_out_cubic)
        .fade(0.0, 1.0)
        .slide_y(px(12.0), px(0.0))
        .apply(el, id)
        .into_any_element()
}

/// Elevated toast entrance (160ms, `ease_out_cubic`, +14px -> 0px).
pub fn reveal_toast<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    reduced: bool,
) -> AnyElement {
    if reduced {
        return el.into_any_element();
    }
    EffectTransition::new(Duration::from_millis(160))
        .ease(ease_out_cubic)
        .fade(0.0, 1.0)
        .slide_y(px(14.0), px(0.0))
        .apply(el, id)
        .into_any_element()
}
