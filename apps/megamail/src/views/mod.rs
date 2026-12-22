//! Atomic GPUI Fast retained views for MegaMail (Adobe Spectrum 2 design system).

pub mod blitz_pane;
pub mod command_palette;
pub mod composer;
pub mod files_view;
pub mod html_pane;
pub mod nav_rail;
pub mod settings_modal;
pub mod setup_modal;
pub mod signature_editor;
pub mod subscriptions_view;
pub mod thread_list;
pub mod thread_reader;
pub mod workspace;

use crate::store::DmarcStatus;
use crate::ui::atoms::TrustLevel;

gpui_kit::actions!(
    megamail,
    [
        NextThread,
        PrevThread,
        OpenThread,
        BackToList,
        Archive,
        Trash,
        ToggleStar,
        TogglePin,
        ToggleRead,
        Compose,
        Reply,
        ReplyAll,
        Forward,
        ScreenerAllow,
        ScreenerBlock,
        CycleLayout,
        CycleReaderMode,
        ToggleNav,
        OpenPalette,
        OpenSettings,
        FocusSearch,
        Unsubscribe,
        Undo,
        ToggleShortcuts,
        SyncNow,
        SelectAll,
        Escape,
    ]
);

/// Map a core DMARC authentication status onto the Spectrum 2 trust badge scale.
#[inline]
pub fn dmarc_to_trust(dmarc: DmarcStatus) -> TrustLevel {
    match dmarc {
        DmarcStatus::Pass => TrustLevel::Verified,
        DmarcStatus::Neutral => TrustLevel::Neutral,
        DmarcStatus::Fail => TrustLevel::Warning,
        DmarcStatus::Suspicious => TrustLevel::Suspicious,
    }
}

/// Open an external `http://`, `https://`, or `mailto:` URL in the OS handler.
pub fn open_external_url(url: &str) {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("mailto:"))
    {
        return;
    }

    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(trimmed).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(trimmed).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", trimmed])
        .spawn();
}

/// Format an attachment byte size into a compact human label.
pub fn format_bytes(bytes: usize) -> String {
    const KB: usize = 1024;
    const MB: usize = 1024 * 1024;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{} KB", (bytes + KB / 2) / KB)
    } else {
        format!("{bytes} B")
    }
}
