//! Root retained GPUI Fast workspace orchestrating `NavRailView`, `ThreadListView`,
//! `ThreadReaderView`, `SubscriptionsView`, overlays, keyboard shortcuts, and `UndoToast`.

use std::time::Duration;

use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, deferred, div, px,
};

use crate::store::{ComposeDraft, LayoutMode, MailStore, MessageItem, SplitKind};
use crate::ui::atoms::{action_btn, container_card, hairline_h, kbd_hint, surface, undo_toast};
use crate::ui::icons;
use crate::ui::motion;
use crate::ui::tokens::{
    ButtonTone, RADIUS_MD, S2Tokens, SP_6, SP_8, SP_12, SP_16, SurfaceLayer, TYPE_DETAIL,
    TYPE_TITLE_M, WEIGHT_BOLD,
};
use crate::views::command_palette::{CommandPaletteView, PaletteCommand, PaletteEvent};
use crate::views::composer::{ComposerEvent, ComposerView};
use crate::views::files_view::{FilesEvent, FilesView};
use crate::views::nav_rail::{NavEvent, NavRailView};
use crate::views::settings_modal::{SettingsEvent, SettingsModal};
use crate::views::setup_modal::{SetupEvent, SetupModal};
use crate::views::subscriptions_view::{SubscriptionsEvent, SubscriptionsView};
use crate::views::thread_list::{ThreadListEvent, ThreadListView};
use crate::views::thread_reader::{ReaderEvent, ThreadReaderView};
use crate::views::{
    Archive, BackToList, Compose, CycleLayout, CycleReaderMode, Escape, FocusSearch, Forward,
    NextThread, OpenPalette, OpenSettings, OpenThread, PrevThread, Reply, ReplyAll, ScreenerAllow,
    ScreenerBlock, SelectAll, SyncNow, ToggleNav, TogglePin, ToggleRead, ToggleShortcuts,
    ToggleStar, Trash, Undo, Unsubscribe,
};

enum ActiveOverlay {
    Palette(Entity<CommandPaletteView>),
    Composer(Entity<ComposerView>),
    Settings(Entity<SettingsModal>),
    Setup(Entity<SetupModal>),
    Shortcuts,
}

const UNDO_TICK_INTERVAL_MS: u64 = 500;
const NAV_RAIL_DEFAULT_PX: f32 = 200.0;
const NAV_RAIL_MIN_PX: f32 = 170.0;
const NAV_RAIL_MAX_PX: f32 = 320.0;
const NAV_RAIL_COLLAPSED_PX: f32 = 56.0;
const LIST_PANE_WIDTH_PX: f32 = 340.0;
const LIST_PANE_MIN_WIDTH_PX: f32 = 260.0;
const LIST_PANE_MAX_WIDTH_PX: f32 = 580.0;
const LIST_PANE_HEIGHT_BELOW_PX: f32 = 300.0;
const LIST_PANE_MIN_HEIGHT_BELOW_PX: f32 = 180.0;
const LIST_PANE_MAX_HEIGHT_BELOW_PX: f32 = 560.0;

pub struct WorkspaceView {
    focus_handle: FocusHandle,
    store: Entity<MailStore>,
    nav_rail: Entity<NavRailView>,
    thread_list: Entity<ThreadListView>,
    thread_reader: Entity<ThreadReaderView>,
    nav_split_state: Entity<ResizableState>,
    right_split_state: Entity<ResizableState>,
    below_split_state: Entity<ResizableState>,
    subscriptions_view: Option<Entity<SubscriptionsView>>,
    files_view: Option<Entity<FilesView>>,
    overlay: Option<ActiveOverlay>,
    full_showing_reader: bool,
    _poll_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceView {
    pub fn new(store: Entity<MailStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let nav_rail = cx.new(|cx| NavRailView::new(store.clone(), cx));
        let thread_list = cx.new(|cx| ThreadListView::new(store.clone(), window, cx));
        let thread_reader = cx.new(|cx| ThreadReaderView::new(store.clone(), window, cx));
        let nav_split_state = cx.new(|_| ResizableState::default());
        let right_split_state = cx.new(|_| ResizableState::default());
        let below_split_state = cx.new(|_| ResizableState::default());

        let mut subs = Vec::new();

        subs.push(cx.observe(&store, |_, _, cx| {
            cx.notify();
        }));

        subs.push(cx.subscribe_in(
            &nav_rail,
            window,
            |this, _, ev: &NavEvent, window, cx| match ev {
                NavEvent::Compose => this.open_composer(None, false, false, window, cx),
                NavEvent::OpenAgentDraft(id) => {
                    let id = id.clone();
                    let draft = this.store.update(cx, |s, _| s.open_agent_draft(&id));
                    if let Some(draft) = draft {
                        this.open_compose_draft(draft, window, cx);
                    }
                }
                NavEvent::FolderSelected => {
                    this.subscriptions_view = None;
                    this.files_view = None;
                    this.full_showing_reader = false;
                    cx.notify();
                }
                NavEvent::OpenFiles => this.open_files(window, cx),
                NavEvent::OpenSubscriptions => this.open_subscriptions(window, cx),
                NavEvent::OpenSettings => this.open_settings(window, cx),
                NavEvent::OpenAddAccount => this.open_setup(window, cx),
            },
        ));

        subs.push(cx.subscribe_in(
            &thread_list,
            window,
            |this, _, ev: &ThreadListEvent, window, cx| match ev {
                ThreadListEvent::OpenThread(tid) => {
                    let tid = tid.clone();
                    this.store.update(cx, |s, cx| {
                        if s.selected_thread_id() != Some(tid.as_str()) {
                            s.select_thread(Some(tid));
                            cx.notify();
                        }
                    });
                    if this.store.read(cx).prefs().layout == LayoutMode::Full {
                        this.full_showing_reader = true;
                        cx.notify();
                    }
                }
                ThreadListEvent::RequestSync => {
                    this.store.update(cx, |s, cx| {
                        s.sync_now();
                        cx.notify();
                    });
                }
                ThreadListEvent::ReplyThread {
                    thread_id,
                    reply_all,
                    forward,
                } => {
                    let tid = thread_id.clone();
                    this.store.update(cx, |s, cx| {
                        s.select_thread(Some(tid));
                        cx.notify();
                    });
                    let msg = this.latest_message(cx);
                    this.open_composer(msg.as_ref(), *reply_all, *forward, window, cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &thread_reader,
            window,
            |this, _, ev: &ReaderEvent, window, cx| match ev {
                ReaderEvent::BackToList => {
                    this.full_showing_reader = false;
                    cx.notify();
                }
                ReaderEvent::Reply {
                    message,
                    reply_all,
                    forward,
                } => {
                    this.open_composer(message.as_ref(), *reply_all, *forward, window, cx);
                }
                ReaderEvent::Unsubscribe => {
                    this.store.update(cx, |s, cx| {
                        let _ = s.unsubscribe_selected();
                        cx.notify();
                    });
                }
            },
        ));

        // Instant event-driven wakeup loop: reacts in <1ms when IMAP IDLE pushes a new email,
        // cache hydrator finishes a folder, or a brand logo downloads; falls back to a quiet
        // 500ms tick only for Undo countdowns & due snooze expiry.
        let store_poll = store.clone();
        let mut wakeup_rx = store.update(cx, |s, _| s.take_event_wakeup());
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                if let Some(rx) = wakeup_rx.as_mut() {
                    let mut timer = cx
                        .background_executor()
                        .timer(Duration::from_millis(UNDO_TICK_INTERVAL_MS))
                        .fuse();
                    let mut wake = rx.next().fuse();
                    futures::select_biased! {
                        item = wake => {
                            if item.is_none() {
                                wakeup_rx = None;
                            } else {
                                // Drain burst notifications queued in the same microsecond.
                                while rx.try_recv().is_ok() {}
                            }
                        }
                        _ = timer => {}
                    }
                } else {
                    cx.background_executor()
                        .timer(Duration::from_millis(UNDO_TICK_INTERVAL_MS))
                        .await;
                }
                let alive = this.update(cx, |_, cx| {
                    let changed = store_poll.update(cx, |s, cx| {
                        let ev_changed = s.poll_events();
                        let undo_changed = s.tick_undo();
                        if ev_changed || undo_changed {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    });
                    if changed {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        Self {
            focus_handle,
            store,
            nav_rail,
            thread_list,
            thread_reader,
            nav_split_state,
            right_split_state,
            below_split_state,
            subscriptions_view: None,
            files_view: None,
            overlay: None,
            full_showing_reader: false,
            _poll_task: poll_task,
            _subscriptions: subs,
        }
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefs = self.store.read(cx).prefs().clone();
        let palette = cx.new(|cx| CommandPaletteView::new(prefs, window, cx));
        cx.subscribe_in(
            &palette,
            window,
            |this, _, ev: &PaletteEvent, window, cx| match ev {
                PaletteEvent::Close => this.close_overlay(window, cx),
                PaletteEvent::Execute(cmd) => {
                    let cmd = cmd.clone();
                    this.close_overlay(window, cx);
                    this.run_palette_command(cmd, window, cx);
                }
            },
        )
        .detach();
        self.overlay = Some(ActiveOverlay::Palette(palette));
        cx.notify();
    }

    fn open_composer(
        &mut self,
        reply_to: Option<&MessageItem>,
        reply_all: bool,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self
            .store
            .update(cx, |s, _| s.start_compose(reply_to, reply_all, forward));
        self.open_compose_draft(draft, window, cx);
    }

    fn open_compose_draft(
        &mut self,
        draft: ComposeDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composer = cx.new(|cx| ComposerView::new(draft, self.store.clone(), window, cx));
        cx.subscribe_in(
            &composer,
            window,
            |this, _, ev: &ComposerEvent, window, cx| match ev {
                ComposerEvent::Send(draft) => {
                    let draft = draft.clone();
                    this.store.update(cx, |s, cx| {
                        s.send_draft(draft);
                        cx.notify();
                    });
                    this.close_overlay(window, cx);
                }
                ComposerEvent::Discard => this.close_overlay(window, cx),
            },
        )
        .detach();
        self.overlay = Some(ActiveOverlay::Composer(composer));
        cx.notify();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = cx.new(|cx| SettingsModal::new(self.store.clone(), window, cx));
        cx.subscribe_in(
            &settings,
            window,
            |this, _, ev: &SettingsEvent, window, cx| {
                if matches!(ev, SettingsEvent::Close) {
                    this.close_overlay(window, cx);
                }
            },
        )
        .detach();
        self.overlay = Some(ActiveOverlay::Settings(settings));
        cx.notify();
    }

    fn open_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setup = cx.new(|cx| SetupModal::new(self.store.clone(), window, cx));
        cx.subscribe_in(
            &setup,
            window,
            |this, _, ev: &SetupEvent, window, cx| match ev {
                SetupEvent::AccountAdded(msg) => {
                    tracing::info!("{msg}");
                    this.close_overlay(window, cx);
                }
                SetupEvent::Close => this.close_overlay(window, cx),
            },
        )
        .detach();
        self.overlay = Some(ActiveOverlay::Setup(setup));
        cx.notify();
    }

    fn open_subscriptions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files_view = None;
        let subs_view = cx.new(|cx| SubscriptionsView::new(self.store.clone(), cx));
        cx.subscribe_in(
            &subs_view,
            window,
            |this, _, ev: &SubscriptionsEvent, _, cx| {
                if matches!(ev, SubscriptionsEvent::Close) {
                    this.subscriptions_view = None;
                    this.nav_rail
                        .update(cx, |rail, cx| rail.set_subscriptions_active(false, cx));
                    cx.notify();
                }
            },
        )
        .detach();
        self.subscriptions_view = Some(subs_view);
        self.nav_rail
            .update(cx, |rail, cx| rail.set_subscriptions_active(true, cx));
        cx.notify();
    }

    fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.subscriptions_view = None;
        let fv = cx.new(|cx| FilesView::new(self.store.clone(), window, cx));
        cx.subscribe_in(&fv, window, |this, _, ev: &FilesEvent, _, cx| match ev {
            FilesEvent::Close => {
                this.files_view = None;
                this.nav_rail
                    .update(cx, |rail, cx| rail.set_files_active(false, cx));
                cx.notify();
            }
            FilesEvent::OpenThread(tid) => {
                let tid = tid.clone();
                this.files_view = None;
                this.nav_rail
                    .update(cx, |rail, cx| rail.set_files_active(false, cx));
                this.store.update(cx, |s, cx| {
                    s.open_thread_from_gallery(&tid);
                    cx.notify();
                });
                if this.store.read(cx).prefs().layout == LayoutMode::Full {
                    this.full_showing_reader = true;
                }
                cx.notify();
            }
        })
        .detach();
        self.files_view = Some(fv);
        self.nav_rail
            .update(cx, |rail, cx| rail.set_files_active(true, cx));
        cx.notify();
    }

    fn latest_message(&self, cx: &Context<Self>) -> Option<MessageItem> {
        self.store
            .read(cx)
            .active_detail()
            .and_then(|d| d.messages.last().cloned())
    }

    fn run_palette_command(
        &mut self,
        cmd: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            PaletteCommand::Compose => self.open_composer(None, false, false, window, cx),
            PaletteCommand::ComposeMass => {
                let mut draft = self.store.update(cx, |s, _| s.start_compose(None, false, false));
                draft.mass_recipients = vec![crate::store::MassRecipient {
                    email: "recipient@example.com".into(),
                    name: "First Name".into(),
                }];
                self.open_compose_draft(draft, window, cx);
            }
            PaletteCommand::OpenFirstAgentDraft => {
                let first_id = self
                    .store
                    .read(cx)
                    .agent_drafts()
                    .first()
                    .map(|d| d.id.clone());
                if let Some(id) = first_id {
                    if let Some(draft) = self.store.update(cx, |s, _| s.open_agent_draft(&id)) {
                        self.open_compose_draft(draft, window, cx);
                    }
                }
            }
            PaletteCommand::Reply => {
                let m = self.latest_message(cx);
                self.open_composer(m.as_ref(), false, false, window, cx);
            }
            PaletteCommand::ReplyAll => {
                let m = self.latest_message(cx);
                self.open_composer(m.as_ref(), true, false, window, cx);
            }
            PaletteCommand::Forward => {
                let m = self.latest_message(cx);
                self.open_composer(m.as_ref(), false, true, window, cx);
            }
            PaletteCommand::Archive => self.store.update(cx, |s, cx| {
                s.archive_selected();
                cx.notify();
            }),
            PaletteCommand::Trash => self.store.update(cx, |s, cx| {
                s.trash_selected();
                cx.notify();
            }),
            PaletteCommand::ToggleStar => self.store.update(cx, |s, cx| {
                s.toggle_star_selected();
                cx.notify();
            }),
            PaletteCommand::TogglePin => self.store.update(cx, |s, cx| {
                s.toggle_pin_selected();
                cx.notify();
            }),
            PaletteCommand::ToggleVip => {
                let sender = self
                    .store
                    .read(cx)
                    .selected_thread_id()
                    .and_then(|id| {
                        self.store
                            .read(cx)
                            .visible_threads()
                            .iter()
                            .find(|t| t.id == id)
                            .map(|t| t.sender_email.clone())
                    });
                if let Some(email) = sender {
                    self.store.update(cx, |s, cx| {
                        s.toggle_vip_sender(&email);
                        cx.notify();
                    });
                }
            }
            PaletteCommand::ToggleRead => self.store.update(cx, |s, cx| {
                s.toggle_read_selected();
                cx.notify();
            }),
            PaletteCommand::Snooze(preset) => self.store.update(cx, |s, cx| {
                s.snooze_selected(preset);
                cx.notify();
            }),
            PaletteCommand::SnoozeNatural(expr) => self.store.update(cx, |s, cx| {
                let _ = s.snooze_selected_natural(&expr);
                cx.notify();
            }),
            PaletteCommand::RemindNatural(expr) => self.store.update(cx, |s, cx| {
                let _ = s.remind_selected_natural(&expr);
                cx.notify();
            }),
            PaletteCommand::SortBy(mode) => self.store.update(cx, |s, cx| {
                s.set_sort_mode(mode);
                cx.notify();
            }),
            PaletteCommand::SweepSender { keep_latest, trash } => {
                let sender = self.store.read(cx).selected_thread_id().and_then(|id| {
                    self.store
                        .read(cx)
                        .visible_threads()
                        .iter()
                        .find(|t| t.id == id)
                        .map(|t| t.sender_email.clone())
                });
                if let Some(email) = sender {
                    self.store.update(cx, |s, cx| {
                        s.sweep_sender(&email, keep_latest, trash);
                        cx.notify();
                    });
                }
            }
            PaletteCommand::OpenFiles => self.open_files(window, cx),
            PaletteCommand::Unsubscribe => self.store.update(cx, |s, cx| {
                let _ = s.unsubscribe_selected();
                cx.notify();
            }),
            PaletteCommand::ScreenerAllow => self.store.update(cx, |s, cx| {
                s.screener_decision(true);
                cx.notify();
            }),
            PaletteCommand::ScreenerBlock => self.store.update(cx, |s, cx| {
                s.screener_decision(false);
                cx.notify();
            }),
            PaletteCommand::OpenFolder(kind) => {
                self.subscriptions_view = None;
                self.nav_rail
                    .update(cx, |rail, cx| rail.set_subscriptions_active(false, cx));
                self.store.update(cx, |s, cx| {
                    s.select_folder(kind);
                    cx.notify();
                });
            }
            PaletteCommand::OpenSubscriptions => self.open_subscriptions(window, cx),
            PaletteCommand::CycleLayout => {
                self.store.update(cx, |s, cx| {
                    s.cycle_layout();
                    cx.notify();
                });
            }
            PaletteCommand::CycleReaderMode => self.store.update(cx, |s, cx| {
                s.cycle_reader_mode();
                cx.notify();
            }),
            PaletteCommand::ToggleNav => self.store.update(cx, |s, cx| {
                s.toggle_nav_collapsed();
                cx.notify();
            }),
            PaletteCommand::ToggleDarkMode => self.store.update(cx, |s, cx| {
                s.toggle_theme();
                cx.notify();
            }),
            PaletteCommand::SetThemePreset(preset) => self.store.update(cx, |s, cx| {
                s.set_theme_preset(preset);
                cx.notify();
            }),
            PaletteCommand::SetDensity(density) => self.store.update(cx, |s, cx| {
                s.set_density(density);
                cx.notify();
            }),
            PaletteCommand::SetUiScale(scale) => self.store.update(cx, |s, cx| {
                s.set_ui_scale(scale);
                cx.notify();
            }),
            PaletteCommand::SelectAllVisible => self.store.update(cx, |s, cx| {
                s.select_all_visible();
                cx.notify();
            }),
            PaletteCommand::OpenSettings => self.open_settings(window, cx),
            PaletteCommand::OpenAddAccount => self.open_setup(window, cx),
            PaletteCommand::SyncNow => self.store.update(cx, |s, cx| {
                s.sync_now();
                cx.notify();
            }),
            PaletteCommand::Undo => self.store.update(cx, |s, cx| {
                s.undo_last();
                cx.notify();
            }),
            PaletteCommand::ToggleShortcuts => {
                self.overlay = Some(ActiveOverlay::Shortcuts);
                cx.notify();
            }
        }
    }

    // Action handlers
    fn on_next_thread(&mut self, _: &NextThread, _: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            return;
        }
        self.store.update(cx, |s, cx| {
            s.move_selection(1);
            cx.notify();
        });
        self.thread_list
            .update(cx, |list, cx| list.scroll_selected_into_view(cx));
    }

    fn on_prev_thread(&mut self, _: &PrevThread, _: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            return;
        }
        self.store.update(cx, |s, cx| {
            s.move_selection(-1);
            cx.notify();
        });
        self.thread_list
            .update(cx, |list, cx| list.scroll_selected_into_view(cx));
    }

    fn can_screen_selected(&self, cx: &Context<Self>) -> bool {
        let store = self.store.read(cx);
        let Some(selected_id) = store.selected_thread_id() else {
            return false;
        };
        if store.active_split() == SplitKind::Screener {
            return true;
        }
        store
            .visible_threads()
            .iter()
            .find(|t| t.id == selected_id)
            .is_some_and(|t| t.split == SplitKind::Screener)
    }

    fn run_screener_decision(&mut self, allow: bool, cx: &mut Context<Self>) {
        if self.overlay.is_some() || self.subscriptions_view.is_some() {
            return;
        }
        if self.can_screen_selected(cx) {
            self.store.update(cx, |s, cx| {
                s.screener_decision(allow);
                cx.notify();
            });
        }
    }

    fn on_open_thread(&mut self, _: &OpenThread, _: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            return;
        }
        if self.store.read(cx).prefs().layout == LayoutMode::Full
            && self.store.read(cx).selected_thread_id().is_some()
        {
            self.full_showing_reader = true;
            cx.notify();
        }
    }

    fn on_back_to_list(&mut self, _: &BackToList, _: &mut Window, cx: &mut Context<Self>) {
        if self.full_showing_reader {
            self.full_showing_reader = false;
            cx.notify();
        }
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        } else if self.store.read(cx).checked_count() > 0 {
            self.store.update(cx, |s, cx| {
                s.clear_checked();
                cx.notify();
            });
        } else if self.subscriptions_view.is_some() || self.files_view.is_some() {
            self.subscriptions_view = None;
            self.files_view = None;
            self.nav_rail.update(cx, |rail, cx| {
                rail.set_subscriptions_active(false, cx);
                rail.set_files_active(false, cx);
            });
            cx.notify();
        } else if self.full_showing_reader {
            self.full_showing_reader = false;
            cx.notify();
        }
    }

    fn render_shortcuts_overlay(
        &self,
        tokens: &S2Tokens,
        reduced: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let ws = cx.entity();
        let pairs: [(&str, &str); 16] = [
            ("Next / Previous thread", "J / K"),
            ("Open / Back to list", "Enter / Esc"),
            ("Archive (auto-advance)", "E"),
            ("Move to Trash", "#"),
            ("Pin / Set aside to top", "P"),
            ("Star / Unstar", "S"),
            ("Mark Read / Unread", "U"),
            ("Screener: Allow / Block sender", "Y / N"),
            ("Compose", "C"),
            ("Reply / Reply All / Forward", "R / A / F"),
            ("Search mail", "/"),
            ("Cycle layout", "F8"),
            ("Cycle reader mode", "V"),
            ("Toggle left rail", "Ctrl+B"),
            ("Command palette", "Ctrl+K"),
            ("Undo last action", "Z"),
        ];

        let mut rows = div().w_full().flex().flex_col().gap(px(SP_6));
        for (desc, keys) in pairs {
            rows = rows.child(
                div()
                    .w_full()
                    .px(px(SP_8))
                    .py(px(4.0))
                    .rounded(px(RADIUS_MD))
                    .bg(tokens.surface(SurfaceLayer::Layer1))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TYPE_DETAIL))
                            .text_color(tokens.text_secondary)
                            .child(desc),
                    )
                    .child(kbd_hint(tokens, keys)),
            );
        }

        let card = container_card(tokens, SurfaceLayer::Elevated)
            .id("shortcuts-dialog")
            .w(px(440.0))
            .p_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .h(px(46.0))
                    .px(px(SP_16))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TYPE_TITLE_M))
                            .font_weight(WEIGHT_BOLD)
                            .text_color(tokens.text_primary)
                            .child("Keyboard Shortcuts"),
                    )
                    .child(action_btn(
                        "shortcuts-close",
                        tokens,
                        ButtonTone::Quiet,
                        Some(icons::close()),
                        None,
                        Some("Esc"),
                        false,
                        move |window, cx| {
                            ws.update(cx, |this, cx| this.close_overlay(window, cx));
                        },
                    )),
            )
            .child(hairline_h(tokens))
            .child(div().p(px(SP_12)).child(rows));

        div()
            .id("shortcuts-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(tokens.active_bg)
            .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx)))
            .child(motion::reveal_modal(card, "shortcuts-modal-reveal", reduced))
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let prefs = store.prefs().clone();
        let undo_banner = store.undo_banner().cloned();
        let tokens = S2Tokens::from_prefs(window, &prefs);
        let reduced = motion::prefers_reduced(prefs.reduced_motion, cx);
        tokens.sync_gpui_theme(window, cx);

        let content_pane: gpui_kit::AnyElement = if let Some(subs) = &self.subscriptions_view {
            div()
                .size_full()
                .child(subs.clone())
                .into_any_element()
        } else if let Some(fv) = &self.files_view {
            div().size_full().child(fv.clone()).into_any_element()
        } else {
            match prefs.layout {
                LayoutMode::Full => {
                    if self.full_showing_reader {
                        div()
                            .size_full()
                            .child(self.thread_reader.clone())
                            .into_any_element()
                    } else {
                        div()
                            .size_full()
                            .child(self.thread_list.clone())
                            .into_any_element()
                    }
                }
                LayoutMode::Right => h_resizable("workspace-right-split")
                    .with_state(&self.right_split_state)
                    .child(
                        resizable_panel()
                            .size(px(LIST_PANE_WIDTH_PX))
                            .size_range(px(LIST_PANE_MIN_WIDTH_PX)..px(LIST_PANE_MAX_WIDTH_PX))
                            .fixed()
                            .flex_none()
                            .child(self.thread_list.clone()),
                    )
                    .child(
                        resizable_panel()
                            .size_range(px(360.0)..Pixels::MAX)
                            .child(self.thread_reader.clone()),
                    )
                    .into_any_element(),
                LayoutMode::Below => v_resizable("workspace-below-split")
                    .with_state(&self.below_split_state)
                    .child(
                        resizable_panel()
                            .size(px(LIST_PANE_HEIGHT_BELOW_PX))
                            .size_range(
                                px(LIST_PANE_MIN_HEIGHT_BELOW_PX)
                                    ..px(LIST_PANE_MAX_HEIGHT_BELOW_PX),
                            )
                            .fixed()
                            .flex_none()
                            .child(self.thread_list.clone()),
                    )
                    .child(
                        resizable_panel()
                            .size_range(px(220.0)..Pixels::MAX)
                            .child(self.thread_reader.clone()),
                    )
                    .into_any_element(),
            }
        };

        let main_shell: gpui_kit::AnyElement = if prefs.nav_collapsed {
            h_resizable("workspace-nav-collapsed")
                .child(
                    resizable_panel()
                        .size(px(NAV_RAIL_COLLAPSED_PX))
                        .size_range(px(NAV_RAIL_COLLAPSED_PX)..px(NAV_RAIL_COLLAPSED_PX))
                        .fixed()
                        .flex_none()
                        .child(self.nav_rail.clone()),
                )
                .child(resizable_panel().child(content_pane))
                .into_any_element()
        } else {
            h_resizable("workspace-nav-split")
                .with_state(&self.nav_split_state)
                .child(
                    resizable_panel()
                        .size(px(NAV_RAIL_DEFAULT_PX))
                        .size_range(px(NAV_RAIL_MIN_PX)..px(NAV_RAIL_MAX_PX))
                        .fixed()
                        .flex_none()
                        .child(self.nav_rail.clone()),
                )
                .child(resizable_panel().child(content_pane))
                .into_any_element()
        };

        let overlay_el: Option<gpui_kit::AnyElement> = match &self.overlay {
            Some(ActiveOverlay::Palette(p)) => Some(p.clone().into_any_element()),
            Some(ActiveOverlay::Composer(c)) => Some(c.clone().into_any_element()),
            Some(ActiveOverlay::Settings(s)) => Some(s.clone().into_any_element()),
            Some(ActiveOverlay::Setup(s)) => Some(s.clone().into_any_element()),
            Some(ActiveOverlay::Shortcuts) => Some(
                self.render_shortcuts_overlay(&tokens, reduced, cx)
                    .into_any_element(),
            ),
            None => None,
        };

        let store_undo = self.store.clone();
        let store_dismiss = self.store.clone();

        surface(&tokens, SurfaceLayer::Base)
            .id("megamail-workspace")
            .key_context("Workspace")
            .size_full()
            .relative()
            .flex()
            .flex_row()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_next_thread))
            .on_action(cx.listener(Self::on_prev_thread))
            .on_action(cx.listener(Self::on_open_thread))
            .on_action(cx.listener(Self::on_back_to_list))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(|this, _: &Archive, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        if s.checked_count() > 0 {
                            s.bulk_archive_checked();
                        } else {
                            s.archive_selected();
                        }
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &Trash, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        if s.checked_count() > 0 {
                            s.bulk_trash_checked();
                        } else {
                            s.trash_selected();
                        }
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        s.select_all_visible();
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleStar, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        s.toggle_star_selected();
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &TogglePin, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        s.toggle_pin_selected();
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleRead, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        s.toggle_read_selected();
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &Compose, window, cx| {
                if this.overlay.is_none() {
                    this.open_composer(None, false, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Reply, window, cx| {
                if this.overlay.is_none() {
                    let m = this.latest_message(cx);
                    this.open_composer(m.as_ref(), false, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ReplyAll, window, cx| {
                if this.overlay.is_none() {
                    let m = this.latest_message(cx);
                    this.open_composer(m.as_ref(), true, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Forward, window, cx| {
                if this.overlay.is_none() {
                    let m = this.latest_message(cx);
                    this.open_composer(m.as_ref(), false, true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ScreenerAllow, _, cx| {
                this.run_screener_decision(true, cx);
            }))
            .on_action(cx.listener(|this, _: &ScreenerBlock, _, cx| {
                this.run_screener_decision(false, cx);
            }))
            .on_action(cx.listener(|this, _: &CycleLayout, _, cx| {
                this.store.update(cx, |s, cx| {
                    s.cycle_layout();
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &CycleReaderMode, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        s.cycle_reader_mode();
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleNav, _, cx| {
                this.store.update(cx, |s, cx| {
                    s.toggle_nav_collapsed();
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                if matches!(this.overlay, Some(ActiveOverlay::Palette(_))) {
                    this.close_overlay(window, cx);
                } else {
                    this.open_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                if this.overlay.is_none() {
                    this.thread_list
                        .update(cx, |list, cx| list.focus_search(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &Unsubscribe, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        let _ = s.unsubscribe_selected();
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                if this.overlay.is_none() {
                    this.store.update(cx, |s, cx| {
                        s.undo_last();
                        cx.notify();
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleShortcuts, window, cx| {
                if matches!(this.overlay, Some(ActiveOverlay::Shortcuts)) {
                    this.close_overlay(window, cx);
                } else {
                    this.overlay = Some(ActiveOverlay::Shortcuts);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &SyncNow, _, cx| {
                this.store.update(cx, |s, cx| {
                    s.sync_now();
                    cx.notify();
                });
            }))
            // Resizable shell: Left navigation rail (`Layer1`) + Main workspace (`Layer2`)
            .child(main_shell)
            // Bottom-left deferred Undo Toast (`Elevated`) with GPU toast slide-in
            .when_some(undo_banner, |el, banner| {
                let label = format!("{} ({}s)", banner.label, banner.seconds_left);
                let toast_id = ("undo-toast", banner.id);
                el.child(
                    deferred(
                        div()
                            .absolute()
                            .left(px(SP_16))
                            .bottom(px(SP_16))
                            .child(motion::reveal_toast(
                                undo_toast(
                                    &tokens,
                                    &label,
                                    move |_, cx| {
                                        store_undo.update(cx, |s, cx| {
                                            s.undo_last();
                                            cx.notify();
                                        });
                                    },
                                    move |_, cx| {
                                        store_dismiss.update(cx, |s, cx| {
                                            s.dismiss_undo();
                                            cx.notify();
                                        });
                                    },
                                ),
                                toast_id,
                                reduced,
                            )),
                    )
                    .with_priority(1),
                )
            })
            // Active Elevated modal / palette overlay
            .when_some(overlay_el, |el, ov| el.child(ov))
    }
}
