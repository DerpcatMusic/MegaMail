//! Adobe Spectrum 2 color ladder, spacing, radii, typography, and surface tokens.

#![allow(dead_code)]

use gpui_kit::component::{Theme, ThemeMode as GpuiThemeMode};
use gpui_kit::{
    App, BoxShadow, FontWeight, Hsla, Pixels, Window, WindowAppearance, hsla, point, px, rgb, rgba,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceLayer {
    /// Window pasteboard / deepest backing layer.
    Base,
    /// Side navigation rail and chrome (`gray_50` in light and dark).
    Layer1,
    /// Primary inbox list and reader canvas (`gray_25` light, `gray_75` dark).
    Layer2,
    /// Floating popovers, command palette, modals, and toasts (`Layer2` + S2 shadow).
    Elevated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Low,
    Medium,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonTone {
    Quiet,
    Secondary,
    Primary,
    Accent,
    Negative,
}

// Geometric relational spacing scale (px).
pub const SP_2: f32 = 2.0;
pub const SP_4: f32 = 4.0;
pub const SP_6: f32 = 6.0;
pub const SP_8: f32 = 8.0;
pub const SP_12: f32 = 12.0;
pub const SP_16: f32 = 16.0;
pub const SP_24: f32 = 24.0;
pub const SP_32: f32 = 32.0;

// Spectrum 2 object corner radii (px).
pub const RADIUS_SM: f32 = 4.0;
pub const RADIUS_MD: f32 = 8.0;
pub const RADIUS_CONTAINER: f32 = 12.0;
pub const RADIUS_CARD: f32 = 16.0;
pub const RADIUS_PILL: f32 = 9999.0;

// 4-weight typography scale only (Regular 400, Medium 500, Bold 700, ExtraBold 800).
pub const WEIGHT_REGULAR: FontWeight = FontWeight::NORMAL;
pub const WEIGHT_MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const WEIGHT_BOLD: FontWeight = FontWeight::BOLD;
pub const WEIGHT_EXTRABOLD: FontWeight = FontWeight::EXTRA_BOLD;

// Semantic type sizes (px).
pub const TYPE_HEADING: f32 = 20.0;
pub const TYPE_TITLE_M: f32 = 15.0;
pub const TYPE_TITLE_S: f32 = 13.0;
pub const TYPE_BODY: f32 = 13.5;
pub const TYPE_BODY_S: f32 = 12.0;
pub const TYPE_DETAIL: f32 = 11.0;

/// Compute a concentric inner corner radius from an outer radius and gap.
#[inline]
pub fn nested_radius(outer: f32, gap: f32) -> Pixels {
    px((outer - gap).max(0.0))
}

#[inline]
fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

#[inline]
fn hex_alpha(value: u32, alpha: u8) -> Hsla {
    rgba((value << 8) | u32::from(alpha)).into()
}

/// Complete resolved Adobe Spectrum 2 token set for a single theme mode.
#[derive(Clone, Copy, Debug)]
pub struct S2Tokens {
    pub mode: ThemeMode,
    pub gray_25: Hsla,
    pub gray_50: Hsla,
    pub gray_75: Hsla,
    pub gray_100: Hsla,
    pub gray_200: Hsla,
    pub gray_300: Hsla,
    pub gray_400: Hsla,
    pub gray_500: Hsla,
    pub gray_600: Hsla,
    pub gray_700: Hsla,
    pub gray_800: Hsla,
    pub gray_900: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
    pub negative: Hsla,
    pub negative_soft: Hsla,
    pub notice: Hsla,
    pub notice_soft: Hsla,
    pub positive: Hsla,
    pub positive_soft: Hsla,
    pub informative: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub selected_bg: Hsla,
    pub selected_fg: Hsla,
    pub hover_bg: Hsla,
    pub active_bg: Hsla,
}

impl S2Tokens {
    pub fn for_mode(mode: ThemeMode) -> Self {
        let (grays, accent_set, status, overlays) = match mode {
            ThemeMode::Light => (
                [
                    0xFFFFFF, 0xF8F8F8, 0xF3F3F3, 0xE9E9E9, 0xE1E1E1, 0xDADADA, 0xC6C6C6, 0x8F8F8F,
                    0x636363, 0x505050, 0x292929, 0x131313,
                ],
                (0x1473E6, 0x0D66D0, 0x1F, 0xFFFFFF),
                (
                    0xC9252D, 0x1C, 0xB45309, 0xD97706, 0x1F, 0x0E704F, 0x12805C, 0x1C, 0x0265DC,
                ),
                (0x000000, 0x0C, 0x16),
            ),
            // Tuned dark Spectrum blue achieves >= 4.5:1 on both Layer2 (#242424) and dark on_accent.
            ThemeMode::Dark => (
                [
                    0x111111, 0x1D1D1D, 0x242424, 0x2C2C2C, 0x393939, 0x494949, 0x5C5C5C, 0x787878,
                    0x9A9A9A, 0xC2C2C2, 0xEBEBEB, 0xFFFFFF,
                ],
                (0x4F92FF, 0x6AA3FF, 0x26, 0x0D1117),
                (
                    0xF87171, 0x26, 0xFBBF24, 0xFBBF24, 0x24, 0x34D399, 0x34D399, 0x24, 0x60A5FA,
                ),
                (0xFFFFFF, 0x10, 0x1A),
            ),
        };
        let g = grays.map(hex);
        let (acc, acc_h, acc_a, on_acc) = accent_set;
        let (neg, neg_a, not, not_s, not_a, pos, pos_s, pos_a, info) = status;
        let (ov, hov_a, act_a) = overlays;
        Self {
            mode,
            gray_25: g[0],
            gray_50: g[1],
            gray_75: g[2],
            gray_100: g[3],
            gray_200: g[4],
            gray_300: g[5],
            gray_400: g[6],
            gray_500: g[7],
            gray_600: g[8],
            gray_700: g[9],
            gray_800: g[10],
            gray_900: g[11],
            accent: hex(acc),
            accent_hover: hex(acc_h),
            accent_soft: hex_alpha(acc, acc_a),
            on_accent: hex(on_acc),
            negative: hex(neg),
            negative_soft: hex_alpha(neg, neg_a),
            notice: hex(not),
            notice_soft: hex_alpha(not_s, not_a),
            positive: hex(pos),
            positive_soft: hex_alpha(pos_s, pos_a),
            informative: hex(info),
            border: g[4],
            border_strong: g[6],
            text_primary: g[10],
            text_secondary: g[9],
            text_muted: g[8],
            selected_bg: g[3],
            selected_fg: g[11],
            hover_bg: hex_alpha(ov, hov_a),
            active_bg: hex_alpha(ov, act_a),
        }
    }

    pub fn from_window(window: &Window, override_dark: Option<bool>) -> Self {
        let is_dark = override_dark.unwrap_or_else(|| {
            matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        });
        Self::for_mode(if is_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        })
    }

    #[inline]
    pub fn surface(&self, layer: SurfaceLayer) -> Hsla {
        match (self.mode, layer) {
            (ThemeMode::Light, SurfaceLayer::Base) => self.gray_75,
            (ThemeMode::Light, SurfaceLayer::Layer1) => self.gray_50,
            (ThemeMode::Light, SurfaceLayer::Layer2 | SurfaceLayer::Elevated) => self.gray_25,
            (ThemeMode::Dark, SurfaceLayer::Base) => self.gray_25,
            (ThemeMode::Dark, SurfaceLayer::Layer1) => self.gray_50,
            (ThemeMode::Dark, SurfaceLayer::Layer2 | SurfaceLayer::Elevated) => self.gray_75,
        }
    }

    /// Two-tier Spectrum 2 elevation shadow, used strictly for `SurfaceLayer::Elevated`.
    pub fn shadow_elevated(&self) -> Vec<BoxShadow> {
        let (key_alpha, ambient_alpha) = match self.mode {
            ThemeMode::Light => (0.14, 0.08),
            ThemeMode::Dark => (0.48, 0.28),
        };
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, key_alpha),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(20.0),
                spread_radius: px(-4.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, ambient_alpha),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }

    /// Synchronize `gpui_kit::component::Theme` with this Spectrum 2 palette without looping.
    pub fn sync_gpui_theme(&self, _window: &mut Window, cx: &mut App) {
        let target_mode = match self.mode {
            ThemeMode::Light => GpuiThemeMode::Light,
            ThemeMode::Dark => GpuiThemeMode::Dark,
        };
        let canvas = self.surface(SurfaceLayer::Layer2);
        if cx.has_global::<Theme>() {
            let current = Theme::global(cx);
            if current.mode == target_mode
                && current.colors.background == canvas
                && current.colors.button_primary == self.accent
            {
                return;
            }
        }
        Theme::change(target_mode, None, cx);
        let t = *self;
        Theme::update(cx, |theme| {
            theme.radius = px(RADIUS_MD);
            theme.radius_lg = px(RADIUS_CONTAINER);
            let c = &mut theme.colors;
            c.background = canvas;
            c.foreground = t.text_primary;
            c.border = t.border;
            c.input = t.border_strong;
            c.ring = t.accent;
            c.primary = t.accent;
            c.primary_hover = t.accent_hover;
            c.primary_active = t.accent_hover;
            c.primary_foreground = t.on_accent;
            c.button_primary = t.accent;
            c.button_primary_hover = t.accent_hover;
            c.button_primary_active = t.accent_hover;
            c.button_primary_foreground = t.on_accent;
            c.secondary = t.gray_100;
            c.secondary_hover = t.gray_200;
            c.secondary_active = t.gray_300;
            c.secondary_foreground = t.text_primary;
            c.button_secondary = t.gray_100;
            c.button_secondary_hover = t.gray_200;
            c.button_secondary_active = t.gray_300;
            c.button_secondary_foreground = t.text_primary;
            c.button_foreground = t.text_primary;
            c.button_hover = t.hover_bg;
            c.button_active = t.active_bg;
            c.muted = t.gray_100;
            c.muted_foreground = t.text_muted;
            c.accent = t.selected_bg;
            c.accent_foreground = t.selected_fg;
            c.popover = t.surface(SurfaceLayer::Elevated);
            c.popover_foreground = t.text_primary;
            c.sidebar = t.surface(SurfaceLayer::Layer1);
            c.sidebar_foreground = t.text_primary;
            c.sidebar_border = t.border;
            c.sidebar_accent = t.selected_bg;
            c.sidebar_accent_foreground = t.selected_fg;
            c.tab_bar = t.surface(SurfaceLayer::Layer1);
            c.tab_bar_segmented = t.gray_100;
            c.tab_active = t.selected_bg;
            c.tab_active_foreground = t.selected_fg;
            c.tab_foreground = t.text_secondary;
            c.list = canvas;
            c.list_hover = t.hover_bg;
            c.list_active = t.selected_bg;
            c.list_active_border = t.border_strong;
            c.selection = t.accent_soft;
            c.danger = t.negative;
            c.danger_foreground = t.on_accent;
            c.button_danger = t.negative;
            c.button_danger_hover = t.negative;
            c.button_danger_active = t.negative;
            c.button_danger_foreground = t.on_accent;
            c.warning = t.notice;
            c.success = t.positive;
            c.info = t.informative;
            c.scrollbar = t.surface(SurfaceLayer::Layer1);
            c.scrollbar_thumb = t.gray_400;
            c.scrollbar_thumb_hover = t.gray_500;
        });
    }
}
