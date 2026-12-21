//! Spectrum 2 Command Palette (`Ctrl+K`) with live filter and keyboard execution.

use gpui_kit::component::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::store::triage::{parse_natural_datetime, unix_now};
use crate::store::{Density, FolderKind, SnoozePreset, SortMode, ThemePreset, UiScale, UserPrefs};
use crate::ui::atoms::{container_card, hairline_h, kbd_hint};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    RADIUS_MD, S2Tokens, SP_4, SP_8, SP_12, SurfaceLayer, TYPE_BODY_S, TYPE_DETAIL, WEIGHT_MEDIUM,
};

/// Command triggered from the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteCommand {
    Compose,
    ComposeMass,
    OpenFirstAgentDraft,
    Reply,
    ReplyAll,
    Forward,
    Archive,
    Trash,
    ToggleStar,
    TogglePin,
    ToggleVip,
    ToggleRead,
    Snooze(SnoozePreset),
    SnoozeNatural(String),
    RemindNatural(String),
    SortBy(SortMode),
    SweepSender { keep_latest: bool, trash: bool },
    Unsubscribe,
    ScreenerAllow,
    ScreenerBlock,
    OpenFolder(FolderKind),
    OpenFiles,
    OpenSubscriptions,
    CycleLayout,
    CycleReaderMode,
    ToggleNav,
    ToggleDarkMode,
    SetThemePreset(ThemePreset),
    SetDensity(Density),
    SetUiScale(UiScale),
    SelectAllVisible,
    OpenSettings,
    OpenAddAccount,
    SyncNow,
    Undo,
    ToggleShortcuts,
}

/// Events emitted by [`CommandPaletteView`] back to [`WorkspaceView`].
#[derive(Clone, Debug)]
pub enum PaletteEvent {
    Execute(PaletteCommand),
    Close,
}

#[derive(Clone)]
struct PaletteItem {
    title: &'static str,
    group: &'static str,
    kbd: Option<&'static str>,
    icon: IconName,
    cmd: PaletteCommand,
}

fn catalog() -> Vec<PaletteItem> {
    vec![
        PaletteItem {
            title: "Compose new message",
            group: "Compose",
            kbd: Some("C"),
            icon: icons::compose(),
            cmd: PaletteCommand::Compose,
        },
        PaletteItem {
            title: "New Mass Email / Mail-Merge Campaign",
            group: "Compose",
            kbd: None,
            icon: icons::send(),
            cmd: PaletteCommand::ComposeMass,
        },
        PaletteItem {
            title: "Open latest AI Agent Review Draft",
            group: "Compose",
            kbd: None,
            icon: icons::sparkles(),
            cmd: PaletteCommand::OpenFirstAgentDraft,
        },
        PaletteItem {
            title: "Reply to sender",
            group: "Compose",
            kbd: Some("R"),
            icon: icons::reply(),
            cmd: PaletteCommand::Reply,
        },
        PaletteItem {
            title: "Reply all",
            group: "Compose",
            kbd: Some("A"),
            icon: icons::reply(),
            cmd: PaletteCommand::ReplyAll,
        },
        PaletteItem {
            title: "Forward thread",
            group: "Compose",
            kbd: Some("F"),
            icon: icons::forward(),
            cmd: PaletteCommand::Forward,
        },
        PaletteItem {
            title: "Archive thread",
            group: "Triage",
            kbd: Some("E"),
            icon: icons::archive(),
            cmd: PaletteCommand::Archive,
        },
        PaletteItem {
            title: "Move to Trash",
            group: "Triage",
            kbd: Some("#"),
            icon: icons::trash(),
            cmd: PaletteCommand::Trash,
        },
        PaletteItem {
            title: "Toggle star",
            group: "Triage",
            kbd: Some("S"),
            icon: icons::star(),
            cmd: PaletteCommand::ToggleStar,
        },
        PaletteItem {
            title: "Pin / Unpin thread to top",
            group: "Triage",
            kbd: Some("P"),
            icon: icons::sparkles(),
            cmd: PaletteCommand::TogglePin,
        },
        PaletteItem {
            title: "Toggle VIP priority for sender",
            group: "Triage",
            kbd: None,
            icon: icons::star(),
            cmd: PaletteCommand::ToggleVip,
        },
        PaletteItem {
            title: "Toggle read / unread",
            group: "Triage",
            kbd: Some("U"),
            icon: icons::mail(),
            cmd: PaletteCommand::ToggleRead,
        },
        PaletteItem {
            title: "Snooze: Later today",
            group: "Snooze",
            kbd: None,
            icon: icons::clock(),
            cmd: PaletteCommand::Snooze(SnoozePreset::LaterToday),
        },
        PaletteItem {
            title: "Snooze: Tomorrow morning",
            group: "Snooze",
            kbd: None,
            icon: icons::clock(),
            cmd: PaletteCommand::Snooze(SnoozePreset::TomorrowMorning),
        },
        PaletteItem {
            title: "Snooze: Next week",
            group: "Snooze",
            kbd: None,
            icon: icons::clock(),
            cmd: PaletteCommand::Snooze(SnoozePreset::NextWeek),
        },
        PaletteItem {
            title: "Snooze: 3 days",
            group: "Snooze",
            kbd: None,
            icon: icons::clock(),
            cmd: PaletteCommand::Snooze(SnoozePreset::ThreeDays),
        },
        PaletteItem {
            title: "Screener: Allow sender",
            group: "Screener",
            kbd: Some("Y"),
            icon: icons::check(),
            cmd: PaletteCommand::ScreenerAllow,
        },
        PaletteItem {
            title: "Screener: Block sender",
            group: "Screener",
            kbd: Some("N"),
            icon: icons::close(),
            cmd: PaletteCommand::ScreenerBlock,
        },
        PaletteItem {
            title: "Unsubscribe from sender",
            group: "Triage",
            kbd: Some("Ctrl+U"),
            icon: icons::bell(),
            cmd: PaletteCommand::Unsubscribe,
        },
        PaletteItem {
            title: "Undo last action",
            group: "Triage",
            kbd: Some("Z"),
            icon: icons::reply(),
            cmd: PaletteCommand::Undo,
        },
        PaletteItem {
            title: "Go to Inbox",
            group: "Navigate",
            kbd: None,
            icon: icons::inbox(),
            cmd: PaletteCommand::OpenFolder(FolderKind::Inbox),
        },
        PaletteItem {
            title: "Go to Important",
            group: "Navigate",
            kbd: None,
            icon: icons::sparkles(),
            cmd: PaletteCommand::OpenFolder(FolderKind::Important),
        },
        PaletteItem {
            title: "Go to Paper Trail (Receipts & Orders)",
            group: "Navigate",
            kbd: None,
            icon: icons::file_text(),
            cmd: PaletteCommand::OpenFolder(FolderKind::PaperTrail),
        },
        PaletteItem {
            title: "Open Files (Attachment Gallery)",
            group: "Navigate",
            kbd: None,
            icon: icons::attachment(),
            cmd: PaletteCommand::OpenFiles,
        },
        PaletteItem {
            title: "Sort: Group by sender",
            group: "View",
            kbd: None,
            icon: icons::user(),
            cmd: PaletteCommand::SortBy(SortMode::GroupBySender),
        },
        PaletteItem {
            title: "Sweep: Archive all from selected sender",
            group: "Triage",
            kbd: None,
            icon: icons::archive(),
            cmd: PaletteCommand::SweepSender {
                keep_latest: false,
                trash: false,
            },
        },
        PaletteItem {
            title: "Sweep: Keep latest & archive older from sender",
            group: "Triage",
            kbd: None,
            icon: icons::archive(),
            cmd: PaletteCommand::SweepSender {
                keep_latest: true,
                trash: false,
            },
        },
        PaletteItem {
            title: "Go to All Mail",
            group: "Navigate",
            kbd: None,
            icon: icons::folder_open(),
            cmd: PaletteCommand::OpenFolder(FolderKind::AllMail),
        },
        PaletteItem {
            title: "Go to Starred",
            group: "Navigate",
            kbd: None,
            icon: icons::star(),
            cmd: PaletteCommand::OpenFolder(FolderKind::Starred),
        },
        PaletteItem {
            title: "Go to Snoozed",
            group: "Navigate",
            kbd: None,
            icon: icons::clock(),
            cmd: PaletteCommand::OpenFolder(FolderKind::Snoozed),
        },
        PaletteItem {
            title: "Go to Sent",
            group: "Navigate",
            kbd: None,
            icon: icons::send(),
            cmd: PaletteCommand::OpenFolder(FolderKind::Sent),
        },
        PaletteItem {
            title: "Go to Drafts",
            group: "Navigate",
            kbd: None,
            icon: icons::file_text(),
            cmd: PaletteCommand::OpenFolder(FolderKind::Drafts),
        },
        PaletteItem {
            title: "Go to Archive",
            group: "Navigate",
            kbd: None,
            icon: icons::archive(),
            cmd: PaletteCommand::OpenFolder(FolderKind::Archive),
        },
        PaletteItem {
            title: "Manage Subscriptions (Mass Unsubscriber)",
            group: "Navigate",
            kbd: None,
            icon: icons::bell(),
            cmd: PaletteCommand::OpenSubscriptions,
        },
        PaletteItem {
            title: "Cycle layout (Full / Right / Below)",
            group: "View",
            kbd: Some("F8"),
            icon: icons::command(),
            cmd: PaletteCommand::CycleLayout,
        },
        PaletteItem {
            title: "Cycle reader mode (Original / Clean / Text)",
            group: "View",
            kbd: Some("V"),
            icon: icons::eye(),
            cmd: PaletteCommand::CycleReaderMode,
        },
        PaletteItem {
            title: "Toggle navigation rail",
            group: "View",
            kbd: Some("Ctrl+B"),
            icon: icons::panel_left(),
            cmd: PaletteCommand::ToggleNav,
        },
        PaletteItem {
            title: "Toggle Light / Dark theme",
            group: "Theme",
            kbd: None,
            icon: icons::palette(),
            cmd: PaletteCommand::ToggleDarkMode,
        },
        PaletteItem {
            title: "Theme: Spectrum (Adobe Neutral)",
            group: "Theme",
            kbd: None,
            icon: icons::palette(),
            cmd: PaletteCommand::SetThemePreset(ThemePreset::Spectrum),
        },
        PaletteItem {
            title: "Theme: Superhuman (Obsidian Violet)",
            group: "Theme",
            kbd: None,
            icon: icons::palette(),
            cmd: PaletteCommand::SetThemePreset(ThemePreset::Superhuman),
        },
        PaletteItem {
            title: "Theme: Paper (Warm Linen)",
            group: "Theme",
            kbd: None,
            icon: icons::palette(),
            cmd: PaletteCommand::SetThemePreset(ThemePreset::Paper),
        },
        PaletteItem {
            title: "Theme: Midnight (Deep Slate)",
            group: "Theme",
            kbd: None,
            icon: icons::palette(),
            cmd: PaletteCommand::SetThemePreset(ThemePreset::Midnight),
        },
        PaletteItem {
            title: "Density: Compact",
            group: "View",
            kbd: None,
            icon: icons::sliders(),
            cmd: PaletteCommand::SetDensity(Density::Compact),
        },
        PaletteItem {
            title: "Density: Comfortable",
            group: "View",
            kbd: None,
            icon: icons::sliders(),
            cmd: PaletteCommand::SetDensity(Density::Comfortable),
        },
        PaletteItem {
            title: "Density: Spacious",
            group: "View",
            kbd: None,
            icon: icons::sliders(),
            cmd: PaletteCommand::SetDensity(Density::Spacious),
        },
        PaletteItem {
            title: "UI Scale: Small (90%)",
            group: "View",
            kbd: None,
            icon: icons::sliders(),
            cmd: PaletteCommand::SetUiScale(UiScale::Small),
        },
        PaletteItem {
            title: "UI Scale: Default (100%)",
            group: "View",
            kbd: None,
            icon: icons::sliders(),
            cmd: PaletteCommand::SetUiScale(UiScale::Default),
        },
        PaletteItem {
            title: "UI Scale: Large (112%)",
            group: "View",
            kbd: None,
            icon: icons::sliders(),
            cmd: PaletteCommand::SetUiScale(UiScale::Large),
        },
        PaletteItem {
            title: "Select all visible threads",
            group: "Bulk",
            kbd: Some("Ctrl+A"),
            icon: icons::check(),
            cmd: PaletteCommand::SelectAllVisible,
        },
        PaletteItem {
            title: "Sync all accounts now",
            group: "Mail",
            kbd: Some("Ctrl+R"),
            icon: icons::refresh(),
            cmd: PaletteCommand::SyncNow,
        },
        PaletteItem {
            title: "Add email account",
            group: "Account",
            kbd: None,
            icon: icons::user(),
            cmd: PaletteCommand::OpenAddAccount,
        },
        PaletteItem {
            title: "Open Settings",
            group: "App",
            kbd: Some("Ctrl+,"),
            icon: icons::settings(),
            cmd: PaletteCommand::OpenSettings,
        },
        PaletteItem {
            title: "Show keyboard shortcuts",
            group: "Help",
            kbd: Some("?"),
            icon: icons::info(),
            cmd: PaletteCommand::ToggleShortcuts,
        },
    ]
}

pub struct CommandPaletteView {
    focus_handle: FocusHandle,
    query_input: Entity<InputState>,
    all_items: Vec<PaletteItem>,
    dynamic_items: Vec<(String, &'static str, IconName, PaletteCommand)>,
    filtered: Vec<usize>,
    selected_idx: usize,
    executed: bool,
    prefs: UserPrefs,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaletteEvent> for CommandPaletteView {}

impl CommandPaletteView {
    pub fn new(
        prefs: UserPrefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("Type a command or search actions…"));
        let all_items = catalog();
        let filtered: Vec<usize> = (0..all_items.len()).collect();

        query_input.update(cx, |input, cx| input.focus(window, cx));

        let sub = cx.subscribe_in(
            &query_input,
            window,
            |this, input, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    let q = input.read(cx).value().to_string();
                    this.apply_filter(&q);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.execute_selected(cx);
                }
                _ => {}
            },
        );

        Self {
            focus_handle: cx.focus_handle(),
            query_input,
            all_items,
            dynamic_items: Vec::new(),
            filtered,
            selected_idx: 0,
            executed: false,
            prefs,
            _subscriptions: vec![sub],
        }
    }

    fn apply_filter(&mut self, query: &str) {
        let needle = query.trim().to_ascii_lowercase();
        self.dynamic_items.clear();
        if let Some((_, nice)) = parse_natural_datetime(&needle, unix_now()) {
            let is_remind_first = needle.starts_with("remind");
            let snooze_entry = (
                format!("Snooze thread until {nice}"),
                "Smart Date",
                icons::clock(),
                PaletteCommand::SnoozeNatural(needle.clone()),
            );
            let remind_entry = (
                format!("Remind if no reply by {nice}"),
                "Smart Date",
                icons::bell(),
                PaletteCommand::RemindNatural(needle.clone()),
            );
            if is_remind_first {
                self.dynamic_items.push(remind_entry);
                self.dynamic_items.push(snooze_entry);
            } else {
                self.dynamic_items.push(snooze_entry);
                self.dynamic_items.push(remind_entry);
            }
        }
        if needle.is_empty() {
            self.filtered = (0..self.all_items.len()).collect();
        } else {
            self.filtered = self
                .all_items
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    item.title.to_ascii_lowercase().contains(&needle)
                        || item.group.to_ascii_lowercase().contains(&needle)
                })
                .map(|(i, _)| i)
                .collect();
        }
        self.selected_idx = 0;
    }

    fn total_visible(&self) -> usize {
        self.dynamic_items.len() + self.filtered.len()
    }

    fn execute_selected(&mut self, cx: &mut Context<Self>) {
        if self.executed {
            return;
        }
        if let Some((_, _, _, cmd)) = self.dynamic_items.get(self.selected_idx) {
            self.executed = true;
            cx.emit(PaletteEvent::Execute(cmd.clone()));
            return;
        }
        let static_pos = self.selected_idx.saturating_sub(self.dynamic_items.len());
        if let Some(&item_idx) = self.filtered.get(static_pos) {
            self.executed = true;
            let cmd = self.all_items[item_idx].cmd.clone();
            cx.emit(PaletteEvent::Execute(cmd));
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let total = self.total_visible();
        match ev.keystroke.key.as_str() {
            "escape" => cx.emit(PaletteEvent::Close),
            "down" => {
                if total > 0 {
                    self.selected_idx = (self.selected_idx + 1) % total;
                    cx.notify();
                }
            }
            "up" => {
                if total > 0 {
                    self.selected_idx = if self.selected_idx == 0 {
                        total - 1
                    } else {
                        self.selected_idx - 1
                    };
                    cx.notify();
                }
            }
            "enter" => self.execute_selected(cx),
            _ => {}
        }
    }
}

impl Focusable for CommandPaletteView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CommandPaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = S2Tokens::from_prefs(window, &self.prefs);
        let entity = cx.entity();

        let mut list = div()
            .id("palette-list")
            .w_full()
            .max_h(px(330.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(SP_4 / 2.0))
            .p(px(SP_4));

        if self.dynamic_items.is_empty() && self.filtered.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(TYPE_BODY_S))
                    .text_color(tokens.text_muted)
                    .child("No matching commands (tip: try 'snooze next tuesday 9am')"),
            );
        } else {
            for (pos, (title, group, icon, cmd)) in self.dynamic_items.iter().enumerate() {
                let selected = pos == self.selected_idx;
                let cmd = cmd.clone();
                let entity_click = entity.clone();
                list = list.child(
                    div()
                        .id(("palette-dyn-row", pos))
                        .w_full()
                        .h(px(34.0))
                        .px(px(SP_8))
                        .rounded(px(RADIUS_MD))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SP_8))
                        .cursor_pointer()
                        .when(selected, |el| {
                            el.bg(tokens.selected_bg).text_color(tokens.selected_fg)
                        })
                        .when(!selected, |el| {
                            el.text_color(tokens.text_primary)
                                .hover(move |s| s.bg(tokens.hover_bg))
                        })
                        .on_click(move |_, _, cx| {
                            entity_click.update(cx, |_, cx| {
                                cx.emit(PaletteEvent::Execute(cmd.clone()));
                            });
                        })
                        .child(icons::icon(
                            icon.clone(),
                            14.0,
                            if selected {
                                tokens.selected_fg
                            } else {
                                tokens.accent
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(px(TYPE_BODY_S))
                                .font_weight(WEIGHT_MEDIUM)
                                .child(title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(TYPE_DETAIL))
                                .text_color(tokens.accent)
                                .child(*group),
                        ),
                );
            }
            let dyn_offset = self.dynamic_items.len();
            for (pos, &idx) in self.filtered.iter().enumerate() {
                let item = &self.all_items[idx];
                let selected = (pos + dyn_offset) == self.selected_idx;
                let cmd = item.cmd.clone();
                let entity_click = entity.clone();

                list = list.child(
                    div()
                        .id(("palette-row", idx))
                        .w_full()
                        .h(px(34.0))
                        .px(px(SP_8))
                        .rounded(px(RADIUS_MD))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SP_8))
                        .cursor_pointer()
                        .when(selected, |el| {
                            el.bg(tokens.selected_bg).text_color(tokens.selected_fg)
                        })
                        .when(!selected, |el| {
                            el.text_color(tokens.text_primary)
                                .hover(move |s| s.bg(tokens.hover_bg))
                        })
                        .on_click(move |_, _, cx| {
                            entity_click.update(cx, |_, cx| {
                                cx.emit(PaletteEvent::Execute(cmd.clone()));
                            });
                        })
                        .child(icons::icon(
                            item.icon.clone(),
                            14.0,
                            if selected {
                                tokens.selected_fg
                            } else {
                                tokens.text_muted
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(px(TYPE_BODY_S))
                                .font_weight(WEIGHT_MEDIUM)
                                .child(item.title),
                        )
                        .child(
                            div()
                                .text_size(px(TYPE_DETAIL))
                                .text_color(tokens.text_muted)
                                .child(item.group),
                        )
                        .when_some(item.kbd, |el, k| el.child(kbd_hint(&tokens, k))),
                );
            }
        }

        let reduced = motion::prefers_reduced(self.prefs.reduced_motion, cx);
        let card = container_card(&tokens, SurfaceLayer::Elevated)
            .id("palette-dialog")
            .w(px(540.0))
            .p_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .px(px(SP_12))
                    .py(px(SP_8))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SP_8))
                    .child(icons::icon(icons::search(), 15.0, tokens.text_muted))
                    .child(
                        div().flex_1().child(
                            Input::new(&self.query_input)
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .child(kbd_hint(&tokens, "Esc")),
            )
            .child(hairline_h(&tokens))
            .child(list);

        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(72.0))
            .bg(tokens.active_bg)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Close)))
            .child(motion::reveal_modal(card, "palette-modal-reveal", reduced))
    }
}
