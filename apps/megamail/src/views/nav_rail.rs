//! Spectrum 2 collapsible left navigation rail (`Layer1`) with idiomatic GPUI Kit
//! Account Switcher dropdown and tooltip-enabled controls.

use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{IconName, Selectable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::store::{FolderKind, MailStore};
use crate::ui::atoms::{hairline_h, kit_btn, nav_item, pill_tag, row_bond, section_header, surface};
use crate::ui::icons;
use crate::ui::tokens::{
    ButtonTone, S2Tokens, SP_6, SP_8, SurfaceLayer, TYPE_TITLE_M, WEIGHT_BOLD,
};

/// Events emitted from the navigation rail to [`WorkspaceView`].
#[derive(Clone, Debug)]
pub enum NavEvent {
    Compose,
    OpenAgentDraft(String),
    FolderSelected,
    OpenFiles,
    OpenSubscriptions,
    OpenSettings,
    OpenAddAccount,
}

pub struct NavRailView {
    store: Entity<MailStore>,
    subscriptions_active: bool,
    files_active: bool,
    labels_expanded: bool,
    _obs: Subscription,
}

impl EventEmitter<NavEvent> for NavRailView {}

impl NavRailView {
    pub fn new(store: Entity<MailStore>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            subscriptions_active: false,
            files_active: false,
            labels_expanded: false,
            _obs: obs,
        }
    }

    pub fn set_subscriptions_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.subscriptions_active != active {
            self.subscriptions_active = active;
            if active {
                self.files_active = false;
            }
            cx.notify();
        }
    }

    pub fn set_files_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.files_active != active {
            self.files_active = active;
            if active {
                self.subscriptions_active = false;
            }
            cx.notify();
        }
    }
}

fn folder_icon(kind: &FolderKind) -> IconName {
    match kind {
        FolderKind::Inbox => icons::inbox(),
        FolderKind::Important => icons::sparkles(),
        FolderKind::PaperTrail => icons::file_text(),
        FolderKind::Starred => icons::star(),
        FolderKind::Snoozed => icons::clock(),
        FolderKind::Sent => icons::send(),
        FolderKind::Drafts => icons::file_text(),
        FolderKind::AllMail => icons::folder_open(),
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
        let tokens = S2Tokens::from_prefs(window, &prefs);
        let accounts = store.accounts().to_vec();
        let active_account = store.active_account_id().map(str::to_owned);
        let folders = store.folders().to_vec();
        let active_folder = store.active_folder().clone();
        let sub_count = store
            .subscriptions()
            .iter()
            .filter(|s| !s.unsubscribed)
            .count();
        let agent_drafts: Vec<_> = store.agent_drafts().to_vec();
        let is_demo = store.is_demo();

        let store_handle = self.store.clone();
        let rail = cx.entity();

        let active_account_label = match &active_account {
            None => {
                let total_unread: usize = accounts.iter().map(|a| a.unread).sum();
                if total_unread > 0 {
                    format!("All Accounts ({total_unread})")
                } else {
                    "All Accounts".to_owned()
                }
            }
            Some(id) => accounts
                .iter()
                .find(|a| &a.id == id)
                .map(|a| {
                    if a.unread > 0 {
                        format!("{} ({})", a.label, a.unread)
                    } else {
                        a.label.clone()
                    }
                })
                .unwrap_or_else(|| "All Accounts".to_owned()),
        };

        // Top header: brand mark + collapse toggle (tighter normalized padding)
        let header = div()
            .w_full()
            .h(px(tokens.toolbar_height()))
            .px(px(if collapsed { SP_6 } else { tokens.pad_x() }))
            .flex()
            .flex_row()
            .items_center()
            .when(collapsed, |el| el.justify_center())
            .when(!collapsed, |el| el.justify_between())
            .when(!collapsed, |el| {
                el.child(
                    row_bond(&tokens)
                        .min_w_0()
                        .child(icons::icon(icons::mail(), (16.0 * tokens.scale()).round(), tokens.text_primary))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(tokens.text(TYPE_TITLE_M)))
                                .font_weight(WEIGHT_BOLD)
                                .text_color(tokens.text_primary)
                                .child("MegaMail"),
                        )
                        .when(is_demo, |b| {
                            b.child(pill_tag(&tokens, tokens.gray_100, tokens.text_muted, "Demo"))
                        }),
                )
            })
            .child({
                let sh = store_handle.clone();
                let tip = if collapsed {
                    "Expand sidebar (Ctrl+B)"
                } else {
                    "Collapse sidebar (Ctrl+B)"
                };
                kit_btn(
                    "nav-collapse-toggle",
                    ButtonTone::Quiet,
                    Some(if collapsed {
                        icons::panel_left_open()
                    } else {
                        icons::panel_left_close()
                    }),
                    None,
                    Some(tip),
                )
                .on_click(move |_, _, cx| {
                    sh.update(cx, |s, cx| {
                        s.toggle_nav_collapsed();
                        cx.notify();
                    });
                })
            });

        // Primary Compose CTA + Account Switcher grouped tightly (related action pair)
        let compose_row = div()
            .w_full()
            .px(px(if collapsed { SP_6 } else { tokens.pad_x() }))
            .pb(px(SP_6))
            .child({
                let r = rail.clone();
                kit_btn(
                    "nav-compose-cta",
                    ButtonTone::Accent,
                    Some(icons::compose()),
                    if collapsed { None } else { Some("Compose") },
                    Some("Compose new message (C)"),
                )
                .w_full()
                .h(px((32.0 * tokens.scale()).round()))
                .on_click(move |_, _, cx| {
                    r.update(cx, |_, cx| cx.emit(NavEvent::Compose));
                })
            });

        // Idiomatic Account Switcher Dropdown (expanded label button or collapsed icon button)
        let account_row = {
            let accounts_menu = accounts.clone();
            let active_menu = active_account.clone();
            let sh_menu = store_handle.clone();
            let rail_add = rail.clone();

            let trigger = if collapsed {
                kit_btn(
                    "account-picker-collapsed",
                    ButtonTone::Quiet,
                    Some(icons::user()),
                    None,
                    Some(&format!("Account: {active_account_label}")),
                )
                .w_full()
            } else {
                kit_btn(
                    "account-picker",
                    ButtonTone::Secondary,
                    Some(icons::user()),
                    Some(&active_account_label),
                    Some("Switch email account"),
                )
                .w_full()
                .dropdown_caret(true)
            };

            div()
                .w_full()
                .px(px(if collapsed { SP_6 } else { tokens.pad_x() }))
                .pb(px(SP_6))
                .child(
                    trigger
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            let sh_all = sh_menu.clone();
                            menu = menu.item(
                                PopupMenuItem::new("All Accounts")
                                    .icon(icons::inbox())
                                    .checked(active_menu.is_none())
                                    .on_click(move |_, _, cx| {
                                        sh_all.update(cx, |s, cx| {
                                            s.select_account(None);
                                            cx.notify();
                                        });
                                    }),
                            );

                            for acct in &accounts_menu {
                                let id = acct.id.clone();
                                let selected = active_menu.as_deref() == Some(acct.id.as_str());
                                let sh_a = sh_menu.clone();
                                let base_label = if acct.label.is_empty()
                                    || acct.label.eq_ignore_ascii_case(&acct.email)
                                {
                                    acct.email.clone()
                                } else {
                                    format!("{} · {}", acct.label, acct.email)
                                };
                                let item_label = if acct.unread > 0 {
                                    format!("{base_label} ({})", acct.unread)
                                } else {
                                    base_label
                                };
                                menu = menu.item(
                                    PopupMenuItem::new(item_label)
                                        .checked(selected)
                                        .on_click(move |_, _, cx| {
                                            sh_a.update(cx, |s, cx| {
                                                s.select_account(Some(id.clone()));
                                                cx.notify();
                                            });
                                        }),
                                );
                            }

                            let r_add = rail_add.clone();
                            menu.separator().item(
                                PopupMenuItem::new("Add Account…")
                                    .icon(icons::compose())
                                    .on_click(move |_, _, cx| {
                                        r_add.update(cx, |_, cx| cx.emit(NavEvent::OpenAddAccount));
                                    }),
                            )
                        }),
                )
        };

        // Core folders list (scrolls independently so Manage + Settings always fit)
        let mut folder_col = div()
            .id("nav-folders-scroll")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(SP_8))
            .flex()
            .flex_col()
            .gap(px(2.0));

        if !collapsed {
            folder_col = folder_col.child(section_header(&tokens, "Mailboxes"));
        }

        let (core_folders, custom_folders): (Vec<_>, Vec<_>) = folders
            .iter()
            .enumerate()
            .partition(|(_, f)| !matches!(f.kind, FolderKind::Custom(_)));

        let selected_any_tool = self.subscriptions_active || self.files_active;
        for (idx, folder) in core_folders {
            let kind = folder.kind.clone();
            let selected = !selected_any_tool && active_folder == kind;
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
                        this.files_active = false;
                        cx.emit(NavEvent::FolderSelected);
                    });
                },
            ));
        }

        if !custom_folders.is_empty() && !collapsed {
            let r_toggle = rail.clone();
            let labels_title = format!("Labels ({})", custom_folders.len());
            folder_col = folder_col.child(div().py(px(SP_6)).child(hairline_h(&tokens)));
            folder_col = folder_col.child(
                kit_btn(
                    "nav-labels-toggle",
                    ButtonTone::Quiet,
                    Some(if self.labels_expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    }),
                    Some(&labels_title),
                    Some("Show or hide custom labels"),
                )
                .w_full()
                .on_click(move |_, _, cx| {
                    r_toggle.update(cx, |this, cx| {
                        this.labels_expanded = !this.labels_expanded;
                        cx.notify();
                    });
                }),
            );
            if self.labels_expanded {
                for (idx, folder) in custom_folders {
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
            }
        }

        // AI Agent Review Drafts section (appears automatically when `megamail mcp` stages drafts)
        if !agent_drafts.is_empty() {
            folder_col = folder_col.child(div().py(px(SP_6)).child(hairline_h(&tokens)));
            if !collapsed {
                folder_col = folder_col.child(section_header(
                    &tokens,
                    &format!("Agent Drafts ({})", agent_drafts.len()),
                ));
            }
            for (idx, ad) in agent_drafts.iter().take(if collapsed { 1 } else { 5 }).enumerate() {
                let draft_id = ad.id.clone();
                let r_ad = rail.clone();
                let label = if !ad.subject.trim().is_empty() {
                    ad.subject.trim().to_owned()
                } else if !ad.mass_recipients.is_empty() {
                    format!("Mass send ({})", ad.mass_recipients.len())
                } else if !ad.to.trim().is_empty() {
                    format!("To {}", ad.to.trim())
                } else {
                    "Agent review draft".to_owned()
                };
                let tip = if ad.note.trim().is_empty() {
                    format!("Review AI draft: {label}")
                } else {
                    format!("{label} — {}", ad.note.trim())
                };
                folder_col = folder_col.child(
                    kit_btn(
                        ("nav-agent-draft", idx),
                        ButtonTone::Secondary,
                        Some(icons::sparkles()),
                        if collapsed { None } else { Some(&label) },
                        Some(&tip),
                    )
                    .w_full()
                    .on_click(move |_, _, cx| {
                        r_ad.update(cx, |_, cx| {
                            cx.emit(NavEvent::OpenAgentDraft(draft_id.clone()));
                        });
                    }),
                );
            }
        }

        // Tools section: Files (Attachment Gallery) + Subscriptions (Mass Unsubscriber)
        folder_col = folder_col.child(div().py(px(SP_6)).child(hairline_h(&tokens)));
        if !collapsed {
            folder_col = folder_col.child(section_header(&tokens, "Manage"));
        }
        {
            let r_files = rail.clone();
            folder_col = folder_col.child(
                kit_btn(
                    "nav-files",
                    ButtonTone::Quiet,
                    Some(icons::attachment()),
                    if collapsed { None } else { Some("Files") },
                    Some("Browse attachments across all emails"),
                )
                .w_full()
                .selected(self.files_active)
                .on_click(move |_, _, cx| {
                    r_files.update(cx, |this, cx| {
                        this.files_active = true;
                        this.subscriptions_active = false;
                        cx.emit(NavEvent::OpenFiles);
                        cx.notify();
                    });
                }),
            );
        }
        {
            let r_s = rail.clone();
            let subs_label = if sub_count > 0 {
                format!("Subscriptions ({sub_count})")
            } else {
                "Subscriptions".to_owned()
            };
            folder_col = folder_col.child(
                kit_btn(
                    "nav-subscriptions",
                    ButtonTone::Quiet,
                    Some(icons::bell()),
                    if collapsed { None } else { Some(&subs_label) },
                    Some("Manage newsletter subscriptions"),
                )
                .w_full()
                .selected(self.subscriptions_active)
                .on_click(move |_, _, cx| {
                    r_s.update(cx, |this, cx| {
                        this.subscriptions_active = true;
                        this.files_active = false;
                        cx.emit(NavEvent::OpenSubscriptions);
                        cx.notify();
                    });
                }),
            );
        }

        // Bottom utility strip: Settings via idiomatic GPUI Kit Button with tooltip
        let footer = div()
            .w_full()
            .p(px(SP_8))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child({
                let r_set = rail.clone();
                kit_btn(
                    "nav-settings",
                    ButtonTone::Quiet,
                    Some(icons::settings()),
                    if collapsed { None } else { Some("Settings") },
                    Some("Settings (Ctrl+,)"),
                )
                .w_full()
                .on_click(move |_, _, cx| {
                    r_set.update(cx, |_, cx| cx.emit(NavEvent::OpenSettings));
                })
            });

        surface(&tokens, SurfaceLayer::Layer1)
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(compose_row)
            .child(account_row)
            .child(hairline_h(&tokens))
            .child(folder_col)
            .child(hairline_h(&tokens))
            .child(footer)
    }
}
