//! Spectrum 2 collapsible left navigation rail (`Layer1`).

use gpui_kit::component::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::store::{FolderKind, MailStore};
use crate::ui::atoms::{action_btn, hairline_h, nav_item, section_header, surface};
use crate::ui::icons;
use crate::ui::tokens::{
    ButtonTone, RADIUS_PILL, S2Tokens, SP_4, SP_6, SP_8, SP_12, SurfaceLayer, TYPE_BODY_S,
    TYPE_DETAIL, TYPE_TITLE_M, WEIGHT_BOLD, WEIGHT_MEDIUM,
};

/// Events emitted from the navigation rail to [`WorkspaceView`].
#[derive(Clone, Debug)]
pub enum NavEvent {
    Compose,
    FolderSelected,
    OpenSubscriptions,
    OpenSettings,
    OpenAddAccount,
}

const RAIL_EXPANDED_PX: f32 = 220.0;
const RAIL_COLLAPSED_PX: f32 = 56.0;

pub struct NavRailView {
    store: Entity<MailStore>,
    subscriptions_active: bool,
    _obs: Subscription,
}

impl EventEmitter<NavEvent> for NavRailView {}

impl NavRailView {
    pub fn new(store: Entity<MailStore>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            subscriptions_active: false,
            _obs: obs,
        }
    }

    pub fn set_subscriptions_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.subscriptions_active != active {
            self.subscriptions_active = active;
            cx.notify();
        }
    }
}

fn folder_icon(kind: &FolderKind) -> IconName {
    match kind {
        FolderKind::Inbox => icons::inbox(),
        FolderKind::Starred => icons::star(),
        FolderKind::Snoozed => icons::clock(),
        FolderKind::Sent => icons::send(),
        FolderKind::Drafts => icons::file_text(),
        FolderKind::Archive => icons::archive(),
        FolderKind::Spam => icons::shield_alert(),
        FolderKind::Trash => icons::trash(),
        FolderKind::Custom(_) => icons::folder(),
    }
}

impl Render for NavRailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let prefs = store.prefs().clone();
        let collapsed = prefs.nav_collapsed;
        let tokens = S2Tokens::from_window(window, prefs.dark_mode);
        let accounts = store.accounts().to_vec();
        let active_account = store.active_account_id().map(str::to_owned);
        let folders = store.folders().to_vec();
        let active_folder = store.active_folder().clone();
        let sub_count = store
            .subscriptions()
            .iter()
            .filter(|s| !s.unsubscribed)
            .count();
        let is_demo = store.is_demo();

        let store_handle = self.store.clone();
        let rail = cx.entity();
        let width = if collapsed {
            RAIL_COLLAPSED_PX
        } else {
            RAIL_EXPANDED_PX
        };

        // Top header: brand mark + collapse toggle
        let header = div()
            .w_full()
            .h(px(44.0))
            .px(px(if collapsed { SP_8 } else { SP_12 }))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .when(!collapsed, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(SP_6))
                        .child(icons::icon(icons::mail(), 16.0, tokens.text_primary))
                        .child(
                            div()
                                .text_size(px(TYPE_TITLE_M))
                                .font_weight(WEIGHT_BOLD)
                                .text_color(tokens.text_primary)
                                .child("MegaMail"),
                        )
                        .when(is_demo, |b| {
                            b.child(
                                div()
                                    .px(px(SP_6))
                                    .py(px(1.0))
                                    .rounded(px(RADIUS_PILL))
                                    .bg(tokens.gray_100)
                                    .text_size(px(TYPE_DETAIL))
                                    .text_color(tokens.text_muted)
                                    .child("Demo"),
                            )
                        }),
                )
            })
            .child({
                let sh = store_handle.clone();
                action_btn(
                    "nav-collapse-toggle",
                    &tokens,
                    ButtonTone::Quiet,
                    Some(if collapsed {
                        icons::panel_left_open()
                    } else {
                        icons::panel_left_close()
                    }),
                    None,
                    None,
                    false,
                    move |_, cx| {
                        sh.update(cx, |s, cx| {
                            s.toggle_nav_collapsed();
                            cx.notify();
                        });
                    },
                )
            });

        // Primary Compose CTA (Rule of One Attention: sole Accent button in main chrome)
        let compose_row = div()
            .w_full()
            .px(px(if collapsed { SP_8 } else { SP_12 }))
            .pb(px(SP_8))
            .child({
                let r = rail.clone();
                let btn = action_btn(
                    "nav-compose-cta",
                    &tokens,
                    ButtonTone::Accent,
                    Some(icons::compose()),
                    if collapsed { None } else { Some("Compose") },
                    if collapsed { None } else { Some("C") },
                    false,
                    move |_, cx| {
                        r.update(cx, |_, cx| cx.emit(NavEvent::Compose));
                    },
                );
                btn.w_full().h(px(34.0))
            });

        // Account switcher pills (expanded only)
        let account_pills = if !collapsed && !accounts.is_empty() {
            let mut pills = div()
                .w_full()
                .px(px(SP_12))
                .pb(px(SP_8))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(SP_4));

            // "All" pill
            let all_selected = active_account.is_none();
            let sh_all = store_handle.clone();
            pills = pills.child(account_pill(
                "acct-all",
                &tokens,
                "All",
                all_selected,
                move |cx| {
                    sh_all.update(cx, |s, cx| {
                        s.select_account(None);
                        cx.notify();
                    });
                },
            ));

            for (idx, acct) in accounts.iter().enumerate() {
                let id = acct.id.clone();
                let selected = active_account.as_deref() == Some(acct.id.as_str());
                let sh_a = store_handle.clone();
                let pill_label = if acct.unread > 0 {
                    format!("{} · {}", acct.label, acct.unread)
                } else {
                    acct.label.clone()
                };
                pills = pills.child(account_pill(
                    ("acct-pill", idx),
                    &tokens,
                    &pill_label,
                    selected,
                    move |cx| {
                        sh_a.update(cx, |s, cx| {
                            s.select_account(Some(id.clone()));
                            cx.notify();
                        });
                    },
                ));
            }
            Some(pills)
        } else {
            None
        };

        // Core folders list
        let mut folder_col = div()
            .id("nav-folders-scroll")
            .w_full()
            .flex_1()
            .overflow_y_scroll()
            .px(px(SP_8))
            .flex()
            .flex_col()
            .gap(px(2.0));

        if !collapsed {
            folder_col = folder_col.child(section_header(&tokens, "Mailboxes"));
        }

        for (idx, folder) in folders.iter().enumerate() {
            let kind = folder.kind.clone();
            let selected = !self.subscriptions_active && active_folder == kind;
            let sh_f = store_handle.clone();
            let r_f = rail.clone();
            folder_col = folder_col.child(nav_item(
                ("nav-folder", idx),
                &tokens,
                folder_icon(&kind),
                &folder.name,
                folder.unread,
                selected,
                collapsed,
                move |_, cx| {
                    sh_f.update(cx, |s, cx| {
                        s.select_folder(kind.clone());
                        cx.notify();
                    });
                    r_f.update(cx, |this, cx| {
                        this.subscriptions_active = false;
                        cx.emit(NavEvent::FolderSelected);
                    });
                },
            ));
        }

        // Tools section: Mass Unsubscriber (Subscriptions)
        folder_col = folder_col.child(div().py(px(SP_6)).child(hairline_h(&tokens)));
        if !collapsed {
            folder_col = folder_col.child(section_header(&tokens, "Manage"));
        }
        {
            let r_s = rail.clone();
            folder_col = folder_col.child(nav_item(
                "nav-subscriptions",
                &tokens,
                icons::bell(),
                "Subscriptions",
                sub_count,
                self.subscriptions_active,
                collapsed,
                move |_, cx| {
                    r_s.update(cx, |this, cx| {
                        this.subscriptions_active = true;
                        cx.emit(NavEvent::OpenSubscriptions);
                        cx.notify();
                    });
                },
            ));
        }

        // Bottom utility strip: Add Account + Settings
        let footer = div()
            .w_full()
            .p(px(SP_8))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child({
                let r_a = rail.clone();
                nav_item(
                    "nav-add-account",
                    &tokens,
                    icons::user(),
                    "Add Account",
                    0,
                    false,
                    collapsed,
                    move |_, cx| {
                        r_a.update(cx, |_, cx| cx.emit(NavEvent::OpenAddAccount));
                    },
                )
            })
            .child({
                let r_set = rail.clone();
                nav_item(
                    "nav-settings",
                    &tokens,
                    icons::settings(),
                    "Settings",
                    0,
                    false,
                    collapsed,
                    move |_, cx| {
                        r_set.update(cx, |_, cx| cx.emit(NavEvent::OpenSettings));
                    },
                )
            });

        surface(&tokens, SurfaceLayer::Layer1)
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(header)
            .child(compose_row)
            .when_some(account_pills, |el, pills| el.child(pills))
            .child(hairline_h(&tokens))
            .child(folder_col)
            .child(hairline_h(&tokens))
            .child(footer)
    }
}

fn account_pill(
    id: impl Into<gpui_kit::ElementId>,
    tokens: &S2Tokens,
    label: &str,
    selected: bool,
    on_click: impl Fn(&mut gpui_kit::App) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let hover_bg = tokens.hover_bg;
    div()
        .id(id)
        .h(px(24.0))
        .px(px(SP_8))
        .rounded(px(RADIUS_PILL))
        .border_1()
        .border_color(if selected {
            tokens.border_strong
        } else {
            tokens.border
        })
        .bg(if selected {
            tokens.selected_bg
        } else {
            tokens.surface(SurfaceLayer::Layer2)
        })
        .text_color(if selected {
            tokens.selected_fg
        } else {
            tokens.text_secondary
        })
        .text_size(px(TYPE_BODY_S))
        .font_weight(if selected { WEIGHT_BOLD } else { WEIGHT_MEDIUM })
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(move |_, _, cx| on_click(cx))
        .child(label.to_owned())
}
