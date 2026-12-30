//! Support workspace (`Layer2`): case list, case detail and history, suggested reply.
//!
//! Read-only over [`crate::store::support`]. Nothing here sends or changes mail: a suggested
//! reply can only be copied, and linked email opens without being marked read.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Div, Entity, EventEmitter, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};

use crate::store::MailStore;
use crate::store::support::{
    self, CaseFilter, CaseStatus, FileStamp, Refresh, SupportCase, SupportWorkspace, format_time,
    mail_source,
};
use crate::ui::atoms::{
    container_card, empty_state, hairline_h, kit_btn, pill_tag, row_bond, row_peer, section_header,
    surface,
};
use crate::ui::icons;
use crate::ui::tokens::{
    ButtonTone, S2Tokens, SP_2, SP_8, SP_12, SP_16, SP_24, SurfaceLayer, TYPE_BODY, TYPE_BODY_S,
    TYPE_DETAIL, TYPE_HEADING, TYPE_TITLE_S, WEIGHT_BOLD, WEIGHT_MEDIUM,
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(2);
const PAGE_SIZE: usize = 60;
const LIST_WIDTH_PX: f32 = 340.0;

/// Latest contents of the optional workspace file, refreshed on a background thread.
#[derive(Default)]
pub struct SupportState {
    present: bool,
    stamp: Option<FileStamp>,
    workspace: Option<Arc<SupportWorkspace>>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl SupportState {
    /// Demo mode never reads the real workspace.
    pub fn new(demo: bool, cx: &mut Context<Self>) -> Self {
        let Some(dir) = support::default_dir().filter(|_| !demo) else {
            return Self::default();
        };
        let task = cx.spawn(async move |weak, cx| {
            loop {
                let Ok(stamp) = weak.update(cx, |this, _| this.stamp) else {
                    return;
                };
                let dir = dir.clone();
                let next = cx
                    .background_executor()
                    .spawn(async move { support::refresh(&dir, stamp) })
                    .await;
                let alive = weak.update(cx, |this, cx| {
                    if this.apply(next) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(REFRESH_INTERVAL).await;
            }
        });
        Self {
            _task: Some(task),
            ..Self::default()
        }
    }

    /// Returns whether anything visible changed. A bad file keeps the last good cases.
    fn apply(&mut self, next: Refresh) -> bool {
        match next {
            Refresh::Unchanged => false,
            Refresh::Missing => {
                let changed = self.present;
                (self.present, self.stamp) = (false, None);
                (self.workspace, self.error) = (None, None);
                changed
            }
            Refresh::Loaded(stamp, result) => {
                (self.present, self.stamp) = (true, Some(stamp));
                match result {
                    Ok(workspace) => {
                        self.workspace = Some(workspace);
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
                true
            }
        }
    }

    pub fn is_present(&self) -> bool {
        self.present
    }

    pub fn needs_you(&self) -> usize {
        self.workspace
            .as_ref()
            .map_or(0, |w| w.count(CaseFilter::NeedsYou, None))
    }
}

#[derive(Clone, Debug)]
pub enum SupportEvent {
    OpenMail { account_id: u32, uid: u32 },
}

pub struct SupportView {
    store: Entity<MailStore>,
    state: Entity<SupportState>,
    filter: CaseFilter,
    product: Option<String>,
    page_size: usize,
    selected: Option<String>,
    /// Narrow windows show the list or the case, not both.
    showing_detail: bool,
    /// The exact reply last copied, so the button never claims a newer draft was copied.
    copied: Option<String>,
    notice: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SupportEvent> for SupportView {}

fn status_colors(tokens: &S2Tokens, status: CaseStatus) -> (Hsla, Hsla) {
    use CaseStatus as S;
    match status {
        S::Regression => (tokens.negative_soft, tokens.negative),
        S::New | S::NeedsReply => (tokens.notice_soft, tokens.notice),
        S::ReadyToFollowUp => (tokens.positive_soft, tokens.positive),
        S::Investigating | S::Waiting | S::FixedUnshipped | S::Resolved => {
            (tokens.gray_100, tokens.text_secondary)
        }
    }
}

fn body_text(tokens: &S2Tokens, text: &str) -> Div {
    div()
        .w_full()
        .min_w_0()
        .text_size(px(tokens.text(TYPE_BODY)))
        .text_color(tokens.text_primary)
        .child(text.to_owned())
}

fn detail_text(tokens: &S2Tokens, text: impl Into<gpui_kit::SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(tokens.text(TYPE_DETAIL)))
        .text_color(tokens.text_muted)
        .child(text.into())
}

fn banner(tokens: &S2Tokens, text: impl Into<gpui_kit::SharedString>) -> Div {
    div()
        .w_full()
        .px(px(SP_16))
        .py(px(SP_8))
        .bg(tokens.notice_soft)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SP_8))
        .child(icons::icon(IconName::TriangleAlert, 14.0, tokens.notice))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(tokens.text(TYPE_BODY_S)))
                .text_color(tokens.text_primary)
                .child(text.into()),
        )
}

impl SupportView {
    pub fn new(
        store: Entity<MailStore>,
        state: Entity<SupportState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut prefs = store.read(cx).prefs_version();
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&store, move |_, store, cx| {
                let next = store.read(cx).prefs_version();
                if prefs != next {
                    prefs = next;
                    cx.notify();
                }
            }),
        ];
        Self {
            store,
            state,
            filter: CaseFilter::Open,
            product: None,
            page_size: PAGE_SIZE,
            selected: None,
            showing_detail: false,
            copied: None,
            notice: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_notice(&mut self, notice: Option<&'static str>, cx: &mut Context<Self>) {
        self.notice = notice;
        cx.notify();
    }

    /// Step back from the case to the list in a narrow window.
    pub fn back_to_list(&mut self, cx: &mut Context<Self>) -> bool {
        let was = std::mem::take(&mut self.showing_detail);
        if was {
            cx.notify();
        }
        was
    }

    fn set_filter(&mut self, filter: CaseFilter, product: Option<String>, cx: &mut Context<Self>) {
        self.filter = filter;
        self.product = product;
        self.page_size = PAGE_SIZE;
        self.selected = None;
        self.notice = None;
        cx.notify();
    }

    fn render_filters(
        &self,
        tokens: &S2Tokens,
        workspace: &SupportWorkspace,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut strip = div()
            .w_full()
            .px(px(SP_12))
            .py(px(SP_8))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(tokens.gap_bond()));
        for (idx, filter) in CaseFilter::ALL.into_iter().enumerate() {
            let label = format!(
                "{} {}",
                filter.label(),
                workspace.count(filter, self.product.as_deref())
            );
            strip = strip.child(
                kit_btn(
                    ("support-filter", idx),
                    if self.filter == filter {
                        ButtonTone::Primary
                    } else {
                        ButtonTone::Quiet
                    },
                    None,
                    Some(&label),
                    None,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let product = this.product.clone();
                    this.set_filter(filter, product, cx);
                })),
            );
        }
        let products = workspace.products();
        if products.len() > 1 || self.product.is_some() {
            let view = cx.entity();
            strip = strip.child(
                kit_btn(
                    "support-product",
                    ButtonTone::Quiet,
                    Some(IconName::ListFilter),
                    Some(self.product.as_deref().unwrap_or("All products")),
                    Some("Filter by product"),
                )
                .dropdown_menu(move |mut menu, _, _| {
                    let options = std::iter::once(None).chain(products.iter().cloned().map(Some));
                    for product in options {
                        let view = view.clone();
                        let label = product.clone().unwrap_or_else(|| "All products".into());
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                this.set_filter(this.filter, product.clone(), cx)
                            });
                        }));
                    }
                    menu
                }),
            );
        }
        strip
    }

    fn render_row(
        &self,
        tokens: &S2Tokens,
        idx: usize,
        case: &SupportCase,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = case.id.clone();
        let hover = tokens.hover_bg;
        let (bg, fg) = status_colors(tokens, case.status);
        let title = if case.title.is_empty() {
            &case.id
        } else {
            &case.title
        };
        div()
            .id(("support-case", idx))
            .w_full()
            .px(px(SP_12))
            .py(px(SP_8))
            .rounded(px(tokens.radius_md()))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(tokens.gap_bond()))
            .when(selected, |el| el.bg(tokens.selected_bg))
            .when(!selected, |el| el.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(id.clone());
                this.showing_detail = true;
                this.notice = None;
                cx.notify();
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(px(tokens.text(TYPE_TITLE_S)))
                    .font_weight(WEIGHT_MEDIUM)
                    .text_color(if selected {
                        tokens.selected_fg
                    } else {
                        tokens.text_primary
                    })
                    .child(title.clone()),
            )
            .child(
                row_peer(tokens)
                    .w_full()
                    .min_w_0()
                    .child(pill_tag(tokens, bg, fg, case.status.label()))
                    .child(
                        detail_text(
                            tokens,
                            [case.id.as_str(), case.product.as_str()]
                                .into_iter()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" · "),
                        )
                        .flex_1()
                        .truncate(),
                    ),
            )
            .into_any_element()
    }

    fn render_sources(&self, tokens: &S2Tokens, case: &SupportCase, cx: &mut Context<Self>) -> Div {
        let mut row = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(tokens.gap_peer()));
        for (idx, source) in case.sources.iter().enumerate() {
            row = match mail_source(source) {
                Some((account_id, uid)) => row.child(
                    kit_btn(
                        ("support-mail", idx),
                        ButtonTone::Secondary,
                        Some(IconName::Mail),
                        Some(&format!("Open email {uid}")),
                        Some("Opens without marking it read"),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(SupportEvent::OpenMail { account_id, uid });
                    })),
                ),
                None => row.child(pill_tag(
                    tokens,
                    tokens.gray_100,
                    tokens.text_secondary,
                    source.clone(),
                )),
            };
        }
        row
    }

    fn render_reply(&self, tokens: &S2Tokens, draft: &str, cx: &mut Context<Self>) -> Div {
        let copied = self.copied.as_deref() == Some(draft);
        let text = draft.to_owned();
        container_card(tokens, SurfaceLayer::Layer1)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SP_12))
            .child(body_text(tokens, draft))
            .child(
                row_peer(tokens)
                    .justify_between()
                    .flex_wrap()
                    .child(detail_text(
                        tokens,
                        "Review before you use it. Nothing is sent from here.",
                    ))
                    .child(
                        kit_btn(
                            "support-copy-reply",
                            ButtonTone::Primary,
                            Some(if copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            }),
                            Some(if copied { "Copied" } else { "Copy reply" }),
                            None,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            this.copied = Some(text.clone());
                            cx.notify();
                        })),
                    ),
            )
    }

    fn render_detail(
        &self,
        tokens: &S2Tokens,
        case: &SupportCase,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (bg, fg) = status_colors(tokens, case.status);
        let section = |title: &str| {
            div()
                .w_full()
                .pt(px(SP_12))
                .child(section_header(tokens, title).px(px(0.0)))
        };
        let mut page = div()
            .w_full()
            .max_w(px(tokens.reader_max_w()))
            .p(px(SP_24))
            .flex()
            .flex_col()
            .gap(px(SP_8))
            .child(
                row_peer(tokens)
                    .flex_wrap()
                    .child(pill_tag(tokens, bg, fg, case.status.label()))
                    .child(detail_text(tokens, case.id.clone()))
                    .when(!case.product.is_empty(), |el| {
                        el.child(detail_text(tokens, case.product.clone()))
                    })
                    .child(detail_text(
                        tokens,
                        format!("Updated {}", format_time(&case.updated_at)),
                    )),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(tokens.text(TYPE_HEADING)))
                    .font_weight(WEIGHT_BOLD)
                    .text_color(tokens.text_primary)
                    .child(case.title.clone()),
            );
        if !case.summary.is_empty() {
            page = page.child(body_text(tokens, &case.summary));
        }
        if !case.sources.is_empty() {
            page = page
                .child(section("Sources"))
                .child(self.render_sources(tokens, case, cx));
        }
        if !case.draft.is_empty() {
            page = page
                .child(section("Suggested reply"))
                .child(self.render_reply(tokens, &case.draft, cx));
        }
        if !case.timeline.is_empty() {
            page = page.child(section("History"));
            for entry in &case.timeline {
                page = page.child(
                    div()
                        .w_full()
                        .pl(px(SP_12))
                        .pb(px(SP_8))
                        .border_l_1()
                        .border_color(tokens.border_strong)
                        .flex()
                        .flex_col()
                        .gap(px(SP_2))
                        .child(detail_text(tokens, format_time(&entry.at)))
                        .child(body_text(tokens, &entry.text)),
                );
            }
        }

        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .when(narrow, |el| {
                el.child(
                    div().flex().px(px(SP_12)).py(px(SP_8)).child(
                        kit_btn(
                            "support-back-list",
                            ButtonTone::Quiet,
                            Some(IconName::ArrowLeft),
                            Some("All cases"),
                            None,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.back_to_list(cx);
                        })),
                    ),
                )
                .child(hairline_h(tokens))
            })
            .child(
                div()
                    // A new id per case starts each one at the top.
                    .id(gpui_kit::SharedString::from(format!(
                        "support-detail-{}",
                        case.id
                    )))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(page),
            )
    }
}

impl Render for SupportView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = S2Tokens::from_prefs(window, self.store.read(cx).prefs());
        let narrow = f32::from(window.viewport_size().width)
            < crate::views::workspace::FULL_LAYOUT_BREAKPOINT_PX;
        let (workspace, error) = {
            let state = self.state.read(cx);
            (state.workspace.clone(), state.error.clone())
        };

        let page = surface(&tokens, SurfaceLayer::Layer2)
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .px(px(SP_16))
                    .py(px(SP_12))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(SP_12))
                    .child(
                        div()
                            .font_family(tokens.font_brand())
                            .text_size(px(tokens.text(TYPE_HEADING - 2.0)))
                            .text_color(tokens.text_primary)
                            .child("SUPPORT"),
                    )
                    .when_some(workspace.as_ref(), |el, w| {
                        el.child(row_bond(&tokens).child(detail_text(
                            &tokens,
                            format!("Updated {}", format_time(&w.updated_at)),
                        )))
                    }),
            )
            .child(hairline_h(&tokens))
            .when_some(self.notice, |el, text| el.child(banner(&tokens, text)))
            .when_some(error.clone(), |el, text| {
                let text = if workspace.is_some() {
                    format!("{text}. Showing the last good version.")
                } else {
                    text
                };
                el.child(banner(&tokens, text))
            });

        let Some(workspace) = workspace else {
            return page.when(error.is_none(), |el| {
                el.child(
                    div()
                        .p(px(SP_24))
                        .child(detail_text(&tokens, "Loading support cases…")),
                )
            });
        };

        let total = workspace.count(self.filter, self.product.as_deref());
        let cases: Vec<&SupportCase> = workspace
            .filtered(self.filter, self.product.as_deref())
            .take(self.page_size)
            .collect();
        // Keep showing the chosen case even if a refresh moved it out of this filter.
        let current = self
            .selected
            .as_ref()
            .and_then(|id| workspace.cases.iter().find(|c| &c.id == id))
            .or_else(|| cases.first().copied());

        let filters = self.render_filters(&tokens, &workspace, cx);
        let mut rows = div().w_full().p(px(SP_8)).flex().flex_col().gap(px(SP_2));
        for (idx, case) in cases.iter().enumerate() {
            let selected = !narrow && current.is_some_and(|c| c.id == case.id);
            rows = rows.child(self.render_row(&tokens, idx, case, selected, cx));
        }
        if total > cases.len() {
            rows = rows.child(
                kit_btn(
                    "support-more",
                    ButtonTone::Secondary,
                    None,
                    Some("Show more"),
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.page_size += PAGE_SIZE;
                    cx.notify();
                })),
            );
        }
        if total == 0 {
            rows = rows.child(div().py(px(SP_24)).child(empty_state(
                &tokens,
                IconName::ShieldCheck,
                "No cases here",
                "Nothing matches this filter.",
            )));
        }
        let list = div()
            .size_full()
            .flex()
            .flex_col()
            .child(filters)
            .child(hairline_h(&tokens))
            .child(
                div()
                    .id("support-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(rows),
            );

        let body = div().w_full().flex_1().min_h_0();
        if narrow {
            return page.child(body.child(match current.filter(|_| self.showing_detail) {
                Some(case) => self.render_detail(&tokens, case, true, cx),
                None => list,
            }));
        }
        page.child(
            body.flex()
                .flex_row()
                .child(
                    div()
                        .w(px(LIST_WIDTH_PX * tokens.scale()))
                        .h_full()
                        .flex_shrink_0()
                        .child(list),
                )
                .child(div().w(px(1.0)).h_full().flex_shrink_0().bg(tokens.border))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .when_some(current, |el, case| {
                            el.child(self.render_detail(&tokens, case, false, cx))
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::support::tests::{temp_dir, write};

    #[test]
    fn a_bad_refresh_keeps_the_last_good_cases_and_removal_hides_them() {
        let dir = temp_dir();
        let mut state = SupportState::default();
        assert!(!state.apply(support::refresh(&dir, state.stamp)));
        write(&dir, &[]);
        assert!(state.apply(support::refresh(&dir, state.stamp)));
        assert!(!state.apply(support::refresh(&dir, state.stamp)));
        std::fs::write(dir.join("workspace.json"), "{").unwrap();
        assert!(state.apply(support::refresh(&dir, state.stamp)));
        assert!(state.is_present() && state.workspace.is_some() && state.error.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(state.apply(support::refresh(&dir, state.stamp)));
        assert!(!state.is_present() && state.workspace.is_none() && state.error.is_none());
    }
}
