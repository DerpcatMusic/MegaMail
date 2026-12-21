//! Verified outline icons mapped onto `gpui_kit::component::IconName`.
//!
//! Every variant referenced here is present in GPUI Kit's default component
//! icon bundle (`default-icons.txt`) for both `0.7.1` and `1.1.0`.

#![allow(dead_code)]

use gpui_kit::component::{Icon, IconName};
use gpui_kit::{Hsla, IntoElement, Styled as _, px};

/// Render a sized, tinted GPUI Kit outline icon.
pub fn icon(name: IconName, size_px: f32, color: Hsla) -> impl IntoElement {
    Icon::new(name).size(px(size_px)).text_color(color)
}

#[inline]
pub fn inbox() -> IconName {
    IconName::Inbox
}
#[inline]
pub fn search() -> IconName {
    IconName::Search
}
#[inline]
pub fn star() -> IconName {
    IconName::Star
}
#[inline]
pub fn star_filled() -> IconName {
    IconName::StarFill
}
#[inline]
pub fn star_off() -> IconName {
    IconName::StarOff
}
#[inline]
pub fn trash() -> IconName {
    IconName::Delete
}
#[inline]
pub fn archive() -> IconName {
    IconName::FolderClosed
}
#[inline]
pub fn send() -> IconName {
    IconName::ArrowUp
}
#[inline]
pub fn compose() -> IconName {
    IconName::Plus
}
#[inline]
pub fn settings() -> IconName {
    IconName::Settings
}
#[inline]
pub fn menu() -> IconName {
    IconName::Menu
}
#[inline]
pub fn panel_left() -> IconName {
    IconName::PanelLeft
}
#[inline]
pub fn panel_left_close() -> IconName {
    IconName::PanelLeftClose
}
#[inline]
pub fn panel_left_open() -> IconName {
    IconName::PanelLeftOpen
}
#[inline]
pub fn check() -> IconName {
    IconName::Check
}
#[inline]
pub fn close() -> IconName {
    IconName::Close
}
#[inline]
pub fn chevron_down() -> IconName {
    IconName::ChevronDown
}
#[inline]
pub fn chevron_right() -> IconName {
    IconName::ChevronRight
}
#[inline]
pub fn chevron_left() -> IconName {
    IconName::ChevronLeft
}
#[inline]
pub fn chevron_up() -> IconName {
    IconName::ChevronUp
}
#[inline]
pub fn more() -> IconName {
    IconName::Ellipsis
}
#[inline]
pub fn mail() -> IconName {
    IconName::Inbox
}
#[inline]
pub fn clock() -> IconName {
    IconName::Calendar
}
#[inline]
pub fn bell() -> IconName {
    IconName::Bell
}
#[inline]
pub fn shield_alert() -> IconName {
    IconName::TriangleAlert
}
#[inline]
pub fn shield_check() -> IconName {
    IconName::CircleCheck
}
#[inline]
pub fn attachment() -> IconName {
    IconName::File
}
#[inline]
pub fn reply() -> IconName {
    IconName::Undo2
}
#[inline]
pub fn forward() -> IconName {
    IconName::Redo2
}
#[inline]
pub fn refresh() -> IconName {
    IconName::RefreshCw
}
#[inline]
pub fn sun() -> IconName {
    IconName::Sun
}
#[inline]
pub fn moon() -> IconName {
    IconName::Moon
}
#[inline]
pub fn command() -> IconName {
    IconName::LayoutDashboard
}
#[inline]
pub fn file_text() -> IconName {
    IconName::FileText
}
#[inline]
pub fn globe() -> IconName {
    IconName::Globe
}
#[inline]
pub fn user() -> IconName {
    IconName::User
}
#[inline]
pub fn back() -> IconName {
    IconName::ArrowLeft
}
#[inline]
pub fn arrow_up() -> IconName {
    IconName::ArrowUp
}
#[inline]
pub fn arrow_down() -> IconName {
    IconName::ArrowDown
}
#[inline]
pub fn eye() -> IconName {
    IconName::Eye
}
#[inline]
pub fn eye_off() -> IconName {
    IconName::EyeOff
}
#[inline]
pub fn folder() -> IconName {
    IconName::Folder
}
#[inline]
pub fn folder_open() -> IconName {
    IconName::FolderOpen
}
#[inline]
pub fn info() -> IconName {
    IconName::Info
}
#[inline]
pub fn warning() -> IconName {
    IconName::TriangleAlert
}
#[inline]
pub fn error() -> IconName {
    IconName::CircleX
}
#[inline]
pub fn copy() -> IconName {
    IconName::Copy
}
#[inline]
pub fn external_link() -> IconName {
    IconName::ExternalLink
}
#[inline]
pub fn palette() -> IconName {
    IconName::Palette
}
#[inline]
pub fn sort_asc() -> IconName {
    IconName::SortAscending
}
#[inline]
pub fn sort_desc() -> IconName {
    IconName::SortDescending
}
#[inline]
pub fn filter() -> IconName {
    IconName::Settings2
}
#[inline]
pub fn sort() -> IconName {
    IconName::ChevronsUpDown
}
#[inline]
pub fn sliders() -> IconName {
    IconName::Settings2
}
#[inline]
pub fn layout() -> IconName {
    IconName::LayoutDashboard
}
#[inline]
pub fn sparkles() -> IconName {
    IconName::Asterisk
}
