//! Public domain types shared across the mail store and GPUI views.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutMode {
    Full,
    #[default]
    Right,
    Below,
}

impl LayoutMode {
    pub fn next(self) -> Self {
        match self {
            LayoutMode::Full => LayoutMode::Right,
            LayoutMode::Right => LayoutMode::Below,
            LayoutMode::Below => LayoutMode::Full,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            LayoutMode::Full => "Full",
            LayoutMode::Right => "Right",
            LayoutMode::Below => "Below",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReaderMode {
    #[default]
    Original,
    Clean,
    Text,
}

impl ReaderMode {
    pub fn next(self) -> Self {
        match self {
            ReaderMode::Original => ReaderMode::Clean,
            ReaderMode::Clean => ReaderMode::Text,
            ReaderMode::Text => ReaderMode::Original,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ReaderMode::Original => "Original",
            ReaderMode::Clean => "Clean",
            ReaderMode::Text => "Text",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SplitKind {
    #[default]
    All,
    People,
    Screener,
    Updates,
    Newsletters,
}

impl SplitKind {
    pub const ALL: [SplitKind; 5] = [
        SplitKind::All,
        SplitKind::People,
        SplitKind::Screener,
        SplitKind::Updates,
        SplitKind::Newsletters,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            SplitKind::All => "All",
            SplitKind::People => "People",
            SplitKind::Screener => "Screener",
            SplitKind::Updates => "Updates",
            SplitKind::Newsletters => "Lists",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FilterMode {
    #[default]
    All,
    Unread,
    Starred,
    Attachments,
}

impl FilterMode {
    pub const ALL: [FilterMode; 4] = [
        FilterMode::All,
        FilterMode::Unread,
        FilterMode::Starred,
        FilterMode::Attachments,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            FilterMode::All => "All",
            FilterMode::Unread => "Unread",
            FilterMode::Starred => "Starred",
            FilterMode::Attachments => "Attachments",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SortMode {
    #[default]
    Newest,
    UnreadFirst,
}

impl SortMode {
    pub const ALL: [SortMode; 2] = [SortMode::Newest, SortMode::UnreadFirst];

    pub fn label(&self) -> &'static str {
        match self {
            SortMode::Newest => "Newest first",
            SortMode::UnreadFirst => "Unread first",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ThemePreset {
    #[default]
    Spectrum,
    Superhuman,
    Paper,
    Midnight,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 4] = [
        ThemePreset::Spectrum,
        ThemePreset::Superhuman,
        ThemePreset::Paper,
        ThemePreset::Midnight,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            ThemePreset::Spectrum => "Spectrum",
            ThemePreset::Superhuman => "Superhuman",
            ThemePreset::Paper => "Paper",
            ThemePreset::Midnight => "Midnight",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            ThemePreset::Spectrum => "Adobe neutral · Blue",
            ThemePreset::Superhuman => "Obsidian · Violet",
            ThemePreset::Paper => "Warm linen · Teal",
            ThemePreset::Midnight => "Deep slate · Sky",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

impl Density {
    pub const ALL: [Density; 3] = [
        Density::Compact,
        Density::Comfortable,
        Density::Spacious,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Density::Compact => "Compact",
            Density::Comfortable => "Comfortable",
            Density::Spacious => "Spacious",
        }
    }

    pub fn space_factor(self) -> f32 {
        match self {
            Density::Compact => 0.78,
            Density::Comfortable => 1.0,
            Density::Spacious => 1.24,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UiScale {
    Small,
    #[default]
    Default,
    Large,
}

impl UiScale {
    pub const ALL: [UiScale; 3] = [UiScale::Small, UiScale::Default, UiScale::Large];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            UiScale::Small => "Small (90%)",
            UiScale::Default => "Default (100%)",
            UiScale::Large => "Large (112%)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            UiScale::Small => "90%",
            UiScale::Default => "100%",
            UiScale::Large => "112%",
        }
    }

    pub fn factor(self) -> f32 {
        match self {
            UiScale::Small => 0.90,
            UiScale::Default => 1.0,
            UiScale::Large => 1.12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FolderKind {
    Inbox,
    Important,
    Starred,
    Snoozed,
    Sent,
    Drafts,
    AllMail,
    Archive,
    Spam,
    Trash,
    Custom(String),
}

impl FolderKind {
    pub fn label(&self) -> String {
        match self {
            FolderKind::Inbox => "Inbox".into(),
            FolderKind::Important => "Important".into(),
            FolderKind::Starred => "Starred".into(),
            FolderKind::Snoozed => "Snoozed".into(),
            FolderKind::Sent => "Sent".into(),
            FolderKind::Drafts => "Drafts".into(),
            FolderKind::AllMail => "All Mail".into(),
            FolderKind::Archive => "Archive".into(),
            FolderKind::Spam => "Spam".into(),
            FolderKind::Trash => "Trash".into(),
            FolderKind::Custom(name) => name.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnoozePreset {
    LaterToday,
    TomorrowMorning,
    NextWeek,
    ThreeDays,
}

impl SnoozePreset {
    pub const ALL: [SnoozePreset; 4] = [
        SnoozePreset::LaterToday,
        SnoozePreset::TomorrowMorning,
        SnoozePreset::NextWeek,
        SnoozePreset::ThreeDays,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            SnoozePreset::LaterToday => "Later today",
            SnoozePreset::TomorrowMorning => "Tomorrow morning",
            SnoozePreset::NextWeek => "Next week",
            SnoozePreset::ThreeDays => "In 3 days",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendLaterPreset {
    InOneHour,
    TomorrowMorning,
    NextMonday,
}

impl SendLaterPreset {
    pub const ALL: [SendLaterPreset; 3] = [
        SendLaterPreset::InOneHour,
        SendLaterPreset::TomorrowMorning,
        SendLaterPreset::NextMonday,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            SendLaterPreset::InOneHour => "In 1 hour",
            SendLaterPreset::TomorrowMorning => "Tomorrow morning",
            SendLaterPreset::NextMonday => "Next Monday",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DmarcStatus {
    Pass,
    #[default]
    Neutral,
    Fail,
    Suspicious,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct AccountSummary {
    pub id: String,
    pub label: String,
    pub email: String,
    pub unread: usize,
    pub connected: bool,
    pub syncing: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct FolderSummary {
    pub id: String,
    pub kind: FolderKind,
    pub name: String,
    pub unread: usize,
    pub total: usize,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct ThreadRow {
    pub id: String,
    pub account_id: String,
    pub folder_id: String,
    pub uid: u32,
    pub sender_name: String,
    pub sender_email: String,
    pub recipients_label: String,
    pub subject: String,
    pub snippet: String,
    pub timestamp: String,
    pub unread: bool,
    pub starred: bool,
    pub has_attachments: bool,
    pub message_count: usize,
    pub split: SplitKind,
    pub dmarc: DmarcStatus,
    pub snoozed_until: Option<String>,
    pub needs_reply: bool,
    pub avatar_path: Option<std::path::PathBuf>,
    pub date_group: String,
    pub timestamp_secs: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct AttachmentMeta {
    pub name: String,
    pub mime: String,
    pub size_bytes: usize,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct MessageItem {
    pub uid: u32,
    pub message_id: String,
    pub sender_name: String,
    pub sender_email: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    pub date: String,
    pub html: Option<String>,
    pub text: String,
    pub clean_markdown: String,
    pub dmarc: DmarcStatus,
    pub is_junk: bool,
    pub attachments: Vec<AttachmentMeta>,
    pub unsubscribe_url: Option<String>,
    pub unsubscribe_mailto: Option<String>,
    pub one_click_unsubscribe: bool,
    pub collapsed: bool,
    pub avatar_path: Option<std::path::PathBuf>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct ThreadDetail {
    pub thread_id: String,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub sender_domain: String,
    pub dmarc: DmarcStatus,
    pub messages: Vec<MessageItem>,
    pub recent_from_sender: Vec<String>,
    pub images_allowed: bool,
    pub avatar_path: Option<std::path::PathBuf>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct ComposeDraft {
    pub id: String,
    pub account_id: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub html_body: String,
    pub signature_id: Option<String>,
    pub align: crate::store::signatures::TextAlign,
    pub font: crate::store::signatures::ComposeFont,
    pub font_size_px: u16,
    pub text_color_hex: Option<String>,
    pub mass_recipients: Vec<crate::store::signatures::MassRecipient>,
    pub agent_draft_id: Option<String>,
    pub archive_after_send: bool,
    pub attachments: Vec<String>,
    pub in_reply_to: Option<String>,
    pub send_later: Option<SendLaterPreset>,
    pub remind_if_no_reply: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SubscriptionItem {
    pub sender_email: String,
    pub sender_name: String,
    pub domain: String,
    pub count: usize,
    pub one_click_url: Option<String>,
    pub mailto: Option<String>,
    pub web_url: Option<String>,
    pub selected: bool,
    pub unsubscribed: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct UndoBanner {
    pub id: u64,
    pub label: String,
    pub seconds_left: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPrefs {
    pub layout: LayoutMode,
    pub reader_mode: ReaderMode,
    pub dark_mode: Option<bool>,
    pub theme_preset: ThemePreset,
    pub density: Density,
    pub ui_scale: UiScale,
    pub nav_collapsed: bool,
    pub reduced_motion: bool,
    pub auto_load_images: bool,
    pub show_sender_panel: bool,
    pub auto_advance: bool,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            layout: LayoutMode::Right,
            reader_mode: ReaderMode::Original,
            dark_mode: None,
            theme_preset: ThemePreset::Spectrum,
            density: Density::Comfortable,
            ui_scale: UiScale::Default,
            nav_collapsed: false,
            reduced_motion: false,
            auto_load_images: true,
            show_sender_panel: false,
            auto_advance: true,
        }
    }
}
